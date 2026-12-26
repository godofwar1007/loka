use anyhow::{anyhow, bail, Result};
use std::collections::BTreeMap;
use loka_shared::conditional_schedules::{
    self, CheckConfig, HttpSpec, NewQuestWait, DEFAULT_WAIT_INTERVAL_SECS, DEFAULT_WAIT_MAX_MINUTES,
    KIND_HTTP, KIND_SCRIPT, MAX_WAIT_INTERVAL_SECS, MAX_WAIT_MAX_MINUTES, MIN_WAIT_INTERVAL_SECS,
    MIN_WAIT_MAX_MINUTES,
};
use loka_shared::script_schedules::ScriptSpec;
use loka_shared::features;
use loka_shared::milestones::{Milestone, MilestoneStore, NewMilestone};
use loka_shared::world::NewEvent;
use serde_json::{json, Value};

use super::Server;

pub(super) const QUEST_TOOLS: &[&str] = &["features", "my_quest", "attach_repo", "wait_for_condition", "reasoning_checkpoint", "read_reasoning_state", "submit_report", "submit_verdict", "report_harness_issue"];
pub(super) const REVIEW_TOOLS: &[&str] = &["submit_verdict", "report_harness_issue"];

const HARNESS_ISSUE_CATEGORIES: &[&str] = &["sandbox", "runner", "tool", "git", "environment", "prompt", "other"];
const HARNESS_ISSUE_MAX_CHARS: usize = 1000;

pub(crate) struct HarnessIssueInput {
    pub category: String,
    pub summary: String,
    pub repro: Option<String>,
    pub exit_code: Option<i64>,
    pub fingerprint: String,
}

fn bounded_chars(text: &str, max: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max {
        trimmed.to_string()
    } else {
        trimmed.chars().take(max).collect()
    }
}

fn fnv1a_hex(parts: &[&str]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for byte in part.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn normalize_for_fingerprint(text: &str) -> String {
    text.to_ascii_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn validate_report_args(args: &Value) -> Result<super::super::prompts::Report> {
    let obj = args.as_object().ok_or_else(|| anyhow!("submit_report expects a JSON object"))?;
    let status = obj
        .get("status")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .ok_or_else(|| anyhow!("missing required field `status` (must be \"done\" or \"blocked\")"))?;
    if !matches!(status.as_str(), "done" | "blocked") {
        bail!("invalid `status` {status:?}: must be \"done\" or \"blocked\"");
    }
    let summary = obj
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("missing required field `summary` (provide 2 to 4 plain sentences describing the outcome)"))?;
    for field in ["decisions", "followups", "repo_notes"] {
        if let Some(value) = obj.get(field) {
            if !value.is_null() {
                let Some(items) = value.as_array() else {
                    bail!("field `{field}` must be an array of strings");
                };
                if !items.iter().all(Value::is_string) {
                    bail!("field `{field}` must contain only strings");
                }
            }
        }
    }
    for field in ["checks", "outputs", "review_comments"] {
        if let Some(value) = obj.get(field) {
            if !value.is_null() && !value.is_array() {
                bail!("field `{field}` must be an array");
            }
        }
    }
    if let Some(pr_action) = obj.get("pr_action").filter(|v| !v.is_null()) {
        serde_json::from_value::<loka_shared::pr_actions::ReportPrAction>(pr_action.clone())
            .map_err(|e| anyhow!("invalid `pr_action`: {e}"))?;
    }
    let mut normalized = obj.clone();
    normalized.insert("status".into(), Value::String(status));
    normalized.insert("summary".into(), Value::String(super::super::prompts::plain_dashes(summary)));
    let report: super::super::prompts::Report = serde_json::from_value(Value::Object(normalized))
        .map_err(|e| anyhow!("invalid report fields: {e}"))?;
    Ok(report)
}

pub(crate) fn validate_verdict_args(args: &Value) -> Result<Value> {
    let obj = args.as_object().ok_or_else(|| anyhow!("submit_verdict expects a JSON object"))?;
    let verdict = obj
        .get("verdict")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .ok_or_else(|| anyhow!("missing required field `verdict` (must be \"approve\", \"changes\", or \"pick\")"))?;
    if !matches!(verdict.as_str(), "approve" | "changes" | "pick") {
        bail!("invalid `verdict` {verdict:?}: must be \"approve\", \"changes\", or \"pick\"");
    }
    let summary = obj
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("missing required field `summary` (provide one or two plain sentences explaining the verdict)"))?;
    let findings = match obj.get("findings") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items.clone(),
        Some(_) => bail!("field `findings` must be an array"),
    };
    if verdict == "changes" && findings.is_empty() {
        bail!("verdict \"changes\" requires at least one entry in `findings` with severity (high|medium|low) and issue");
    }
    for (idx, item) in findings.iter().enumerate() {
        let Some(map) = item.as_object() else {
            bail!("findings[{idx}] must be an object with `severity` and `issue`");
        };
        let severity = map
            .get("severity")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(severity.as_str(), "high" | "medium" | "low") {
            bail!("findings[{idx}].severity must be \"high\", \"medium\", or \"low\"");
        }
        let issue = map.get("issue").and_then(Value::as_str).map(str::trim).unwrap_or("");
        if issue.is_empty() {
            bail!("findings[{idx}].issue must be a non-empty string");
        }
    }
    let mut out = json!({
        "verdict": verdict,
        "summary": super::super::prompts::plain_dashes(summary),
        "findings": findings,
    });
    if verdict == "pick" {
        let winner = obj.get("winner").filter(|v| {
            v.as_i64().is_some_and(|n| n > 0)
                || v.as_str().is_some_and(|s| !s.trim().is_empty())
        });
        let Some(winner) = winner else {
            bail!("verdict \"pick\" requires `winner` (the winning candidate label such as \"A\" or attempt number)");
        };
        out["winner"] = winner.clone();
        if let Some(ranking) = obj.get("ranking").filter(|v| v.is_array()) {
            out["ranking"] = ranking.clone();
        }
    }
    Ok(out)
}

