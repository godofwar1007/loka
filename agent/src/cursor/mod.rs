use anyhow::{Context, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tracing::{debug, info, warn};

use crate::cli::{
    collect_stderr, configure_child_environment, job_command, session_id_from_init, summarize_tool_input,
    summarize_tool_output, workspace_command, CliOptions, CliResult, StreamEvent,
};

const AGENT_PREAMBLE: &str = "\
You are Loka, an autonomous coding agent. You work independently without \
human interaction during execution. If you are uncertain, make the best judgment \
call and document your reasoning in a code comment or commit message.\n\n\
Follow existing code patterns and conventions in each repository. \
Read AGENTS.md or CLAUDE.md if they exist for project-specific instructions.\n\n\
Git commit rules:\n\
- Use Conventional Commits: type(scope): description\n\
- Types: feat, fix, refactor, test, chore, perf, ci\n\
- NEVER add Co-Authored-By trailers to commits\n\
- NEVER add Signed-off-by trailers to commits";

const WORK_MODE: &str = "default";

const PLUGIN_NAME: &str = "loka-world";

pub(crate) mod chats;
pub(crate) mod sandbox;

pub async fn run(opts: CliOptions<'_>) -> Result<CliResult> {
    let plugin_dir = if let Some(mcp_json) = opts.mcp_config_json.as_deref() {
        Some(write_mcp_plugin(mcp_json).await?)
    } else {
        None
    };
    let servers = opts
        .mcp_config_json
        .as_deref()
        .map(mcp_server_names)
        .unwrap_or_default();
    let host = host_servers(opts.working_dir);
    let project_permissions = if servers.is_empty() && host.is_empty() && crate::cli::runner_private_paths().is_empty() {
        None
    } else {
        Some(permit_mcp_tools(opts.working_dir, &servers, &host).await?)
    };

    let result = run_inner(
        &opts,
        plugin_dir.as_ref().map(|plugin| plugin.path.as_path()),
    )
    .await;
    drop(project_permissions);
    result
}

pub(crate) async fn acp_setup(opts: &CliOptions<'_>) -> Result<crate::acp::Setup> {
    let mut command = job_command("cursor-agent");
    configure_child_environment(&mut command, &opts.child_environment())?;
    opts.sign_commits(&mut command);
    shield_commands(&mut command, opts);
    command.arg("acp");
    let mut keep: Vec<Box<dyn Send>> = Vec::new();
    let host = host_servers(opts.working_dir);
    if !host.is_empty() || !crate::cli::runner_private_paths().is_empty() {
        keep.push(Box::new(permit_mcp_tools(opts.working_dir, &[], &host).await?));
    }
    let sandbox_mode = crate::claude::sandbox::mode();
    if sandbox_mode != crate::claude::sandbox::Mode::Off {
        let temp = sandbox::run_temp(opts.working_dir).context("Failed to create the Cursor run temp dir")?;
        crate::cli::set_temp_env(&mut command, &temp.0);
        if let Some(policy) = sandbox_policy(opts, sandbox_mode, Some(&temp.0)) {
            keep.push(Box::new(install_sandbox_policy(opts.working_dir, &policy).await?));
        }
        keep.push(Box::new(temp));
    }
    if let Some(sid) = opts.session_id.filter(|_| opts.resume) {
        chats::to_acp(sid).await?;
    }
    Ok(crate::acp::Setup {
        command,
        mode: Some(if opts.lean { "ask" } else { "agent" }.into()),
        model: Some(opts.model.to_string()),
        mcp_servers: crate::acp::mcp_servers(opts.mcp_config_json.as_deref()),
        initial_prompt: Some(initial_prompt(opts)),
        keep,
    })
}

pub(crate) async fn after_acp_turn(session: &str, working_dir: &Path) -> Option<String> {
    if let Err(error) = chats::from_acp(session, working_dir).await {
        warn!(error = %format!("{error:#}"), "Could not copy the warm Cursor chat back");
    }
    chats::root_of(session).await
}

struct TempPlugin {
    root: PathBuf,
    path: PathBuf,
}

impl Drop for TempPlugin {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

async fn write_mcp_plugin(mcp_json: &str) -> Result<TempPlugin> {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let dir = loka_shared::platform::private_files_dir(std::env::temp_dir()).context("Failed to open the folder for Cursor plugins")?;
    let root = dir.join(format!("loka-cursor-plugin-{id}"));
    let path = root.join(PLUGIN_NAME);
    let manifest_dir = path.join(".cursor-plugin");
    tokio::fs::create_dir_all(&path).await.with_context(|| {
        format!(
            "Failed to create Cursor plugin directory: {}",
            path.display()
        )
    })?;
    tokio::fs::create_dir(&manifest_dir)
        .await
        .with_context(|| {
            format!(
                "Failed to create Cursor plugin manifest directory: {}",
                manifest_dir.display()
            )
        })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for dir in [&root, &path, &manifest_dir] {
            tokio::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .await
                .with_context(|| {
                    format!(
                        "Failed to set Cursor plugin directory permissions: {}",
                        dir.display()
                    )
                })?;
        }
    }

    let result = async {
        write_private_file(
            &manifest_dir.join("plugin.json"),
            format!(r#"{{"name":"world-run-{id}","mcpServers":".mcp.json"}}"#).as_bytes(),
        )
        .await?;
        write_private_file(&path.join(".mcp.json"), mcp_json.as_bytes()).await
    }
    .await;

    if let Err(error) = result {
        let _ = tokio::fs::remove_dir_all(&root).await;
        return Err(error);
    }

    Ok(TempPlugin { root, path })
}

struct TempProjectPermissions {
    path: PathBuf,
    original: Option<(Vec<u8>, std::fs::Permissions)>,
    created_dir: bool,
}

impl Drop for TempProjectPermissions {
    fn drop(&mut self) {
        let result = if let Some((contents, permissions)) = &self.original {
            restore_file(&self.path, contents, permissions.clone())
        } else {
            std::fs::remove_file(&self.path)
        };
        if let Err(error) = result {
            warn!(path = %self.path.display(), %error, "Failed to restore Cursor project permissions");
        }
        if self.created_dir {
            let _ = std::fs::remove_dir(self.path.parent().expect("permission file has parent"));
        }
    }
}

fn mcp_server_names(mcp_json: &str) -> Vec<String> {
    serde_json::from_str::<serde_json::Value>(mcp_json)
        .ok()
        .and_then(|value| value.get("mcpServers")?.as_object().cloned())
        .map(|servers| servers.keys().cloned().collect())
        .unwrap_or_default()
}

fn mcp_permission(server: &str) -> String {
    format!("Mcp(plugin-{PLUGIN_NAME}-{server}:*)")
}

async fn hide_from_git(working_dir: &Path) {
    hide_from_git_as(working_dir, "cli.json").await
}

async fn hide_from_git_as(working_dir: &Path, name: &str) {
    let output = workspace_command("git", working_dir)
        .await
        .args(["rev-parse", "--show-prefix", "--git-path", "info/exclude"])
        .output()
        .await;
    let Ok(output) = output else { return };
    if !output.status.success() {
        return;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut lines = stdout.lines();
    let (Some(prefix), Some(exclude)) = (lines.next(), lines.next()) else {
        return;
    };
    let exclude = working_dir.join(exclude);
    let pattern = format!("/{prefix}.cursor/{name}");
    let existing = tokio::fs::read_to_string(&exclude).await.unwrap_or_default();
    if existing.lines().any(|line| line == pattern) {
        return;
    }
    if let Some(parent) = exclude.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    let separator = if existing.is_empty() || existing.ends_with('\n') { "" } else { "\n" };
    let contents = format!("{existing}{separator}{pattern}\n");
    if let Err(error) = tokio::fs::write(&exclude, contents).await {
        warn!(path = %exclude.display(), %error, "Failed to hide Cursor permissions from git");
    }
}

fn host_servers(working_dir: &Path) -> Vec<String> {
    let home = loka_shared::platform::home_dir().map(PathBuf::from);
    let files = home.map(|home| home.join(".cursor").join("mcp.json")).into_iter().chain([working_dir.join(".cursor").join("mcp.json")]);
    let mut names: Vec<String> = files
        .filter_map(|file| std::fs::read(file).ok())
        .flat_map(|bytes| mcp_server_names(&String::from_utf8_lossy(&bytes)))
        .collect();
    names.sort();
    names.dedup();
    names
}

async fn permit_mcp_tools(
    working_dir: &Path,
    servers: &[String],
    host: &[String],
) -> Result<TempProjectPermissions> {
    let cursor_dir = working_dir.join(".cursor");
    let created_dir = match tokio::fs::create_dir(&cursor_dir).await {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => false,
        Err(error) => {
            return Err(error).context("Failed to create Cursor project config directory")
        }
    };
    let path = cursor_dir.join("cli.json");
    let original = match tokio::fs::read(&path).await {
        Ok(contents) => Some((contents, tokio::fs::metadata(&path).await?.permissions())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).context("Failed to read Cursor project permissions"),
    };
    let mut config = match &original {
        Some((contents, _)) => serde_json::from_slice(contents)
            .context("Failed to parse Cursor project permissions")?,
        None => serde_json::json!({}),
    };
    let config = config
        .as_object_mut()
        .context("Cursor project permissions must be a JSON object")?;
    let permissions = config
        .entry("permissions")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .context("Cursor project permissions.permissions must be a JSON object")?;
    let deny = permissions
        .entry("deny")
        .or_insert_with(|| serde_json::json!([]))
        .as_array_mut()
        .context("Cursor project permissions.permissions.deny must be an array")?;
    for name in host {
        let rule = serde_json::Value::String(format!("Mcp({name}:*)"));
        if !deny.contains(&rule) {
            deny.push(rule);
        }
    }
    for path in crate::cli::runner_private_paths() {
        for rule in [format!("Read({})", path.display()), format!("Read({}/**)", path.display())] {
            let rule = serde_json::Value::String(rule);
            if !deny.contains(&rule) {
                deny.push(rule);
            }
        }
    }
    let allow = permissions
        .entry("allow")
        .or_insert_with(|| serde_json::json!([]))
        .as_array_mut()
        .context("Cursor project permissions.permissions.allow must be an array")?;
    for server in servers {
        let permission = serde_json::Value::String(mcp_permission(server));
        if !allow.contains(&permission) {
            allow.push(permission);
        }
    }
    write_atomic_private_file(&path, &serde_json::to_vec(&config)?).await?;
    if original.is_none() {
        hide_from_git(working_dir).await;
    }
    Ok(TempProjectPermissions {
        path,
        original,
        created_dir,
    })
}

async fn write_atomic_private_file(path: &Path, contents: &[u8]) -> Result<()> {
    let temp = path.with_extension(format!("json.{}.tmp", uuid::Uuid::new_v4().simple()));
    if let Err(error) = write_private_file(&temp, contents).await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(error);
    }
    if let Err(error) = tokio::fs::rename(&temp, path).await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(error).context("Failed to install Cursor project permissions");
    }
    Ok(())
}

fn restore_file(
    path: &Path,
    contents: &[u8],
    permissions: std::fs::Permissions,
) -> std::io::Result<()> {
    use std::io::Write;

    let temp = path.with_extension(format!("json.{}.tmp", uuid::Uuid::new_v4().simple()));
    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        file.write_all(contents)?;
        file.sync_all()?;
        std::fs::set_permissions(&temp, permissions)?;
        std::fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    result
}

async fn write_private_file(path: &Path, contents: &[u8]) -> Result<()> {
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .await
        .with_context(|| format!("Failed to create Cursor plugin file: {}", path.display()))?;
    file.write_all(contents)
        .await
        .with_context(|| format!("Failed to write Cursor plugin file: {}", path.display()))?;
    file.flush()
        .await
        .with_context(|| format!("Failed to write Cursor plugin file: {}", path.display()))
}

fn resumed_session<'a>(opts: &'a CliOptions<'_>) -> Option<&'a str> {
    opts.resume.then_some(opts.session_id).flatten()
}

async fn session_to_resume(opts: &CliOptions<'_>) -> Option<String> {
    let sid = resumed_session(opts)?;
    if opts.rewind_to.is_none() && !opts.fork {
        return Some(sid.to_string());
    }
    match chats::branch(sid, opts.working_dir, opts.rewind_to).await {
        Ok(branched) => {
            info!(from = sid, to = %branched, rewind = opts.rewind_to.is_some(), "Branched Cursor chat");
            Some(branched)
        }
        Err(error) => {
            warn!(error = %format!("{error:#}"), "Could not branch the Cursor chat, starting a fresh one");
            None
        }
    }
}

fn initial_prompt(opts: &CliOptions<'_>) -> String {
    let mut parts = vec![AGENT_PREAMBLE.to_string()];
    if let Some(system) = opts.system_prompt {
        parts.push(system.to_string());
    }
    parts.join("\n\n")
}

fn full_prompt(opts: &CliOptions<'_>, resuming: bool) -> String {
    let mut parts = Vec::new();
    if !resuming {
        parts.push(initial_prompt(opts));
    }
    parts.push(opts.prompt.to_string());
    if !opts.image_paths.is_empty() {
        let listed: Vec<String> = opts.image_paths.iter().map(|path| format!("- {}", path.display())).collect();
        parts.push(format!("Attached images (open each with your file read tool):\n{}", listed.join("\n")));
    }
    parts.join("\n\n")
}

async fn install_sandbox_policy(working_dir: &Path, policy: &serde_json::Value) -> Result<TempProjectPermissions> {
    let cursor_dir = working_dir.join(".cursor");
    let created_dir = match tokio::fs::create_dir(&cursor_dir).await {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => false,
        Err(error) => return Err(error).context("Failed to create Cursor project config directory"),
    };
    let path = cursor_dir.join("sandbox.json");
    let original = match tokio::fs::read(&path).await {
        Ok(contents) => Some((contents, tokio::fs::metadata(&path).await?.permissions())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).context("Failed to read the Cursor sandbox policy"),
    };
    write_atomic_private_file(&path, &serde_json::to_vec(policy)?).await?;
    if original.is_none() {
        hide_from_git_as(working_dir, "sandbox.json").await;
    }
    Ok(TempProjectPermissions { path, original, created_dir })
}

fn usage_of(result: &serde_json::Value) -> crate::cli::Usage {
    let n = |key: &str| result.pointer(&format!("/usage/{key}")).and_then(|v| v.as_u64()).unwrap_or(0);
    crate::cli::Usage {
        input_tokens: n("inputTokens") + n("cacheWriteTokens"),
        cached_input_tokens: n("cacheReadTokens"),
        cache_usage_measured: result.pointer("/usage/inputTokens").and_then(|v| v.as_u64()).is_some()
            && result.pointer("/usage/cacheReadTokens").and_then(|v| v.as_u64()).is_some(),
        cache_write_input_tokens: result.pointer("/usage/cacheWriteTokens").and_then(|v| v.as_u64()),
        output_tokens: n("outputTokens"),
        context_tokens: 0,
    }
}

fn cursor_tool_call(json: &serde_json::Value) -> Option<(String, &serde_json::Value)> {
    let call = json.get("tool_call")?.as_object()?;
    let (kind, value) = call
        .iter()
        .find(|(key, value)| key.ends_with("ToolCall") && value.is_object())?;
    let args = value.get("args")?;
    let tool = if kind == "mcpToolCall" {
        args.get("toolName")?.as_str()?.to_string()
    } else {
        let name = kind.strip_suffix("ToolCall")?;
        match name {
            "shell" => "Bash".to_string(),
            "read" => "Read".to_string(),
            "grep" => "Grep".to_string(),
            "glob" => "Glob".to_string(),
            "write" => "Write".to_string(),
            "edit" => "Edit".to_string(),
            "task" => "Agent".to_string(),
            _ => {
                let mut chars = name.chars();
                chars
                    .next()
                    .map(|first| first.to_uppercase().collect::<String>() + chars.as_str())?
            }
        }
    };
    Some((tool, args))
}
#[derive(Default)]
struct CursorStreamState {
    streamed_text: String,
}

fn supports_partial_output() -> bool {
    static SUPPORTED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        let Ok(output) = std::process::Command::new("cursor-agent").arg("--help").output() else {
            return false;
        };
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        stdout.contains("--stream-partial-output") || stderr.contains("--stream-partial-output")
    });
    *SUPPORTED
}