pub(crate) fn validate_harness_issue_args(args: &Value) -> Result<HarnessIssueInput> {
    let obj = args.as_object().ok_or_else(|| anyhow!("report_harness_issue expects a JSON object"))?;
    let category = obj
        .get("category")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .ok_or_else(|| anyhow!("missing required field `category` (one of: {})", HARNESS_ISSUE_CATEGORIES.join(", ")))?;
    if !HARNESS_ISSUE_CATEGORIES.contains(&category.as_str()) {
        bail!("invalid `category` {category:?}: must be one of {}", HARNESS_ISSUE_CATEGORIES.join(", "));
    }
    let raw_summary = obj
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("missing required field `summary` (describe the harness, runner, sandbox or tool issue)"))?;
    let summary = super::super::prompts::plain_dashes(&bounded_chars(raw_summary, HARNESS_ISSUE_MAX_CHARS));
    let repro = obj
        .get("repro")
        .or_else(|| obj.get("command"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| bounded_chars(s, HARNESS_ISSUE_MAX_CHARS));
    let exit_code = match obj.get("exit_code") {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => n.as_i64(),
        Some(_) => bail!("field `exit_code` must be an integer"),
    };
    let norm = normalize_for_fingerprint(&summary);
    let fingerprint = fnv1a_hex(&[&category, &norm]);
    Ok(HarnessIssueInput { category, summary, repro, exit_code, fingerprint })
}

const MAX_STEPS: usize = 12;
const MAX_ADDED: usize = 8;

fn pick<'a>(work: &'a [Milestone], key: &str) -> Option<&'a Milestone> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    if let Ok(n) = key.parse::<i32>() {
        return work.iter().find(|m| m.position + 1 == n);
    }
    let want = key.to_lowercase();
    work.iter().find(|m| m.title.to_lowercase() == want).or_else(|| {
        let mut close = work.iter().filter(|m| want.len() >= 3 && m.title.to_lowercase().contains(&want));
        match (close.next(), close.next()) {
            (Some(one), None) => Some(one),
            _ => None,
        }
    })
}

fn keys(args: &Value, name: &str) -> Vec<String> {
    args.get(name)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .collect()
}

fn listing(list: &[Milestone]) -> String {
    let work: Vec<&Milestone> = list.iter().filter(|m| m.kind == "work").collect();
    if work.is_empty() {
        return "This quest has no milestones yet. Add 3 to 6 with add when the work has more than one real step.".into();
    }
    format!(
        "Milestones: {}.",
        work.iter().map(|m| format!("{}. {} [{}]", m.position + 1, m.title, m.status)).collect::<Vec<_>>().join("; ")
    )
}