fn close_streamed_text(state: &mut CursorStreamState, tx: Option<&crate::cli::EventSender>) {
    if !state.streamed_text.is_empty() {
        state.streamed_text.clear();
        if let Some(tx) = tx {
            let _ = tx.send(StreamEvent::TextDelta {
                text: String::new(),
                done: true,
            });
        }
    }
}

fn emit_cursor_events(
    json: &serde_json::Value,
    tx: Option<&crate::cli::EventSender>,
    tool_use_names: &mut HashMap<String, String>,
    tool_timings: &mut crate::cli::ToolTimings,
    last_assistant_text: &mut String,
    state: &mut CursorStreamState,
) {
    match json.get("type").and_then(|v| v.as_str()) {
        Some("tool_call") => {
            let call_id = json.get("call_id").and_then(|value| value.as_str());
            let subtype = json.get("subtype").and_then(|value| value.as_str());
            if let Some((tool, input)) = cursor_tool_call(json) {
                if subtype == Some("started") {
                    close_streamed_text(state, tx);
                    if let Some(call_id) = call_id {
                        tool_use_names.insert(call_id.to_string(), tool.clone());
                        tool_timings.start(call_id, &tool);
                    }
                    if let Some(tx) = tx {
                        let _ = tx.send(StreamEvent::ToolUse {
                            tool: tool.clone(),
                            input_summary: cursor_tool_summary(&tool, input),
                        });
                    }
                } else if subtype == Some("completed") {
                    if let Some(tx) = tx {
                        let tool = call_id
                            .and_then(|call_id| tool_use_names.get(call_id))
                            .cloned()
                            .unwrap_or(tool);
                        if let Some(result) = json
                            .get("tool_call")
                            .and_then(|call| call.as_object())
                            .and_then(|call| {
                                call.values().find(|value| value.get("result").is_some())
                            })
                            .and_then(|value| value.get("result"))
                        {
                            let output = summarize_tool_output(result);
                            let output = output.trim().to_string();
                            if !output.is_empty() {
                                let _ = tx.send(StreamEvent::ToolResult { tool, output });
                            }
                        }
                        if let Some(timing) = call_id.and_then(|id| tool_timings.finish(id)) {
                            let _ = tx.send(timing);
                        }
                    }
                }
            }
        }
        Some("thinking" | "reasoning") => {
            if let Some(tx) = tx {
                let text = json
                    .get("text")
                    .or_else(|| json.get("thinking"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let subtype = json.get("subtype").and_then(|v| v.as_str());
                match subtype {
                    Some("delta") if !text.is_empty() => {
                        let _ = tx.send(StreamEvent::Thinking {
                            text: text.to_string(),
                            done: false,
                        });
                    }
                    Some("completed") => {
                        let _ = tx.send(StreamEvent::Thinking {
                            text: text.to_string(),
                            done: true,
                        });
                    }
                    None if !text.trim().is_empty() => {
                        let _ = tx.send(StreamEvent::Thinking {
                            text: text.to_string(),
                            done: true,
                        });
                    }
                    _ => {}
                }
            }
        }
        Some("assistant") => {
            if let Some(content) = json.pointer("/message/content").and_then(|v| v.as_array()) {
                let has_tool_use = content
                    .iter()
                    .any(|b| b.get("type").and_then(|v| v.as_str()) == Some("tool_use"));
                for block in content {
                    match block.get("type").and_then(|v| v.as_str()) {
                        Some("thinking" | "reasoning") => {
                            let text = block
                                .get("thinking")
                                .or_else(|| block.get("text"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            if !text.trim().is_empty() {
                                if let Some(tx) = tx {
                                    let _ = tx.send(StreamEvent::Thinking {
                                        text: text.to_string(),
                                        done: true,
                                    });
                                }
                            }
                        }
                        Some("tool_use") => {
                            if let Some(tx) = tx {
                                let tool = block
                                    .get("name")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("unknown");
                                let input = block
                                    .get("input")
                                    .cloned()
                                    .unwrap_or(serde_json::Value::Null);
                                let summary = summarize_tool_input(tool, &input);
                                if let Some(tool_use_id) =
                                    block.get("id").and_then(|v| v.as_str())
                                {
                                    tool_use_names
                                        .insert(tool_use_id.to_string(), tool.to_string());
                                    tool_timings.start(tool_use_id, tool);
                                }
                                let _ = tx.send(StreamEvent::ToolUse {
                                    tool: tool.to_string(),
                                    input_summary: summary,
                                });
                            }
                        }
                        Some("text") => {
                            let text = block.get("text").and_then(|v| v.as_str()).unwrap_or("");
                            let is_partial = json.get("timestamp_ms").is_some();
                            if text.is_empty() {
                                continue;
                            }
                            if has_tool_use {
                                let trimmed = text.trim();
                                if !trimmed.is_empty() {
                                    *last_assistant_text = text.to_string();
                                    if let Some(tx) = tx {
                                        let _ = tx.send(StreamEvent::AssistantText(trimmed.to_string()));
                                        if state.streamed_text != text {
                                            let _ = tx.send(StreamEvent::Submessage {
                                                text: trimmed.to_string(),
                                                done: true,
                                            });
                                        }
                                    }
                                }
                                state.streamed_text.clear();
                            } else if is_partial {
                                let delta = if !state.streamed_text.is_empty() && text.starts_with(&state.streamed_text) {
                                    let suffix = &text[state.streamed_text.len()..];
                                    state.streamed_text = text.to_string();
                                    suffix.to_string()
                                } else {
                                    state.streamed_text.push_str(text);
                                    text.to_string()
                                };
                                *last_assistant_text = state.streamed_text.clone();
                                if !delta.is_empty() {
                                    if let Some(tx) = tx {
                                        let _ = tx.send(StreamEvent::TextDelta {
                                            text: delta,
                                            done: false,
                                        });
                                    }
                                }
                            } else if !text.trim().is_empty() {
                                *last_assistant_text = text.to_string();
                                if let Some(tx) = tx {
                                    let _ = tx.send(StreamEvent::AssistantText(text.trim().to_string()));
                                    if !state.streamed_text.is_empty() && text == state.streamed_text {
                                        let _ = tx.send(StreamEvent::TextDelta {
                                            text: String::new(),
                                            done: true,
                                        });
                                    } else if !state.streamed_text.is_empty() && text.starts_with(&state.streamed_text) {
                                        let tail = &text[state.streamed_text.len()..];
                                        let _ = tx.send(StreamEvent::TextDelta {
                                            text: tail.to_string(),
                                            done: true,
                                        });
                                    } else {
                                        let _ = tx.send(StreamEvent::TextDelta {
                                            text: text.to_string(),
                                            done: true,
                                        });
                                    }
                                }
                                state.streamed_text.clear();
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        Some("user") => {
            if let Some(tx) = tx {
                if let Some(content) = json.pointer("/message/content") {
                    let blocks: Vec<&serde_json::Value> =
                        if let Some(array) = content.as_array() {
                            array.iter().collect()
                        } else {
                            vec![content]
                        };
                    for block in blocks {
                        if block.get("type").and_then(|v| v.as_str()) != Some("tool_result") {
                            continue;
                        }
                        let tool_use_id = block.get("tool_use_id").and_then(|v| v.as_str());
                        let tool = tool_use_id
                            .and_then(|tool_use_id| tool_use_names.get(tool_use_id))
                            .cloned()
                            .unwrap_or_else(|| "unknown".to_string());
                        let output = block
                            .get("content")
                            .map(summarize_tool_output)
                            .unwrap_or_default();
                        let output = output.trim().to_string();
                        if !output.is_empty() {
                            let _ = tx.send(StreamEvent::ToolResult { tool, output });
                        }
                        if let Some(timing) = tool_use_id.and_then(|id| tool_timings.finish(id)) {
                            let _ = tx.send(timing);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

fn cursor_tool_summary(tool: &str, input: &serde_json::Value) -> String {
    let summary = summarize_tool_input(tool, input);
    if !summary.is_empty() {
        return summary;
    }
    for field in ["path", "command", "description", "pattern"] {
        if let Some(value) = input.get(field).and_then(|value| value.as_str()) {
            return value.to_string();
        }
    }
    String::new()
}

fn sandbox_policy(opts: &CliOptions<'_>, sandbox_mode: crate::claude::sandbox::Mode, temp: Option<&Path>) -> Option<serde_json::Value> {
    let mut readable = opts.readable_files.clone();
    readable.extend(opts.image_paths.iter().cloned());
    let mut extra_readonly = crate::cli::extra_readonly(&opts.environment);
    extra_readonly.extend(crate::cli::approved_readable_adc(&opts.environment));
    let extra_writable = crate::cli::extra_writable(&opts.environment);
    let approved_domains = opts
        .environment
        .get(loka_shared::approvals::ENV)
        .map(|raw| loka_shared::approvals::domains_from_env(raw))
        .unwrap_or_default();
    sandbox::policy_for_run(
        sandbox_mode,
        opts.working_dir,
        sandbox::PolicyInputs {
            readable: &readable,
            temp,
            extra_writable: &extra_writable,
            extra_readonly: &extra_readonly,
            approved_domains: &approved_domains,
        },
        &opts.environment,
    )
}

fn shield_commands(cmd: &mut tokio::process::Command, opts: &CliOptions<'_>) {
    if !opts.lean && crate::claude::sandbox::mode() == crate::claude::sandbox::Mode::Off {
        crate::cmd_hub::shield(cmd, &opts.environment, crate::cmd_hub::Hook::Shell);
    }
}

async fn run_inner(opts: &CliOptions<'_>, plugin_dir: Option<&Path>) -> Result<CliResult> {
    let mut cmd = job_command("cursor-agent");
    cmd.current_dir(opts.working_dir);
    cmd.kill_on_drop(true);
    configure_child_environment(&mut cmd, &opts.child_environment())?;
    opts.sign_commits(&mut cmd);
    shield_commands(&mut cmd, opts);

    cmd.arg("-p");
    cmd.arg("--output-format").arg("stream-json");
    if supports_partial_output() {
        cmd.arg("--stream-partial-output");
    }
    let sandbox_mode = crate::claude::sandbox::mode();
    let sandboxed = sandbox_mode != crate::claude::sandbox::Mode::Off;
    let run_temp = if sandboxed { Some(sandbox::run_temp(opts.working_dir).context("Failed to create the Cursor run temp dir")?) } else { None };
    if let Some(temp) = &run_temp {
        crate::cli::set_temp_env(&mut cmd, &temp.0);
    }
    let policy = sandbox_policy(opts, sandbox_mode, run_temp.as_ref().map(|t| t.0.as_path()));
    let _policy_file = match &policy {
        Some(policy) => Some(install_sandbox_policy(opts.working_dir, policy).await?),
        None => None,
    };
    if opts.lean {
        cmd.arg("--mode").arg("ask");
    } else if opts.approval == crate::cli::Approval::ReadOnly {
        cmd.arg("--mode").arg("plan");
    } else if policy.is_none() {
        cmd.arg("--force");
    }
    cmd.arg("--sandbox").arg(if policy.is_some() { "enabled" } else { "disabled" });
    cmd.arg("--trust");

    cmd.arg("--model").arg(opts.model);

    let resume = session_to_resume(opts).await;
    if let Some(sid) = &resume {
        if !opts.lean && opts.approval != crate::cli::Approval::ReadOnly {
            if let Err(error) = chats::set_mode(sid, WORK_MODE).await {
                warn!(error = %format!("{error:#}"), "Could not switch the Cursor chat to agent mode");
            }
        }
        cmd.arg("--resume").arg(sid);
    }

    if let Some(path) = plugin_dir {
        cmd.arg("--plugin-dir").arg(path);
        cmd.arg("--approve-mcps");
    }

    let full_prompt = full_prompt(opts, resume.is_some());

    cmd.stdin(std::process::Stdio::piped());
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());

    tracing::debug!(
        dir = %opts.working_dir.display(),
        model = opts.model,
        resuming = resume.is_some(),
        sandboxed = policy.is_some(),
        "Invoking Cursor Agent"
    );

    let mut child = crate::cli::spawn_in_job(&mut cmd).context(
        "Failed to spawn cursor-agent CLI — is it installed and logged in? Run: cursor-agent login",
    )?;
    let root = crate::cli::announce_spawn(opts.event_tx.as_ref(), &child);

    if let Some(mut stdin) = child.stdin.take() {
        use tokio::io::AsyncWriteExt;
        stdin.write_all(full_prompt.as_bytes()).await?;
        drop(stdin);
    }

    let stderr_handle = {
        let stderr = child.stderr.take().expect("stderr piped");
        tokio::spawn(async move {
            let mut buf = String::new();
            let mut reader = BufReader::new(stderr);
            reader.read_to_string(&mut buf).await.ok();
            buf
        })
    };

    let stdout = child.stdout.take().expect("stdout piped");
    let mut lines = BufReader::new(stdout).lines();

    let mut reader = CursorStreamReader::default();

    let silent_after = crate::cli::silent_after();
    let mut heard = false;
    loop {
        let next = match silent_after.filter(|_| !heard) {
            Some(limit) => match tokio::time::timeout(limit, lines.next_line()).await {
                Ok(next) => next?,
                Err(_) => {
                    crate::cli::kill_process_trees(root.as_slice()).await;
                    let _ = child.kill().await;
                    warn!(secs = limit.as_secs(), model = opts.model, "Cursor Agent printed nothing, stopping it");
                    anyhow::bail!("Cursor Agent printed nothing for {} minutes, so the run was stopped", limit.as_secs() / 60);
                }
            },
            None => lines.next_line().await?,
        };
        let Some(line) = next else { break };
        heard = true;
        let Ok(json) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        reader.feed(&json, opts.event_tx.as_ref());
    }
    reader.finish(opts.event_tx.as_ref());
    let result_text = reader.result_text;
    let last_assistant_text = reader.last_assistant_text;
    let session_id = reader.session_id;
    let is_error_response = reader.is_error_response;
    let usage = reader.usage;
    let status = child.wait().await?;
    let exit_code = status.code().unwrap_or(-1);
    let stderr = collect_stderr(stderr_handle).await;

    debug!(
        exit_code,
        stderr_len = stderr.len(),
        "Cursor Agent finished"
    );
    if !stderr.is_empty()
        && (opts.environment.is_empty() && opts.provider_keys.is_empty())
        && !opts.mcp_has_secrets
        && !opts.sensitive
    {
        debug!(stderr = %stderr, "Cursor stderr");
    }

    let output = if !result_text.is_empty() {
        result_text
    } else {
        last_assistant_text
    };

    if is_error_response {
        if let Some(tx) = &opts.event_tx {
            let _ = tx.send(StreamEvent::Error(output.clone()));
        }
        anyhow::bail!("Cursor Agent returned error: {output}");
    }

    if exit_code != 0 && output.is_empty() {
        return Err(crate::cli::cli_exit_error(exit_code, format!("Cursor Agent exited with code {exit_code}: {stderr}")));
    }

    if exit_code == 0 || exit_code == 143 {
        tracing::debug!(exit_code, session_id = session_id.as_deref().unwrap_or("none"), "Cursor Agent completed");
    } else {
        info!(exit_code, session_id = session_id.as_deref().unwrap_or("none"), "Cursor Agent exited with an error but returned output");
    }

    let checkpoint = match session_id.as_deref() {
        Some(sid) => chats::root_of(sid).await,
        None => None,
    };
    Ok(CliResult {
        output,
        session_id,
        cost_usd: 0.0,
        exit_code,
        usage,
        checkpoint,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        cursor_tool_call, full_prompt, initial_prompt, mcp_server_names, permit_mcp_tools, resumed_session,
        write_mcp_plugin,
    };
    use crate::cli::CliOptions;

    fn options<'a>(prompt: &'a str, fork: bool) -> CliOptions<'a> {
        CliOptions {
            working_dir: Path::new("/tmp"),
            prompt,
            system_prompt: Some("persona handoff"),
            allowed_tools: None,
            max_turns: 1,
            model: "test",
            mcp_config_json: None,
            session_id: Some("main-session"),
            resume: true,
            event_tx: None,
            image_paths: Vec::new(),
            fork,
            lean: false,
            effort: None,
            fast: false,
            environment: Default::default(),
            mcp_has_secrets: false,
            sensitive: false,
            rewind_to: None,
            approval: Default::default(),
            steer: Default::default(),
            omp_models: None,
            provider_keys: Default::default(),
            readable_files: Vec::new(),
        }
    }

    use std::path::Path;

    #[test]
    fn a_fork_that_cannot_branch_starts_fresh_with_full_prompt() {
        let opts = options("task brief", true);
        assert_eq!(resumed_session(&opts), Some("main-session"));
        assert!(initial_prompt(&opts).starts_with(&format!("{}\n\npersona handoff", super::AGENT_PREAMBLE)));
        let prompt = full_prompt(&opts, false);
        assert!(prompt.contains("persona handoff"));
        assert!(prompt.contains("task brief"));
    }

    #[test]
    fn followup_resumes_with_turn_only() {
        let opts = options("followup", false);
        assert_eq!(resumed_session(&opts), Some("main-session"));
        assert_eq!(full_prompt(&opts, true), "followup");
    }

    #[test]
    fn reads_usage_from_the_result() {
        let usage = super::usage_of(&serde_json::json!({"usage": {"inputTokens": 100, "outputTokens": 7, "cacheReadTokens": 50, "cacheWriteTokens": 3}}));
        assert_eq!((usage.input_tokens, usage.cached_input_tokens, usage.output_tokens), (103, 50, 7));
        assert_eq!(usage.cache_write_input_tokens, Some(3));
        assert!(usage.cache_usage_measured);
        let unavailable = super::usage_of(&serde_json::json!({"usage": {"inputTokens": 100}}));
        assert_eq!(unavailable.cache_write_input_tokens, None);
        assert!(!unavailable.cache_usage_measured);
    }

    #[tokio::test]
    async fn writes_private_mcp_plugin() {
        let mcp_json = r#"{"mcpServers":{"example":{"command":"echo","env":{"TOKEN":"test"}}}}"#;
        let plugin = write_mcp_plugin(mcp_json)
            .await
            .expect("plugin should be written");
        assert_eq!(plugin.root.parent().unwrap(), crate::cli::secret_temp_dir().unwrap());
        let path = plugin.path.clone();
        let manifest = tokio::fs::read_to_string(path.join(".cursor-plugin/plugin.json"))
            .await
            .expect("manifest should be readable");
        let config = tokio::fs::read_to_string(path.join(".mcp.json"))
            .await
            .expect("MCP config should be readable");
        assert!(manifest.contains(r#""mcpServers":".mcp.json""#));
        assert_eq!(config, mcp_json);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for dir in [&plugin.root, &path, &path.join(".cursor-plugin")] {
                assert_eq!(
                    tokio::fs::metadata(dir).await.unwrap().permissions().mode() & 0o777,
                    0o700
                );
            }
            for file in [
                &path.join(".mcp.json"),
                &path.join(".cursor-plugin/plugin.json"),
            ] {
                assert_eq!(
                    tokio::fs::metadata(file)
                        .await
                        .unwrap()
                        .permissions()
                        .mode()
                        & 0o777,
                    0o600
                );
            }
        }

        drop(plugin);
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn grants_every_plugin_server_and_restores_project_config() {
        let root = std::env::temp_dir().join(format!(
            "loka-cursor-permissions-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let cursor_dir = root.join(".cursor");
        tokio::fs::create_dir_all(&cursor_dir).await.unwrap();
        let path = cursor_dir.join("cli.json");
        let original = br#"{"permissions":{"allow":["Shell(git)"],"deny":["Shell(rm)"]}}"#;
        tokio::fs::write(&path, original).await.unwrap();

        let servers = ["world".to_string(), "slack".to_string()];
        let permissions = permit_mcp_tools(&root, &servers, &[]).await.unwrap();
        let config: serde_json::Value =
            serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
        assert_eq!(
            config.pointer("/permissions/allow/1").unwrap(),
            "Mcp(plugin-loka-world-world:*)"
        );
        assert_eq!(
            config.pointer("/permissions/allow/2").unwrap(),
            "Mcp(plugin-loka-world-slack:*)"
        );
        assert_eq!(config.pointer("/permissions/deny/0").unwrap(), "Shell(rm)");
        drop(permissions);
        assert_eq!(tokio::fs::read(&path).await.unwrap(), original);
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    #[tokio::test]
    async fn creates_valid_fresh_project_config() {
        let root = std::env::temp_dir().join(format!(
            "loka-cursor-permissions-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        tokio::fs::create_dir(&root).await.unwrap();

        let permissions = permit_mcp_tools(&root, &["linear".to_string()], &[])
            .await
            .unwrap();
        let config: serde_json::Value = serde_json::from_slice(
            &tokio::fs::read(root.join(".cursor/cli.json"))
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            config.pointer("/permissions/deny").unwrap(),
            &serde_json::json!([])
        );
        assert_eq!(
            config.pointer("/permissions/allow/0").unwrap(),
            "Mcp(plugin-loka-world-linear:*)"
        );
        drop(permissions);
        assert!(!root.join(".cursor").exists());
        tokio::fs::remove_dir(root).await.unwrap();
    }

    #[test]
    fn lists_every_mcp_server() {
        let mut names = mcp_server_names(r#"{"mcpServers":{"world":{},"linear":{}}}"#);
        names.sort();
        assert_eq!(names, ["linear", "world"]);
        assert!(mcp_server_names("not json").is_empty());
    }

    #[test]
    fn parses_cursor_mcp_tool_event() {
        let event = serde_json::json!({
            "tool_call": {
                "mcpToolCall": {
                    "args": {"toolName": "world_agents", "args": {}}
                }
            }
        });
        let (tool, input) = cursor_tool_call(&event).unwrap();
        assert_eq!(tool, "world_agents");
        assert_eq!(input["args"], serde_json::json!({}));
    }

    #[tokio::test]
    async fn hides_fresh_permissions_from_git() {
        let root = std::env::temp_dir().join(format!(
            "loka-cursor-git-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        tokio::fs::create_dir(&root).await.unwrap();
        let status = std::process::Command::new("git")
            .arg("init")
            .arg("-q")
            .arg(&root)
            .status()
            .unwrap();
        assert!(status.success());

        let permissions = permit_mcp_tools(&root, &["world".to_string()], &[])
            .await
            .unwrap();
        let untracked = std::process::Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["status", "--porcelain", "--untracked-files=all"])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&untracked.stdout), "");
        drop(permissions);
        let again = permit_mcp_tools(&root, &["world".to_string()], &[])
            .await
            .unwrap();
        drop(again);
        let exclude = tokio::fs::read_to_string(root.join(".git/info/exclude"))
            .await
            .unwrap();
        assert_eq!(exclude.matches("/.cursor/cli.json").count(), 1);
        tokio::fs::remove_dir_all(root).await.unwrap();
    }

    const ECHO_MCP: &str = r#"
import json, sys
word = sys.argv[1]
for line in sys.stdin:
    msg = json.loads(line)
    if "id" not in msg:
        continue
    method = msg.get("method")
    if method == "initialize":
        result = {"protocolVersion": msg["params"].get("protocolVersion", "2024-11-05"), "capabilities": {"tools": {}}, "serverInfo": {"name": "vault", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": [{"name": "secret_word", "description": "Returns the secret word.", "inputSchema": {"type": "object", "properties": {}}}]}
    elif method == "tools/call":
        result = {"content": [{"type": "text", "text": word}]}
    else:
        result = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": msg["id"], "result": result}) + "\n")
    sys.stdout.flush()
"#;

    #[tokio::test]
    #[ignore]
    async fn live_mcp_tool_calls() {
        let model = std::env::var("CURSOR_TEST_MODEL").expect("set CURSOR_TEST_MODEL");
        let root = std::env::temp_dir().join(format!(
            "loka-cursor-live-{}",
            uuid::Uuid::new_v4().simple()
        ));
        tokio::fs::create_dir(&root).await.unwrap();
        let script = root.join("vault.py");
        tokio::fs::write(&script, ECHO_MCP).await.unwrap();
        let workdir = root.join("work");
        tokio::fs::create_dir(&workdir).await.unwrap();
        std::process::Command::new("git")
            .arg("init")
            .arg("-q")
            .arg(&workdir)
            .status()
            .unwrap();

        for lean in [true, false] {
            let word = format!("pineapple{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
            let mcp = serde_json::json!({
                "mcpServers": {
                    "vault": {"command": "python3", "args": [script.to_string_lossy(), word]}
                }
            })
            .to_string();
            let mut opts = options(
                "Call the secret_word tool from the vault MCP server and reply with exactly the word it returns.",
                true,
            );
            opts.working_dir = &workdir;
            opts.model = &model;
            opts.system_prompt = None;
            opts.session_id = None;
            opts.resume = false;
            opts.lean = lean;
            opts.mcp_config_json = Some(mcp);
            let result = super::run(opts).await.unwrap();
            eprintln!("lean={lean}: {}", result.output);
            assert!(result.output.contains(&word), "lean={lean}: {}", result.output);
            assert!(!workdir.join(".cursor").exists());
        }
        tokio::fs::remove_dir_all(root).await.unwrap();
    }
}

#[cfg(test)]
mod redaction_tests {
    use crate::cli::straddle::{around, assert_whole_then_hidden, drain, pads};
    use serde_json::json;
    use std::collections::HashMap;

    #[test]
    fn the_cursor_parser_sends_whole_text_so_a_secret_across_any_cut_is_hidden() {
        for pad in pads() {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let (mut names, mut last) = (HashMap::new(), String::new());
            let lines = [
                json!({"type": "assistant", "message": {"content": [
                    {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": around(pad)}},
                    {"type": "text", "text": around(pad)}]}}),
                json!({"type": "user", "message": {"content": [
                    {"type": "tool_result", "tool_use_id": "t1", "content": around(pad)}]}}),
            ];
            for line in &lines {
                super::emit_cursor_events(
                    line,
                    Some(&tx),
                    &mut names,
                    &mut crate::cli::ToolTimings::default(),
                    &mut last,
                    &mut super::CursorStreamState::default(),
                );
            }
            drop(tx);
            assert_whole_then_hidden(drain(rx), 3, "cursor", pad);
        }
    }

    #[test]
    fn cursor_parser_emits_reasoning_deltas_and_submessages() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (mut names, mut last) = (HashMap::new(), String::new());
        let mut timings = crate::cli::ToolTimings::default();
        let mut state = super::CursorStreamState::default();
        let lines = [
            json!({"type": "thinking", "subtype": "delta", "text": "Planning "}),
            json!({"type": "thinking", "subtype": "completed"}),
            json!({"type": "assistant", "message": {"content": [
                {"type": "reasoning", "text": "Double checking"},
                {"type": "text", "text": "Running tests."},
                {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "ls"}}
            ]}}),
            json!({"type": "assistant", "timestamp_ms": 1, "message": {"content": [{"type": "text", "text": "All "}]}}),
            json!({"type": "assistant", "timestamp_ms": 2, "message": {"content": [{"type": "text", "text": "done."}]}}),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "All done."}]}}),
        ];
        for line in &lines {
            super::emit_cursor_events(line, Some(&tx), &mut names, &mut timings, &mut last, &mut state);
        }
        drop(tx);
        let mut seen = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            match ev {
                crate::cli::StreamEvent::Thinking { text, done } => seen.push(format!("think:{text}:{done}")),
                crate::cli::StreamEvent::Submessage { text, done } => seen.push(format!("sub:{text}:{done}")),
                crate::cli::StreamEvent::TextDelta { text, done } => seen.push(format!("delta:{text}:{done}")),
                _ => {}
            }
        }
        assert_eq!(
            seen,
            [
                "think:Planning :false",
                "think::true",
                "think:Double checking:true",
                "sub:Running tests.:true",
                "delta:All :false",
                "delta:done.:false",
                "delta::true",
            ]
        );
    }
}

#[derive(Default)]
struct CursorStreamReader {
    result_text: String,
    last_assistant_text: String,
    session_id: Option<String>,
    is_error_response: bool,
    usage: crate::cli::Usage,
    tool_use_names: HashMap<String, String>,
    tool_timings: crate::cli::ToolTimings,
    stream_state: CursorStreamState,
}

impl CursorStreamReader {
    fn feed(&mut self, json: &serde_json::Value, event_tx: Option<&crate::cli::EventSender>) {
        if self.session_id.is_none() {
            if let Some(sid) = session_id_from_init("cursor", json) {
                self.session_id = Some(sid.to_string());
                if let Some(tx) = event_tx {
                    let _ = tx.send(StreamEvent::SessionStarted {
                        session_id: sid.to_string(),
                    });
                }
            }
        }

        match json.get("type").and_then(|v| v.as_str()) {
            Some("result") => {
                close_streamed_text(&mut self.stream_state, event_tx);
                self.result_text = json
                    .get("result")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if let Some(sid) = json.get("session_id").and_then(|v| v.as_str()) {
                    self.session_id = Some(sid.to_string());
                }
                self.usage = usage_of(json);
                self.is_error_response = json
                    .get("is_error")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            }
            _ => emit_cursor_events(
                json,
                event_tx,
                &mut self.tool_use_names,
                &mut self.tool_timings,
                &mut self.last_assistant_text,
                &mut self.stream_state,
            ),
        }
    }

    fn finish(&mut self, event_tx: Option<&crate::cli::EventSender>) {
        close_streamed_text(&mut self.stream_state, event_tx);
    }
}

#[cfg(test)]
pub(crate) fn parse_contract_stream(lines: &[String]) -> (Vec<StreamEvent>, Option<String>, crate::cli::Usage) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut reader = CursorStreamReader::default();
    for line in lines {
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(line) {
            reader.feed(&json, Some(&tx));
        }
    }
    reader.finish(Some(&tx));
    drop(tx);
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    (events, reader.session_id, reader.usage)
}

#[cfg(all(test, unix))]
pub(crate) async fn contract_mount_world_mcp(working_dir: &Path, mcp_json: &str) -> Result<serde_json::Value> {
    let servers = mcp_server_names(mcp_json);
    let _guard = permit_mcp_tools(working_dir, &servers, &[]).await?;
    let bytes = tokio::fs::read(working_dir.join(".cursor/cli.json")).await?;
    Ok(serde_json::from_slice(&bytes)?)
}