impl Server {
    pub(super) fn quest_tools(&self, tool: fn(&str, &str, Value, &[&str]) -> Value) -> Vec<Value> {
        let s = |d: &str| json!({ "type": "string", "description": d });
        let mut tools = vec![tool(
            "features",
            "Look up what Loka can do and how to use it: cards and charts, media, milestones, the Run button, reminders and lists, kit, setup cards, folder sessions, parts of a quest and teams, watches and schedules, reports, quest options, failures, drafts, links, control, people, a starter team, suggested quests, Loka places. Leave feature empty for the list, or pass one name for a short how-to with the tools and an example. Read the how-to before your first use of a feature.",
            json!({ "feature": s("A feature name from the list (cards, milestones, run, board, ...) or a tool name, optional") }),
            &[],
        )];
        if self.quest.is_some() {
            tools.push(tool(
                "my_quest",
                "See and update the checklist of the quest you are working on, so your owner watches progress as it happens instead of waiting for your report. Tick a milestone the moment it is really finished (done), and add steps you discover or, when the quest has none and more than one real step, 3 to 6 of your own (add). Milestones are for watching, not approval: never stop between them. Only this quest; nothing else about it can change from here. With no arguments it lists the milestones.",
                json!({
                    "done": { "type": "array", "items": { "type": "string" }, "description": "Milestones you finished: their number or title" },
                    "add": { "type": "array", "items": { "type": "string" }, "description": "New steps, added at the end: short outcomes a person recognises" },
                    "reopen": { "type": "array", "items": { "type": "string" }, "description": "Milestones ticked too early: their number or title" }
                }),
                &[],
            ));
            if !self.on_shared_device && self.caller.owner_user_id.is_some() {
                tools.push(tool(
                    "attach_repo",
                    "Attach a connected GitHub repository (owner/repo) to this repo-less quest so gh and git immediately receive a repo-scoped token without restarting. Refuses unconnected repositories and refuses switching an already attached repository.",
                    json!({ "repo": s("Connected GitHub repository in owner/repo form") }),
                    &["repo"],
                ));
                if self.session.is_some() {
                    tools.push(tool(
                        "wait_for_condition",
                        "Pause this quest at 0 AI tokens while Loka polls a local offline command or HTTP endpoint until matched (or max_wait_minutes expires), then resumes this session with the output. Use instead of bash sleeps for long waits (drain, build, job, deploy); end your turn right after.",
                        json!({
                            "reason": s("Short plain label shown to your person while waiting (e.g. 'Waiting for host drain')"),
                            "check_command": s("Local read-only offline sandbox command (no network or gh); exclusive with check_http."),
                            "check_http": {
                                "type": "object",
                                "description": "HTTP/API check (use for any network or API polling, exclusive with check_command): { url, method, headers (supports ${secret:KEY}), body, timeout_secs }.",
                                "properties": {
                                    "url": s("HTTP or HTTPS URL to poll"),
                                    "method": s("GET, HEAD or POST (default GET)"),
                                    "headers": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Optional request headers; values may reference ${secret:KEY}" },
                                    "body": s("Optional request body for POST"),
                                    "timeout_secs": { "type": "integer", "description": "Per-check timeout in seconds (5-120)" }
                                }
                            },
                            "match": {
                                "type": "object",
                                "description": "Condition that wakes this quest: { type: 'regex', pattern } | { type: 'contains', value } | { type: 'starts_with', value } | { type: 'non_empty' } | { type: 'exit_code', value: 0 } | { type: 'non_zero_exit' } | { type: 'status_code', value: 200 } | { type: 'json', path: '$.status', op: 'eq', value: 'DONE' } | { type: 'on_change' } | { type: 'all'|'any', conditions: [...] } | { type: 'not', condition: {...} }"
                            },
                            "interval_secs": { "type": "integer", "description": format!("Check interval in seconds ({MIN_WAIT_INTERVAL_SECS}-{MAX_WAIT_INTERVAL_SECS}, default {DEFAULT_WAIT_INTERVAL_SECS})") },
                            "interval_minutes": { "type": "number", "description": "Check interval in minutes (alternative to interval_secs, e.g. 1, 2, 5)" },
                            "max_wait_minutes": { "type": "integer", "description": format!("Maximum wait before auto-resuming with a timeout payload ({MIN_WAIT_MAX_MINUTES}-{MAX_WAIT_MAX_MINUTES}, default {DEFAULT_WAIT_MAX_MINUTES})") },
                            "working_dir": s("Optional working directory inside this quest folder"),
                            "timeout_secs": { "type": "integer", "description": "Optional per-check timeout in seconds for check_command (5-180, default 60)" }
                        }),
                        &["reason", "match"],
                    ));
                }
            }
            if self.read_only && !self.review && self.session.is_some() {
                tools.push(tool(
                    "submit_report",
                    "Submit your structured final task report directly inside the tool loop so Loka validates and records it immediately without extra reminder turns. Prefer this over a trailing <!-- report --> comment block. Call it once when the task is done or blocked, then send a brief closing message.",
                    json!({
                        "status": { "type": "string", "enum": ["done", "blocked"], "description": "done when the work and checks succeeded, otherwise blocked" },
                        "summary": s("2 to 4 plain sentences describing what you did or what blocks completion"),
                        "decisions": { "type": "array", "items": { "type": "string" }, "description": "Key decisions and why" },
                        "followups": { "type": "array", "items": { "type": "string" }, "description": "Remaining work, blockers, or links to watch" },
                        "checks": {
                            "type": "array",
                            "description": "Checks run (or skipped with reason)",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "check": s("What must be true"),
                                    "how": s("Exact command or steps"),
                                    "result": s("pass, fail, or not run with reason")
                                }
                            }
                        },
                        "commit_message": s("Conventional-commit message when code changed"),
                        "pr_title": s("Conventional-commit PR title when code changed"),
                        "pr_body": s("2 to 3 plain sentences describing the change"),
                        "pr_url": s("PR URL only if you opened a pull request yourself"),
                        "outputs": { "type": "array", "items": { "type": "string" }, "description": "Openable deliverables: report:<id>, file or folder path, or http(s) link" },
                        "milestones_done": { "type": "array", "items": { "type": "string" }, "description": "Finished milestone numbers or titles" },
                        "repo_notes": { "type": "array", "items": { "type": "string" }, "description": "Durable repository facts for future tasks" },
                        "findings": s("Optional markdown write-up under 40 KB when write_report is unavailable"),
                        "review_comments": { "type": "array", "items": { "type": "object" }, "description": "Optional draft PR review comments for approval" },
                        "pr_action": {
                            "type": "object",
                            "description": "Optional guarded PR action: { action: merge|delete_branch|close|rerun_checks, sha, on: finished|merged|closed }"
                        },
                        "proceed_without_plan": { "type": "boolean", "description": "Set true only during automatic prework when no plan is needed" }
                    }),
                    &["status", "summary"],
                ));
                tools.push(tool(
                    "reasoning_checkpoint",
                    "Update the quest Reasoning Ledger after an experiment, or set clock_only to read its clock and budget. Record enough evidence for another model to continue.",
                    json!({
                        "clock_only": { "type": "boolean", "description": "Read clock and budget only" },
                        "hypothesis": s("Working theory"),
                        "approach": s("Experiment"),
                        "outcome": { "type": "string", "enum": ["improved", "regressed", "blocked", "inconclusive"], "description": "Result" },
                        "score": { "type": "number", "description": "Verification score" },
                        "train_score": { "type": "number", "description": "Train score" },
                        "test_score": { "type": "number", "description": "Test score" },
                        "noise_band": { "type": "number", "description": "Noise band" },
                        "quality_floor": { "type": "number", "description": "Min test score" },
                        "git_sha": s("Attempt commit"),
                        "dead_ends": { "type": "array", "items": { "type": "string" }, "description": "Do not retry" },
                        "open_questions": { "type": "array", "items": { "type": "string" }, "description": "Still unknown" },
                        "constraints_status": {
                            "type": "array",
                            "description": "Current checks",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "name": s("Check"),
                                    "status": { "type": "string", "enum": ["pass", "fail", "pending", "unknown"] },
                                    "detail": s("Evidence")
                                },
                                "required": ["name", "status"]
                            }
                        },
                        "checks_summary": {
                            "type": "array",
                            "description": "Attempt checks",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "name": s("Check"),
                                    "status": { "type": "string", "enum": ["pass", "fail", "pending", "unknown"] },
                                    "detail": s("Evidence")
                                },
                                "required": ["name", "status"]
                            }
                        },
                        "next_plan": s("Next step"),
                        "key_learning": s("Durable lesson")
                    }),
                    &[],
                ));
            }
        }
        if self.review && self.session.is_some() {
            tools.push(tool(
                "submit_verdict",
                "Submit your structured review or comparison verdict directly inside the tool loop so Loka validates and records it immediately without extra reminder turns. Prefer this over a trailing <!-- verdict --> comment block.",
                json!({
                    "verdict": { "type": "string", "enum": ["approve", "changes", "pick"], "description": "approve, changes (for code review), or pick (for multi-attempt comparison)" },
                    "summary": s("One to four plain sentences explaining the verdict and what you verified"),
                    "findings": {
                        "type": "array",
                        "description": "Substantive findings (required for changes)",
                        "items": {
                            "type": "object",
                            "properties": {
                                "severity": { "type": "string", "enum": ["high", "medium", "low"] },
                                "path": s("File path for code review findings"),
                                "attempt": s("Candidate label for comparison findings"),
                                "issue": s("What is wrong and how to fix it")
                            },
                            "required": ["severity", "issue"]
                        }
                    },
                    "winner": s("Winning candidate label (e.g. A, B) when verdict is pick"),
                    "ranking": { "type": "array", "items": { "type": "string" }, "description": "Ordered candidate labels best-first when verdict is pick" }
                }),
                &["verdict", "summary"],
            ));
        }
        if (self.read_only || self.review) && (self.quest.is_some() || self.session.is_some()) {
            tools.push(tool(
                "report_harness_issue",
                "Log a Loka runner, sandbox, git, or tool defect in structured form without blocking your task. Deduplicated automatically and returns immediately. Never include tokens, passwords, or secret values.",
                json!({
                    "category": { "type": "string", "enum": ["sandbox", "runner", "tool", "git", "environment", "prompt", "other"], "description": "Which part of the harness failed" },
                    "summary": s("Concise factual description of the harness or environment issue (no secrets)"),
                    "repro": s("Optional command or minimal reproduction steps (alias: command)"),
                    "exit_code": { "type": "integer", "description": "Optional process exit code" }
                }),
                &["category", "summary"],
            ));
        }
        tools
    }

    pub(super) fn holds_tool(&self, name: &str) -> bool {
        self.listed_tools().iter().any(|t| t.get("name").and_then(Value::as_str) == Some(name))
    }

    pub(super) fn feature_guide(&self, feature: Option<&str>) -> Result<String> {
        const OWNER: &str = "your owner";
        match feature {
            None => Ok(features::index(OWNER)),
            Some(key) => features::guide(key, OWNER, &|tool| self.holds_tool(tool)).map_err(|e| anyhow!(e)),
        }
    }

    pub(super) async fn my_quest(&self, args: &Value) -> Result<String> {
        let Some(task_id) = self.quest else {
            bail!("my_quest only works inside a task; from your main conversation use update_task");
        };
        let store = MilestoneStore::new(self.store.pool().clone());
        let current = store.for_task(task_id).await?;
        let work: Vec<Milestone> = current.iter().filter(|m| m.kind == "work").cloned().collect();
        let mut notes = Vec::new();
        let mut changed = false;
        for (name, status) in [("done", "done"), ("reopen", "pending")] {
            for key in keys(args, name) {
                match pick(&work, &key) {
                    Some(found) if found.status == status => {}
                    Some(found) => {
                        store.update(found.id, None, Some(status)).await?;
                        changed = true;
                    }
                    None => notes.push(format!("no milestone matches {key}")),
                }
            }
        }
        let room = MAX_STEPS.saturating_sub(work.len());
        let wanted = keys(args, "add");
        let added: Vec<NewMilestone> = wanted
            .iter()
            .filter(|title| !work.iter().any(|m| m.title.eq_ignore_ascii_case(title)))
            .take(room.min(MAX_ADDED))
            .map(|title| NewMilestone { title: title.clone(), kind: "work".to_string() })
            .collect();
        if added.len() < wanted.len() {
            notes.push(format!("kept {} of {} new steps (a quest holds at most {MAX_STEPS}, and repeats are skipped)", added.len(), wanted.len()));
        }
        if !added.is_empty() {
            store.add(task_id, &added).await?;
            changed = true;
        }
        if changed {
            let agent = self.db.get_task(task_id).await?.and_then(|t| t.assigned_agent_id);
            let mut event = NewEvent::new("milestones.updated").task(Some(task_id)).payload(json!({ "task_id": task_id, "by": self.caller.name, "quiet": true }));
            if let Some(agent) = agent {
                event = event.agent(agent);
            }
            self.store.emit(event, None).await?;
        }
        let mut out = listing(&store.for_task(task_id).await?);
        if !notes.is_empty() {
            out.push_str(&format!(" Not changed: {}.", notes.join("; ")));
        }
        if let Ok(Some(wait)) = self.store.active_quest_wait_for_task(task_id).await {
            out.push_str(&format!(
                " Waiting on condition: \"{}\" ({} checks, expires {} UTC).",
                wait.reason,
                wait.checks_run,
                wait.expires_at.format("%Y-%m-%d %H:%M")
            ));
        }
        Ok(out)
    }

    pub(super) async fn attach_repo(&self, args: &Value) -> Result<String> {
        let Some(task_id) = self.quest else {
            bail!("attach_repo only works inside a quest");
        };
        if self.on_shared_device {
            bail!("attach_repo is not available on a shared device");
        }
        let owner = self.owner()?;
        let repo = args
            .get("repo")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("missing repo (expected owner/repo)"))?;
        let task = self
            .db
            .get_task(task_id)
            .await?
            .ok_or_else(|| anyhow!("quest not found"))?;
        if task.assigned_agent_id.is_some() && task.assigned_agent_id != Some(self.caller.id) {
            bail!("this quest is assigned to another agent");
        }
        let attached = self
            .store
            .attach_quest_repo(task_id, owner, self.caller.org_id, repo)
            .await?;
        self.store
            .emit(
                NewEvent::new("task.repo_attached")
                    .agent(self.caller.id)
                    .task(Some(task_id))
                    .payload(json!({ "task_id": task_id, "repo": attached, "by": self.caller.name, "quiet": true })),
                None,
            )
            .await?;
        Ok(format!(
            "Attached repository {attached} to this quest. GitHub commands (`gh` and `git`) are now scoped to {attached} immediately without restarting."
        ))
    }

    pub(super) async fn wait_for_condition(&self, args: &Value) -> Result<String> {
        let Some(task_id) = self.quest else {
            bail!("wait_for_condition only works inside a quest");
        };
        let Some(session_id) = self.session else {
            bail!("wait_for_condition requires an active quest session");
        };
        if self.on_shared_device {
            bail!("wait_for_condition is not available on a shared device");
        }
        let owner = self.owner()?;
        let reason = args
            .get("reason")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("missing reason (short plain label describing what you are waiting for)"))?;

        let check_command = args
            .get("check_command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let check_http = args.get("check_http").filter(|v| !v.is_null());
        if check_command.is_some() == check_http.is_some() {
            bail!("provide either check_command or check_http, not both");
        }

        let cond_raw = args.get("match").or_else(|| args.get("condition"));
        let condition = conditional_schedules::parse_condition(cond_raw)?
            .ok_or_else(|| anyhow!("missing match condition (for example {{\"type\":\"regex\",\"pattern\":\"READY\"}} or {{\"type\":\"exit_code\",\"value\":0}})"))?;

        let interval_secs = match (
            args.get("interval_secs").and_then(Value::as_i64),
            args.get("interval_minutes").and_then(Value::as_f64),
        ) {
            (Some(_), Some(_)) => bail!("provide either interval_secs or interval_minutes, not both"),
            (Some(s), None) => Some(i32::try_from(s).map_err(|_| anyhow!("interval_secs out of range"))?),
            (None, Some(m)) => {
                if !m.is_finite() || m <= 0.0 {
                    bail!("interval_minutes must be positive");
                }
                let secs = (m * 60.0).round();
                if secs > i32::MAX as f64 {
                    bail!("interval_minutes out of range");
                }
                Some(secs as i32)
            }
            (None, None) => None,
        };
        let interval_secs = interval_secs.unwrap_or(DEFAULT_WAIT_INTERVAL_SECS);
        let max_wait_minutes = args
            .get("max_wait_minutes")
            .and_then(Value::as_i64)
            .map(|m| i32::try_from(m).map_err(|_| anyhow!("max_wait_minutes out of range")))
            .transpose()?
            .unwrap_or(DEFAULT_WAIT_MAX_MINUTES);
        let timeout_secs = args.get("timeout_secs").and_then(Value::as_u64);

        let (kind, script_spec, check_config) = if let Some(cmd) = check_command {
            let session_dir = self
                .store
                .get_session(session_id)
                .await?
                .and_then(|s| s.working_dir)
                .filter(|d| !d.trim().is_empty());
            let requested = args
                .get("working_dir")
                .or_else(|| args.get("cwd"))
                .and_then(Value::as_str);
            let cwd = loka_shared::script_schedules::resolve_script_cwd(requested, session_dir.as_deref())?;
            let spec = ScriptSpec::validated(cmd, cwd.as_deref(), timeout_secs, Some(reason))?;
            (KIND_SCRIPT, Some(spec), None)
        } else {
            let obj = check_http
                .and_then(Value::as_object)
                .ok_or_else(|| anyhow!("check_http must be an object with at least a url field"))?;
            let url = obj
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("check_http.url is required"))?;
            let method = obj.get("method").and_then(Value::as_str);
            let body = obj.get("body").and_then(Value::as_str);
            let http_timeout = obj.get("timeout_secs").and_then(Value::as_u64).or(timeout_secs);
            let mut headers = BTreeMap::new();
            if let Some(hmap) = obj.get("headers").and_then(Value::as_object) {
                for (k, v) in hmap {
                    let Some(vs) = v.as_str() else {
                        bail!("check_http.headers.{k} must be a string");
                    };
                    headers.insert(k.clone(), vs.to_string());
                }
            }
            let cloud_only = self.store.agent_is_cloud_http(self.caller.runner_id).await?;
            let spec = HttpSpec::validated(url, method, headers, body, http_timeout, Some(reason), cloud_only)?;
            (KIND_HTTP, None, Some(CheckConfig::Http(spec)))
        };

        let sched = self
            .store
            .create_quest_wait(NewQuestWait {
                user_id: owner,
                agent_id: self.caller.id,
                task_id,
                source_run_id: self.run,
                session_id,
                reason,
                kind,
                script: script_spec.as_ref(),
                check_config: check_config.as_ref(),
                condition: &condition,
                interval_secs,
                max_wait_minutes,
            })
            .await?;
        let expires = sched
            .expires_at
            .map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string())
            .unwrap_or_else(|| "soon".into());
        let interval_label = if interval_secs % 60 == 0 {
            let m = interval_secs / 60;
            if m == 1 { "1 minute".into() } else { format!("{m} minutes") }
        } else {
            format!("{interval_secs} seconds")
        };
        Ok(format!(
            "Condition wait armed (id {}, kind {kind}, matching {}). Checking every {interval_label} for up to {max_wait_minutes} minutes (until {expires}) with 0 AI tokens. Stop working and end your turn now with a brief note - no report block needed. Loka will pause this quest and automatically resume this exact session as soon as the condition matches or the wait times out.",
            &sched.id.to_string()[..8],
            condition.summary(),
        ))
    }

    pub(super) async fn submit_report(&self, args: &Value) -> Result<String> {
        if !self.read_only || self.review {
            bail!("submit_report is only available inside a task session");
        }
        let report = validate_report_args(args)?;
        let Some(session_id) = self.session else {
            bail!("submit_report requires an active task session");
        };
        let Some(run_id) = self.run else {
            bail!("submit_report requires an active task run");
        };
        let payload = serde_json::to_value(&report)?;
        self.store
            .record_submitted_report(self.caller.id, session_id, run_id, self.quest, &payload)
            .await?;
        let status = report.status.as_deref().unwrap_or("done");
        Ok(format!("Report recorded (status: {status}). End your final message now; no <!-- report --> block is needed."))
    }

    pub(super) async fn submit_verdict(&self, args: &Value) -> Result<String> {
        if !self.review {
            bail!("submit_verdict is only available inside a review session");
        }
        let verdict = validate_verdict_args(args)?;
        let Some(session_id) = self.session else {
            bail!("submit_verdict requires an active review session");
        };
        let Some(run_id) = self.run else {
            bail!("submit_verdict requires an active review run");
        };
        self.store
            .record_submitted_verdict(self.caller.id, session_id, run_id, self.quest, &verdict)
            .await?;
        let kind = verdict.get("verdict").and_then(Value::as_str).unwrap_or("approve");
        Ok(format!("Verdict recorded ({kind}). End your final message now; no <!-- verdict --> block is needed."))
    }

    pub(super) async fn report_harness_issue(&self, args: &Value) -> Result<String> {
        if !self.read_only && !self.review {
            bail!("report_harness_issue is only available inside a task or review session");
        }
        let input = validate_harness_issue_args(args)?;
        let recorded = self
            .store
            .record_harness_issue(
                self.caller.id,
                self.session,
                self.run,
                self.quest,
                self.caller.owner_user_id,
                &input.category,
                &input.summary,
                input.repro.as_deref(),
                input.exit_code,
                &input.fingerprint,
            )
            .await?;
        match recorded {
            Some(seq) => Ok(format!("Logged harness issue ({}, event #{seq}). Continue your work using an allowed path or record any blocker in your final report.", input.category)),
            None => Ok(format!("Already logged this harness issue ({}). Continue your work using an allowed path or record any blocker in your final report.", input.category)),
        }
    }

    pub(super) async fn reasoning_checkpoint(&self, args: &Value) -> Result<String> {
        if !self.read_only || self.review {
            bail!("reasoning_checkpoint is only available inside a task session");
        }
        let Some(task_id) = self.quest else {
            bail!("reasoning_checkpoint only works inside a quest");
        };
        let input: loka_shared::persistent_reasoning::ReasoningCheckpointInput =
            serde_json::from_value(args.clone()).map_err(|e| anyhow!("invalid reasoning_checkpoint arguments: {e}"))?;
        let (cli, model) = match self.session {
            Some(sid) => match self.store.get_session(sid).await? {
                Some(s) => (s.backend, s.model),
                None => (self.caller.cli.clone(), self.caller.model.clone()),
            },
            None => (self.caller.cli.clone(), self.caller.model.clone()),
        };
        let readout = self
            .store
            .record_reasoning_checkpoint(task_id, self.session, self.run, &cli, &model, input)
            .await?;
        Ok(serde_json::to_string(&readout)?)
    }

    pub(super) async fn read_reasoning_state(&self, args: &Value) -> Result<String> {
        let task_id = match args.get("task").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            Some(prefix) => self.reachable_quest(prefix, "read reasoning state for").await?.id,
            None => self.quest.ok_or_else(|| anyhow!("task is required outside a quest"))?,
        };
        let Some(ledger) = self.store.reasoning_ledger(task_id).await? else {
            bail!("quest not found");
        };
        Ok(serde_json::to_string(&ledger)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use uuid::Uuid;

    fn step(title: &str, position: i32) -> Milestone {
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
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn picks_steps_by_number_or_title() {
        let work = vec![step("Write the parser", 0), step("Write the tests", 1), step("Docs", 2)];
        assert_eq!(pick(&work, "2").map(|m| m.title.as_str()), Some("Write the tests"));
        assert_eq!(pick(&work, "docs").map(|m| m.position), Some(2));
        assert_eq!(pick(&work, "parser").map(|m| m.position), Some(0));
        assert!(pick(&work, "write").is_none());
        assert!(pick(&work, "9").is_none());
        assert!(pick(&work, "").is_none());
    }

    const TOOL_SOURCES: [&str; 27] = [
        include_str!("mcp/mod.rs"),
        include_str!("mcp/schema.rs"),
        include_str!("mcp/dispatch.rs"),
        include_str!("mcp/agents.rs"),
        include_str!("mcp/tasks.rs"),
        include_str!("mcp/channels.rs"),
        include_str!("mcp/schedules.rs"),
        include_str!("mcp/kit.rs"),
        include_str!("mcp/rules.rs"),
        include_str!("mcp/ui.rs"),
        include_str!("mcp/helpers.rs"),
        include_str!("mcp_rooms.rs"),
        include_str!("mcp_control.rs"),
        include_str!("mcp_govern.rs"),
        include_str!("mcp_quest.rs"),
        include_str!("feeds_tools.rs"),
        include_str!("items_tools.rs"),
        include_str!("loka_tools.rs"),
        include_str!("music_tools.rs"),
        include_str!("browser_tools.rs"),
        include_str!("tabs_tools.rs"),
        include_str!("connections_tools.rs"),
        include_str!("reports_tools.rs"),
        include_str!("canvas_tools.rs"),
        include_str!("practice_tools.rs"),
        include_str!("teams_tools.rs"),
        include_str!("mcp_keys.rs"),
    ];

    const TASK_TEMPLATE: &str = include_str!("../../templates/world_task.txt");

    fn is_tool(name: &str) -> bool {
        TOOL_SOURCES.iter().any(|source| source.contains(&format!("tool(\"{name}\"")) || source.contains(&format!("\"{name}\",\n")))
    }

    fn json_keys(text: &str) -> impl Iterator<Item = &str> {
        text.match_indices("\":").filter_map(|(end, _)| text[..end].rsplit('"').next()).map(|key| key.trim_end_matches('\\'))
    }

    fn names_that_are_not_tools() -> Vec<String> {
        let quest_options = super::super::with_quest_options(json!({}));
        let readiness = loka_shared::readiness::evaluate(&Default::default());
        let fields = TOOL_SOURCES
            .iter()
            .chain([&TASK_TEMPLATE, &super::super::super::prompts::REVIEW_COMMENTS_SECTION])
            .flat_map(|text| json_keys(text))
            .chain(quest_options.as_object().into_iter().flat_map(|o| o.keys().map(String::as_str)));
        fields
            .chain(super::super::super::prompts::REPORT_KEYS.iter().copied())
            .chain(super::super::super::tabs_tools::PLACEMENTS.iter().copied())
            .chain([super::super::super::tool_catalog::FIND_TOOLS, super::super::super::tool_catalog::USE_TOOL, "tool_search"])
            .chain(loka_shared::powers::ALL.iter().map(|(power, _)| *power))
            .chain(loka_shared::run_causes::Cause::ALL.iter().map(|cause| cause.as_str()))
            .chain(loka_shared::cleanup::CleanupKind::ALL.iter().map(|kind| kind.key()))
            .chain(loka_shared::world::APPROVAL_MODES)
            .chain(["starts_with", "on_change", "non_empty", "exit_code", "non_zero_exit", "on_transition", "every_match"])
            .chain(loka_shared::pr_actions::ACTION_NAMES.iter().copied())
            .chain(loka_shared::connectors::CONNECTORS.iter().map(|c| c.provider))
            .chain(readiness.features.iter().map(|feature| feature.key))
            .map(str::to_string)
            .collect()
    }

    fn unknown_tools<'a>(prose: &'a str, not_tools: &[String]) -> Vec<&'a str> {
        prose
            .split(|c: char| !(c.is_ascii_lowercase() || c == '_'))
            .filter(|word| word.contains('_') && !word.starts_with('_') && !word.ends_with('_'))
            .filter(|word| !is_tool(word) && !not_tools.iter().any(|name| name == word))
            .collect()
    }

    #[test]
    fn every_tool_a_feature_names_exists() {
        let not_tools = names_that_are_not_tools();
        for feature in features::FEATURES {
            for name in feature.tools {
                assert!(is_tool(name), "feature {} names {name}, which is not a Loka tool", feature.key);
            }
            let prose = format!("{} {}", feature.line.unwrap_or(""), feature.guide);
            let unknown = unknown_tools(&prose, &not_tools);
            assert!(unknown.is_empty(), "feature {} mentions {unknown:?}, which are not Loka tools", feature.key);
        }
    }

    #[test]
    fn a_guide_naming_a_missing_tool_fails_while_code_owned_names_pass() {
        let not_tools = names_that_are_not_tools();
        let owned = "Resume with start_task on the task_id after no_verdict or no_report, with plan_first, milestones_done, start_line, assign_others, run_logs, read_only and live_voice.";
        assert!(unknown_tools(owned, &not_tools).is_empty(), "{:?}", unknown_tools(owned, &not_tools));
        assert_eq!(unknown_tools("Call creat_task, then show_ui after no_verdicts.", &not_tools), vec!["creat_task", "no_verdicts"]);
    }

    #[test]
    fn submit_report_validates_required_fields_and_round_trips() {
        assert!(validate_report_args(&json!({})).is_err());
        assert!(validate_report_args(&json!({ "status": "maybe", "summary": "ok" })).is_err());
        assert!(validate_report_args(&json!({ "status": "done", "summary": "   " })).is_err());
        assert!(validate_report_args(&json!({ "status": "done", "summary": "ok", "decisions": "not an array" })).is_err());
        let report = validate_report_args(&json!({
            "status": "Done",
            "summary": "Fixed bug \u{2014} all checks pass.",
            "decisions": ["kept fallback"],
            "followups": [],
            "outputs": ["report:abc12345"],
            "milestones_done": [1, "Tests"],
            "checks": [{"check": "unit", "how": "cargo test", "result": "pass"}],
            "repo_notes": ["tests use unset GIT_CONFIG_GLOBAL"]
        }))
        .expect("valid report");
        assert_eq!(report.status.as_deref(), Some("done"));
        assert_eq!(report.summary.as_deref(), Some("Fixed bug - all checks pass."));
        assert_eq!(report.outputs.len(), 1);
        assert_eq!(report.milestones_done.len(), 2);
        assert_eq!(report.repo_notes.len(), 1);
    }

    #[test]
    fn submit_verdict_validates_approve_changes_and_pick() {
        assert!(validate_verdict_args(&json!({ "verdict": "approve", "summary": "" })).is_err());
        assert!(validate_verdict_args(&json!({ "verdict": "changes", "summary": "found bug", "findings": [] })).is_err());
        assert!(validate_verdict_args(&json!({ "verdict": "changes", "summary": "found bug", "findings": [{"severity": "critical", "issue": "x"}] })).is_err());
        assert!(validate_verdict_args(&json!({ "verdict": "pick", "summary": "A is better" })).is_err());

        let ok = validate_verdict_args(&json!({ "verdict": "approve", "summary": "Looks good." })).expect("approve");
        assert_eq!(ok["verdict"], "approve");

        let changes = validate_verdict_args(&json!({
            "verdict": "changes",
            "summary": "Needs fix.",
            "findings": [{ "severity": "high", "path": "src/lib.rs", "issue": "panics on empty input" }]
        }))
        .expect("changes");
        assert_eq!(changes["findings"].as_array().unwrap().len(), 1);

        let pick = validate_verdict_args(&json!({
            "verdict": "pick",
            "winner": "B",
            "ranking": ["B", "A"],
            "summary": "B handles edge cases cleanly."
        }))
        .expect("pick");
        assert_eq!(pick["winner"], "B");
    }

    #[test]
    fn harness_issue_validates_and_normalizes_fingerprint() {
        assert!(validate_harness_issue_args(&json!({ "category": "unknown", "summary": "bad" })).is_err());
        assert!(validate_harness_issue_args(&json!({ "category": "sandbox", "summary": "   " })).is_err());
        let a = validate_harness_issue_args(&json!({
            "category": "Sandbox",
            "summary": "seatbelt denied  socket  bind",
            "command": "cargo test",
            "exit_code": 126
        }))
        .expect("issue a");
        let b = validate_harness_issue_args(&json!({
            "category": "sandbox",
            "summary": "Seatbelt Denied Socket Bind"
        }))
        .expect("issue b");
        assert_eq!(a.category, "sandbox");
        assert_eq!(a.repro.as_deref(), Some("cargo test"));
        assert_eq!(a.exit_code, Some(126));
        assert_eq!(a.fingerprint, b.fingerprint);
    }

    #[test]
    fn wait_working_dir_resolves_omitted_dot_repo_tail_and_relative_subpaths_and_rejects_traversal() {
        use loka_shared::script_schedules::resolve_script_cwd;
        let base = Some("tasks/0ae06d42-289e-42a8-9e10-0e83a8a008b6/world");
        let absolute = if cfg!(windows) { "C:/abs/path" } else { "/abs/path" };
        assert_eq!(resolve_script_cwd(None, base).unwrap().as_deref(), base);
        assert_eq!(resolve_script_cwd(Some("   "), base).unwrap().as_deref(), base);
        assert_eq!(resolve_script_cwd(Some("."), base).unwrap().as_deref(), base);
        assert_eq!(resolve_script_cwd(Some("./"), base).unwrap().as_deref(), base);
        assert_eq!(resolve_script_cwd(Some("world"), base).unwrap().as_deref(), base);
        assert_eq!(
            resolve_script_cwd(Some("scripts/check"), base).unwrap().as_deref(),
            Some("tasks/0ae06d42-289e-42a8-9e10-0e83a8a008b6/world/scripts/check")
        );
        assert_eq!(
            resolve_script_cwd(Some("./subdir"), base).unwrap().as_deref(),
            Some("tasks/0ae06d42-289e-42a8-9e10-0e83a8a008b6/world/subdir")
        );
        assert_eq!(
            resolve_script_cwd(Some("tasks/0ae06d42-289e-42a8-9e10-0e83a8a008b6/world"), base).unwrap().as_deref(),
            base
        );
        assert_eq!(
            resolve_script_cwd(Some(absolute), base).unwrap().as_deref(),
            Some(absolute)
        );
        assert!(resolve_script_cwd(Some("../escape"), base).is_err());
        assert!(resolve_script_cwd(Some("sub/../../escape"), base).is_err());
    }
}
