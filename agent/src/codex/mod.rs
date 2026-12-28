use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tracing::{debug, info};

pub mod app_server;

use crate::claude::sandbox;
use crate::cli::{
    collect_stderr, configure_child_environment, job_command, own_cli_state, session_id_from_init, summarize_tool_output,
    valid_environment_name, CliOptions, CliResult, StreamEvent,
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

pub fn home() -> Option<std::path::PathBuf> {
    std::env::var_os("CODEX_HOME")
        .filter(|dir| !dir.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| loka_shared::platform::home_dir().filter(|dir| !dir.is_empty()).map(|home| std::path::PathBuf::from(home).join(".codex")))
}

fn chatgpt_login(auth: &str) -> bool {
    let Ok(auth) = serde_json::from_str::<serde_json::Value>(auth) else {
        return false;
    };
    if let Some(mode) = auth.get("auth_mode").and_then(|mode| mode.as_str()) {
        return mode.to_ascii_lowercase().starts_with("chatgpt");
    }
    let has_key = auth.get("OPENAI_API_KEY").and_then(|key| key.as_str()).is_some_and(|key| !key.trim().is_empty());
    !has_key && auth.get("tokens").is_some_and(|tokens| !tokens.is_null())
}

pub(crate) fn exec_uses_chatgpt_login(cmd: &tokio::process::Command) -> bool {
    let codex_key = cmd.as_std().get_envs().any(|(name, value)| name == "CODEX_API_KEY" && value.is_some_and(|value| !value.is_empty()));
    uses_chatgpt_login(cmd, codex_key)
}

pub(crate) fn uses_chatgpt_login(cmd: &tokio::process::Command, api_key_login: bool) -> bool {
    if api_key_login {
        return false;
    }
    let env: std::collections::HashMap<String, String> = cmd
        .as_std()
        .get_envs()
        .filter_map(|(name, value)| Some((name.to_str()?.to_string(), value?.to_str()?.to_string())))
        .collect();
    let dir = env
        .get("CODEX_HOME")
        .filter(|dir| !dir.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| env.get(loka_shared::platform::HOME_VAR).filter(|dir| !dir.is_empty()).and_then(|home| loka_shared::platform::child_home(home.into())).map(|home| home.join(".codex")))
        .or_else(home);
    let Some(dir) = dir else { return false };
    match std::fs::read_to_string(dir.join("auth.json")) {
        Ok(auth) => chatgpt_login(&auth),
        Err(_) => std::fs::read_to_string(dir.join("config.toml")).is_ok_and(|config| keyring_login(&config)),
    }
}

fn keyring_login(config: &str) -> bool {
    config
        .lines()
        .map(|line| line.split('#').next().unwrap_or_default().trim())
        .take_while(|line| !line.starts_with('['))
        .filter_map(|line| line.strip_prefix("cli_auth_credentials_store")?.trim_start().strip_prefix('='))
        .any(|value| matches!(value.trim().trim_matches(|c| c == '"' || c == '\''), "keyring" | "auto"))
}

pub fn rollout_thread_id(name: &str) -> Option<&str> {
    let stem = name.strip_prefix("rollout-")?.strip_suffix(".jsonl")?;
    let id = stem.get(stem.len().checked_sub(36)?..)?;
    (id.len() == 36 && id.bytes().enumerate().all(|(i, b)| if [8, 13, 18, 23].contains(&i) { b == b'-' } else { b.is_ascii_hexdigit() }))
        .then_some(id)
}

pub fn find_rollout(sessions: &std::path::Path, thread_id: &str) -> Option<std::path::PathBuf> {
    let mut dirs = vec![sessions.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<std::path::PathBuf> = Vec::new();
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                children.push(entry.path());
            } else if kind.is_file() && entry.file_name().to_str().and_then(rollout_thread_id) == Some(thread_id) {
                return Some(entry.path());
            }
        }
        children.sort();
        dirs.extend(children);
    }
    None
}

pub(crate) fn context_of(usage: &serde_json::Value) -> u64 {
    let n = |keys: [&str; 2]| keys.iter().find_map(|key| usage.get(*key).and_then(|v| v.as_u64()));
    n(["totalTokens", "total_tokens"])
        .unwrap_or_else(|| n(["inputTokens", "input_tokens"]).unwrap_or(0) + n(["outputTokens", "output_tokens"]).unwrap_or(0))
}

fn rollout_context_tokens(thread_id: &str) -> Option<u64> {
    let rollout = find_rollout(&home()?.join("sessions"), thread_id)?;
    let text = std::fs::read_to_string(rollout).ok()?;
    text.lines().rev().find_map(|line| {
        if !line.contains("\"token_count\"") {
            return None;
        }
        let event: serde_json::Value = serde_json::from_str(line).ok()?;
        event.pointer("/payload/info/last_token_usage").map(context_of)
    })
}

pub async fn run(opts: CliOptions<'_>) -> Result<CliResult> {
    if crate::cli::compaction_run("codex", &opts) {
        let thread = opts.session_id.unwrap_or_default();
        return app_server::compact(&opts, thread).await;
    }
    if !opts.lean && opts.rewind_to.is_none() {
        if let Some(steer) = opts.steer.take() {
            return run_steerable(&opts, steer).await;
        }
    }
    let (Some(head), Some(sid), true) = (opts.rewind_to, opts.session_id, opts.resume) else {
        return run_exec(opts).await;
    };
    let rewound = app_server::rewind(&opts, sid, head).await?;
    info!(from = sid, to = rewound.as_deref().unwrap_or("fresh"), "Rewound Codex thread");
    run_exec(CliOptions {
        session_id: rewound.as_deref(),
        resume: rewound.is_some(),
        fork: false,
        rewind_to: None,
        approval: Default::default(),
        ..opts
    })
    .await
}

async fn run_steerable(opts: &CliOptions<'_>, steer: crate::cli::SteerReceiver) -> Result<CliResult> {
    let started = std::time::Instant::now();
    info!(dir = %opts.working_dir.display(), model = opts.model, fork = opts.fork, "Invoking Codex app-server with steering");
    let mut server = crate::codex::app_server::AppServer::spawn(opts).await?;
    let outcome = server.work(opts, started, steer).await;
    let tail = if outcome.is_err() { server.finish_stderr().await } else { server.stderr_tail() };
    let uid = crate::cli::JobUid::current();
    tokio::spawn(async move {
        server.shutdown().await;
        drop(uid);
    });
    match outcome {
        Ok((result, _)) => Ok(result),
        Err(error) => {
            let error = crate::codex::app_server::with_stderr(error, &tail, opts);
            if let Some(tx) = &opts.event_tx {
                let message = crate::codex::app_server::scrub_stderr(&opts.redactor(), &loka_shared::cli_errors::chain(&error));
                if !message.is_empty() {
                    let _ = tx.send(StreamEvent::Error(message));
                }
            }
            Err(error)
        }
    }
}

fn work_effort(explicit: Option<&str>, lean: bool) -> Option<String> {
    if let Some(effort) = explicit {
        return loka_shared::backends::clamp_effort("codex", "", Some(effort));
    }
    if lean {
        return None;
    }
    match std::env::var("WORLD_CODEX_EFFORT") {
        Ok(value) if value.trim().is_empty() || value == "default" => None,
        Ok(value) => loka_shared::backends::clamp_effort("codex", "", Some(&value)).or(Some(value)),
        Err(_) => Some("high".to_string()),
    }
}

const LEAN_OFF_FEATURES: &[&str] = &[
    "multi_agent",
    "image_generation",
    "browser_use",
    "browser_use_external",
    "computer_use",
    "apps",
    "plugins",
    "goals",
    "view_image",
    "skill_search",
    "tool_suggest",
    "sleep_tool",
    "in_app_browser",
    "workspace_dependencies",
    "worktrees",
    "hooks",
    "mentions_v2",
    "realtime_conversation",
];

const SHELL_FEATURES: &[&str] = &["shell_tool", "unified_exec", "apply_patch_freeform"];

pub(crate) fn lean_overrides(opts: &CliOptions<'_>) -> Vec<String> {
    lean_overrides_for(opts, sandbox::mode())
}

fn lean_overrides_for(opts: &CliOptions<'_>, mode: sandbox::Mode) -> Vec<String> {
    if !opts.lean {
        return Vec::new();
    }
    let shell_safe = !opts.readable_files.is_empty() && mode != sandbox::Mode::Off;
    let shell: &[&str] = if shell_safe { &[] } else { SHELL_FEATURES };
    LEAN_OFF_FEATURES.iter().chain(shell).map(|feature| format!("features.{feature}=false")).collect()
}

pub(crate) async fn writable_roots(dir: &Path, extra: &[PathBuf]) -> Vec<PathBuf> {
    let env_dir = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    let mut roots: Vec<PathBuf> = crate::cli::git_common_dir(dir).await.into_iter().collect();
    roots.extend(crate::cli::own_temp_dirs(dir));
    roots.extend(env_dir("WORLD_RUNNER_CODEX_STATE_DIR"));
    roots.extend(extra.iter().flat_map(|path| crate::cli::both_spellings(path)));
    if crate::cli::JobUid::current().is_none() {
        roots.extend(owner_cache_roots(loka_shared::platform::home_dir().filter(|home| !home.is_empty()).map(PathBuf::from).as_deref()));
    }
    let homes: Vec<PathBuf> = env_dir("CODEX_HOME").into_iter().collect();
    roots.retain(|root| away_from(root, &homes));
    let mut deduped = Vec::new();
    for root in roots {
        if !deduped.contains(&root) {
            deduped.push(root);
        }
    }
    deduped
}

fn away_from(root: &Path, homes: &[PathBuf]) -> bool {
    let forms = |path: &Path| {
        let mut forms = loka_shared::platform::path_aliases(path);
        forms.push(path.to_path_buf());
        forms
    };
    let roots = forms(root);
    homes.iter().flat_map(|home| forms(home)).all(|home| roots.iter().all(|root| !home.starts_with(root) && !root.starts_with(&home)))
}

fn owner_cache_roots(home: Option<&Path>) -> Vec<PathBuf> {
    home.map(crate::claude::sandbox::writable_in).unwrap_or_default().into_iter().filter(|root| root.is_dir()).collect()
}

pub(crate) fn shell_environment_overrides(granted: &BTreeMap<String, String>) -> Result<Vec<String>> {
    let (include, exclude) = crate::cli::shell_environment_patterns(granted);
    Ok(vec![
        "shell_environment_policy.inherit=\"all\"".to_string(),
        "shell_environment_policy.ignore_default_excludes=true".to_string(),
        format!("shell_environment_policy.exclude={}", serde_json::to_string(&exclude)?),
        format!("shell_environment_policy.include_only={}", serde_json::to_string(&include)?),
    ])
}

pub(crate) fn sandbox_spec(opts: &CliOptions<'_>, cmd: &tokio::process::Command, chatgpt_login: bool) -> crate::sandbox_wrap::Spec {
    let mut readable = opts.readable_files.clone();
    readable.extend(opts.image_paths.iter().cloned());
    let state: Vec<PathBuf> = child_codex_home(cmd).into_iter().collect();
    crate::sandbox_wrap::Spec {
        working_dir: opts.working_dir.to_path_buf(),
        read_only: opts.lean || opts.approval == crate::cli::Approval::ReadOnly,
        readable,
        hidden: Vec::new(),
        hide_github_logins: opts.environment.contains_key(crate::github_gate::SOCKET_ENV),
        state,
        allow_codex_auth: chatgpt_login,
    }
}

async fn run_exec(opts: CliOptions<'_>) -> Result<CliResult> {
    let mut cmd = job_command("codex");
    cmd.current_dir(opts.working_dir);
    cmd.kill_on_drop(true);
    configure_child_environment(&mut cmd, &opts.child_environment())?;
    opts.sign_commits(&mut cmd);
    let chatgpt_login = exec_uses_chatgpt_login(&cmd);
    let shielded = crate::key_proxy::shield_codex(&mut cmd, chatgpt_login);
    let outer_sandbox = app_server::uses_outer_sandbox(&opts);

    let resuming = opts.session_id.is_some();
    cmd.arg("exec");
    for value in shielded.openai_base().map(crate::key_proxy::codex_overrides).unwrap_or_default() {
        cmd.arg("-c").arg(value);
    }
    for value in shell_environment_overrides(&opts.environment)?.into_iter().chain(shielded.codex_shell_overrides()) {
        cmd.arg("-c").arg(value);
    }
    for value in lean_overrides(&opts) {
        cmd.arg("-c").arg(value);
    }
    cmd.arg("--skip-git-repo-check");
    if outer_sandbox {
        cmd.arg("--dangerously-bypass-approvals-and-sandbox");
    } else {
        match app_server::sandbox_of(&opts) {
            "read-only" => {
                cmd.arg("--sandbox").arg("read-only");
            }
            "workspace-write" => {
                cmd.arg("--approve-for-me");
                cmd.arg("-c").arg("sandbox_workspace_write.network_access=true");
                let roots = writable_roots(opts.working_dir, &crate::cli::extra_writable(&opts.environment)).await;
                if !roots.is_empty() {
                    cmd.arg("-c").arg(format!("sandbox_workspace_write.writable_roots={}", serde_json::to_string(&roots)?));
                }
            }
            _ => {
                cmd.arg("--dangerously-bypass-approvals-and-sandbox");
            }
        }
    }
    cmd.arg("--json");
    cmd.arg("--model").arg(opts.model);
    if let Some(effort) = work_effort(opts.effort, opts.lean) {
        cmd.arg("-c").arg(format!("model_reasoning_effort=\"{effort}\""));
    }
    if opts.fast {
        cmd.arg("-c").arg("service_tier=\"fast\"");
    }
    mcp_args(&mut cmd, &opts)?;
    let images: Vec<String> = opts.image_paths.iter().map(|p| format!("--image={}", p.display())).collect();
    if let Some(sid) = opts.session_id {
        cmd.arg(if opts.fork { "fork" } else { "resume" }).args(&images).arg(sid).arg("-");
    } else {
        cmd.args(&images).arg("-");
    }

    let full_prompt = full_prompt(&opts);

    let (mut cmd, _sandbox_temp) = if outer_sandbox {
        let spec = sandbox_spec(&opts, &cmd, chatgpt_login);
        crate::sandbox_wrap::wrap("codex", cmd, &spec, &opts.environment)?
    } else {
        (cmd, None)
    };

    cmd.stdin(std::process::Stdio::piped());
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());

    info!(
        dir = %opts.working_dir.display(),
        model = opts.model,
        resuming,
        outer_sandbox,
        "Invoking Codex CLI"
    );

    let state = own_cli_state().await;
    let mut child = crate::cli::spawn_in_job(&mut cmd).context(
        "Failed to spawn codex CLI — is it installed? Run: npm install -g @openai/codex",
    )?;
    crate::cli::announce_spawn(opts.event_tx.as_ref(), &child);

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
    let _ = tokio::time::timeout(std::time::Duration::from_secs(30), lines.get_mut().fill_buf()).await;
    drop(state);

    let mut reader = CodexStreamReader::default();

    while let Some(line) = lines.next_line().await? {
        let Ok(json) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        if reader.feed(&json, opts.event_tx.as_ref()) {
            break;
        }
    }

    let completed = reader.completed;
    let total_input_tokens = reader.total_input_tokens;
    let total_output_tokens = reader.total_output_tokens;
    let session_id = reader.session_id.clone();
    let context_tokens = match session_id.clone() {
        Some(thread) if completed => tokio::task::spawn_blocking(move || rollout_context_tokens(&thread)).await.ok().flatten().unwrap_or(0),
        _ => 0,
    };
    let usage = reader.usage(context_tokens);
    let last_agent_message = reader.last_agent_message;
    if completed && !last_agent_message.is_empty() {
        let uid = crate::cli::JobUid::current();
        tokio::spawn(async move {
            let drain = async {
                while let Ok(Some(_)) = lines.next_line().await {}
                child.wait().await
            };
            if tokio::time::timeout(std::time::Duration::from_secs(30), drain).await.is_err() {
                let _ = child.kill().await;
            }
            drop(stderr_handle);
            drop(uid);
        });
        info!(
            input_tokens = total_input_tokens,
            output_tokens = total_output_tokens,
            "Codex CLI completed"
        );
        return Ok(CliResult {
            output: last_agent_message,
            session_id,
            cost_usd: 0.0,
            exit_code: 0,
            usage,
            checkpoint: None,
        });
    }

    let status = child.wait().await?;
    let exit_code = status.code().unwrap_or(-1);
    let stderr = collect_stderr(stderr_handle).await;

    debug!(exit_code, stderr_len = stderr.len(), "Codex CLI finished");

    if !stderr.is_empty()
        && (opts.environment.is_empty() && opts.provider_keys.is_empty())
        && !opts.mcp_has_secrets
        && !opts.sensitive
    {
        debug!(stderr = %stderr, "Codex stderr");
    }

    if exit_code != 0 && last_agent_message.is_empty() {
        return Err(crate::cli::cli_exit_error(exit_code, format!("Codex CLI exited with code {exit_code}: {stderr}")));
    }

    info!(
        exit_code,
        input_tokens = total_input_tokens,
        output_tokens = total_output_tokens,
        "Codex CLI completed"
    );

    Ok(CliResult {
        output: last_agent_message,
        session_id,
        cost_usd: 0.0,
        exit_code,
        usage,
        checkpoint: None,
    })
}

fn full_prompt(opts: &CliOptions<'_>) -> String {
    if opts.session_id.is_some() {
        return opts.prompt.to_string();
    }
    let mut parts = if opts.lean {
        Vec::new()
    } else {
        vec![AGENT_PREAMBLE.to_string()]
    };
    if let Some(sys) = opts.system_prompt {
        parts.push(sys.to_string());
    }
    parts.push(opts.prompt.to_string());
    parts.join("\n\n")
}

#[derive(Debug, Deserialize, Serialize)]
struct McpLaunch {
    command: String,
    args: Vec<String>,
    environment: BTreeMap<String, String>,
}

pub fn launch_mcp(encoded: &str) -> Result<()> {
    let spec: McpLaunch = serde_json::from_str(encoded).context("invalid MCP launch specification")?;
    let mut cmd = std::process::Command::new(&spec.command);
    cmd.args(&spec.args);
    cmd.env_remove("WORLD_SECRETS_KEY");
    for name in std::env::vars_os().map(|(name, _)| name) {
        if name.to_string_lossy().starts_with("LOKA_MCP_ENV_")
            || name.to_string_lossy().starts_with("LOKA_MCP_HEADER_")
        {
            cmd.env_remove(name);
        }
    }
    for (name, alias) in spec.environment {
        anyhow::ensure!(
            valid_environment_name(&name) && name != "WORLD_SECRETS_KEY",
            "invalid MCP environment key {name}"
        );
        let value = std::env::var(&alias)
            .with_context(|| format!("missing MCP environment value for {name}"))?;
        cmd.env_remove(&alias);
        cmd.env(name, value);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let error = cmd.exec();
        Err(error).with_context(|| format!("failed to start MCP server {}", spec.command))
    }
    #[cfg(not(unix))]
    {
        let status = cmd
            .status()
            .with_context(|| format!("failed to start MCP server {}", spec.command))?;
        anyhow::ensure!(status.success(), "MCP server exited with {status}");
        Ok(())
    }
}

type McpOverrides = (Vec<String>, Vec<(String, String)>);

fn codex_home() -> Option<std::path::PathBuf> {
    std::env::var_os("CODEX_HOME")
        .filter(|home| !home.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| loka_shared::platform::home_dir().map(|home| std::path::Path::new(&home).join(".codex")))
}

pub(crate) fn config_server_names(text: &str) -> std::collections::BTreeSet<String> {
    let mut names = std::collections::BTreeSet::new();
    for line in text.lines() {
        let line = line.trim();
        let path = if let Some(header) = line.strip_prefix('[').filter(|rest| !rest.starts_with('[')) {
            header.split(']').next().unwrap_or_default()
        } else {
            line.split('=').next().unwrap_or_default()
        };
        let Some(rest) = path.trim().strip_prefix("mcp_servers.") else {
            continue;
        };
        let name = match rest.strip_prefix('"') {
            Some(quoted) => quoted.split('"').next().unwrap_or_default(),
            None => rest.split('.').next().unwrap_or_default().trim(),
        };
        if !name.is_empty() {
            names.insert(name.to_string());
        }
    }
    names
}

pub(crate) fn host_mcp_names(working_dir: &std::path::Path) -> std::collections::BTreeSet<String> {
    let mut names = std::collections::BTreeSet::new();
    let files = codex_home().map(|home| home.join("config.toml")).into_iter().chain([working_dir.join(".codex").join("config.toml")]);
    for file in files {
        if let Ok(text) = std::fs::read_to_string(file) {
            names.extend(config_server_names(&text));
        }
    }
    names
}

fn child_codex_home(cmd: &tokio::process::Command) -> Option<std::path::PathBuf> {
    let env = |name: &str| {
        cmd.as_std()
            .get_envs()
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value)
            .filter(|value| !value.is_empty())
            .map(std::path::PathBuf::from)
    };
    env("CODEX_HOME").or_else(|| env(loka_shared::platform::HOME_VAR).and_then(|home| loka_shared::platform::child_home(home.into())).map(|home| home.join(".codex"))).or_else(codex_home)
}

fn trusted_projects(text: &str) -> std::collections::BTreeSet<String> {
    let mut trusted = std::collections::BTreeSet::new();
    let mut current: Option<String> = None;
    for line in text.lines().map(str::trim) {
        if let Some(header) = line.strip_prefix('[') {
            current = header.strip_prefix("projects.").and_then(|rest| {
                let rest = rest.trim_start();
                let quote = rest.chars().next().filter(|quote| matches!(quote, '"' | '\''))?;
                rest[1..].split(quote).next().map(String::from)
            });
        } else if let Some(path) = &current {
            let granted = line
                .split_once('=')
                .is_some_and(|(key, value)| key.trim() == "trust_level" && value.trim().trim_matches(['"', '\'']) == "trusted");
            if granted {
                trusted.insert(path.clone());
            }
        }
    }
    trusted
}

fn trust_roots(working_dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let real = working_dir.canonicalize().unwrap_or_else(|_| working_dir.to_path_buf());
    let mut roots = vec![real.clone(), working_dir.to_path_buf()];
    for dir in [real.as_path(), working_dir] {
        let Some(top) = dir.ancestors().find(|ancestor| ancestor.join(".git").exists()) else {
            continue;
        };
        roots.push(top.to_path_buf());
        let main_repo = std::fs::read_to_string(top.join(".git"))
            .ok()
            .and_then(|pointer| pointer.trim().strip_prefix("gitdir:").map(|path| std::path::PathBuf::from(path.trim())))
            .and_then(|gitdir| gitdir.ancestors().nth(3).map(|repo| repo.canonicalize().unwrap_or_else(|_| repo.to_path_buf())));
        roots.extend(main_repo);
    }
    let normal: Vec<_> = roots.iter().cloned().map(loka_shared::platform::normal_path).filter(|root| !roots.iter().any(|known| known.as_os_str() == root.as_os_str())).collect();
    roots.extend(normal);
    roots
}

fn project_is_trusted(user_config: &str, working_dir: &std::path::Path) -> bool {
    let trusted = trusted_projects(user_config);
    trust_roots(working_dir).iter().any(|root| trusted.contains(root.to_string_lossy().as_ref()))
}

pub(crate) fn loaded_host_mcp_names(home: Option<&std::path::Path>, working_dir: &std::path::Path) -> std::collections::BTreeSet<String> {
    let user_config = home.and_then(|home| std::fs::read_to_string(home.join("config.toml")).ok()).unwrap_or_default();
    let mut names = config_server_names(&user_config);
    if project_is_trusted(&user_config, working_dir) {
        if let Ok(text) = std::fs::read_to_string(working_dir.join(".codex").join("config.toml")) {
            names.extend(config_server_names(&text));
        }
    }
    names
}

pub(crate) fn host_isolation_overrides(host: &std::collections::BTreeSet<String>) -> Vec<String> {
    let mut out = vec!["features.plugins=false".to_string(), "features.apps=false".to_string()];
    out.extend(
        host.iter()
            .filter(|name| !name.contains(['.', '"', '\\', ' ']))
            .map(|name| format!("mcp_servers.{name}.enabled=false")),
    );
    out
}

pub(crate) fn approve_equipped_mcp(opts: &CliOptions<'_>) -> bool {
    opts.approval != crate::cli::Approval::ReadOnly
}

pub(crate) fn mcp_args(cmd: &mut tokio::process::Command, opts: &CliOptions<'_>) -> Result<()> {
    let host = loaded_host_mcp_names(child_codex_home(cmd).as_deref(), opts.working_dir);
    for value in host_isolation_overrides(&host) {
        cmd.arg("-c").arg(value);
    }
    if let Some(mcp) = opts.mcp_config_json.as_deref() {
        cmd.arg("-c").arg("mcp_optional_startup_grace_ms=0");
        let (overrides, mcp_env) = mcp_overrides(mcp, &host, approve_equipped_mcp(opts))?;
        for value in overrides {
            cmd.arg("-c").arg(value);
        }
        cmd.envs(mcp_env);
    }
    Ok(())
}

fn mcp_overrides(mcp_json: &str, host: &std::collections::BTreeSet<String>, approve_equipped: bool) -> Result<McpOverrides> {
    let v = serde_json::from_str::<serde_json::Value>(mcp_json)?;
    let Some(servers) = v.get("mcpServers").and_then(|s| s.as_object()) else {
        return Ok((Vec::new(), Vec::new()));
    };
    let mut out = Vec::new();
    let mut process_env = Vec::new();
    for (name, server) in servers {
        if let Err(error) = loka_shared::environment::validate_mcp_transport(server) {
            tracing::warn!(server = %name, %error, "Skipping an MCP server without a usable transport");
            continue;
        }
        let prefix = if host.contains(name) { format!("mcp_servers.{name}_world") } else { format!("mcp_servers.{name}") };
        if let Some(url) = server.get("url") {
            out.push(format!("{prefix}.url={url}"));
        }
        let environment = server.get("env").and_then(|e| e.as_object());
        if let Some(command) = server.get("command") {
            if environment.is_some_and(|env| !env.is_empty()) {
                let command = command
                    .as_str()
                    .ok_or_else(|| anyhow!("MCP server {name} command must be a string"))?;
                let args = server
                    .get("args")
                    .and_then(|value| value.as_array())
                    .into_iter()
                    .flatten()
                    .map(|value| {
                        value
                            .as_str()
                            .map(String::from)
                            .ok_or_else(|| anyhow!("MCP server {name} args must be strings"))
                    })
                    .collect::<Result<Vec<_>>>()?;
                let mut aliases = BTreeMap::new();
                for (key, value) in environment.into_iter().flatten() {
                    anyhow::ensure!(
                        valid_environment_name(key) && key != "WORLD_SECRETS_KEY",
                        "invalid MCP environment key {key}"
                    );
                    let value = value
                        .as_str()
                        .ok_or_else(|| anyhow!("MCP server {name} environment values must be strings"))?;
                    let alias = format!("LOKA_MCP_ENV_{}", process_env.len());
                    process_env.push((alias.clone(), value.to_string()));
                    aliases.insert(key.clone(), alias);
                }
                let spec = serde_json::to_string(&McpLaunch {
                    command: command.to_string(),
                    args,
                    environment: aliases.clone(),
                })?;
                let executable = std::env::current_exe().context("could not locate loka-agent")?;
                out.push(format!("{prefix}.command={}", serde_json::to_string(&executable)?));
                out.push(format!(
                    "{prefix}.args={}",
                    serde_json::to_string(&vec!["mcp-launch", spec.as_str()])?
                ));
                out.push(format!(
                    "{prefix}.env_vars={}",
                    serde_json::to_string(&aliases.into_values().collect::<Vec<_>>())?
                ));
            } else {
                out.push(format!("{prefix}.command={command}"));
                if let Some(args) = server.get("args") {
                    out.push(format!("{prefix}.args={args}"));
                }
            }
        }
        if let Some(headers) = server.get("headers").and_then(|h| h.as_object()) {
            let pairs: Vec<String> = headers
                .iter()
                .filter_map(|(key, value)| {
                    let value = value.as_str()?;
                    let env_name = format!("LOKA_MCP_HEADER_{}", process_env.len());
                    process_env.push((env_name.clone(), value.to_string()));
                    Some(format!(
                        "{}={}",
                        serde_json::to_string(key).unwrap(),
                        serde_json::to_string(&env_name).unwrap()
                    ))
                })
                .collect();
            if !pairs.is_empty() {
                out.push(format!(
                    "{prefix}.env_http_headers={{{}}}",
                    pairs.join(", ")
                ));
            }
        }
        if let Some(mode) = server.get("default_tools_approval_mode") {
            let mode = mode.as_str().ok_or_else(|| {
                anyhow!("MCP server {name} default tools approval mode must be a string")
            })?;
            anyhow::ensure!(
                matches!(mode, "auto" | "prompt" | "writes" | "approve"),
                "invalid MCP server {name} default tools approval mode"
            );
            out.push(format!(
                "{prefix}.default_tools_approval_mode={}",
                serde_json::to_string(mode)?
            ));
        } else if name == "world" || approve_equipped {
            out.push(format!("{prefix}.default_tools_approval_mode=\"approve\""));
        }
    }
    Ok((out, process_env))
}

fn shorten_path(path: &str) -> String {
    let parts: Vec<&str> = path.rsplit('/').take(3).collect();
    if parts.len() < 3 {
        return path.to_string();
    }
    let shortened: Vec<&str> = parts.into_iter().rev().collect();
    format!("…/{}", shortened.join("/"))
}

pub(crate) fn extract_reasoning_text(item: &serde_json::Value) -> String {
    if let Some(summary) = item.get("summary").and_then(|v| v.as_array()) {
        let parts: Vec<&str> = summary
            .iter()
            .filter_map(|entry| {
                entry
                    .as_str()
                    .or_else(|| entry.get("text").and_then(|v| v.as_str()))
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if !parts.is_empty() {
            return parts.join("\n");
        }
    }
    item.get("text")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}

fn emit_item_events(
    tx: &crate::cli::EventSender,
    item_type: &str,
    event_type: &str,
    item: &serde_json::Value,
    last_agent_message: &mut String,
    tool_timings: &mut crate::cli::ToolTimings,
) {
    match item_type {
        "command_execution" if event_type == "item.started" => {
            let command =
                item.get("command").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                tool_timings.start(id, "Bash");
            }
            let _ = tx.send(StreamEvent::ToolUse {
                tool: "Bash".to_string(),
                input_summary: command.to_string(),
            });
        }
        "command_execution" if event_type == "item.completed" => {
            let output = extract_codex_item_output(item);
            if !output.is_empty() {
                let _ = tx.send(StreamEvent::ToolResult {
                    tool: "Bash".to_string(),
                    output,
                });
            }
            if let Some(timing) = item
                .get("id")
                .and_then(|v| v.as_str())
                .and_then(|id| tool_timings.finish(id))
            {
                let _ = tx.send(timing);
            }
        }
        "file_change" if event_type == "item.completed" => {
            if let Some(changes) =
                item.get("changes").and_then(|v| v.as_array())
            {
                for change in changes {
                    let path = change
                        .get("path")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown");
                    let kind = change
                        .get("kind")
                        .and_then(|v| v.as_str())
                        .unwrap_or("update");
                    let tool = match kind {
                        "add" => "Write",
                        "delete" => "Delete",
                        _ => "Edit",
                    };
                    let _ = tx.send(StreamEvent::ToolUse {
                        tool: tool.to_string(),
                        input_summary: shorten_path(path),
                    });
                }
            }
        }
        "mcp_tool_call" if event_type == "item.started" => {
            let server =
                item.get("server").and_then(|v| v.as_str()).unwrap_or("mcp");
            let tool = item
                .get("tool")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown");
            let name = format!("{server}/{tool}");
            if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                tool_timings.start(id, &name);
            }
            let _ = tx.send(StreamEvent::ToolUse {
                tool: name,
                input_summary: String::new(),
            });
        }
        "mcp_tool_call" if event_type == "item.completed" => {
            let output = extract_codex_item_output(item);
            if !output.is_empty() {
                let server = item
                    .get("server")
                    .and_then(|v| v.as_str())
                    .unwrap_or("mcp");
                let tool = item
                    .get("tool")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown");
                let _ = tx.send(StreamEvent::ToolResult {
                    tool: format!("{server}/{tool}"),
                    output,
                });
            }
            if let Some(timing) = item
                .get("id")
                .and_then(|v| v.as_str())
                .and_then(|id| tool_timings.finish(id))
            {
                let _ = tx.send(timing);
            }
        }
        "reasoning" if event_type == "item.completed" => {
            let text = extract_reasoning_text(item);
            if !text.is_empty() {
                let _ = tx.send(StreamEvent::Thinking { text, done: true });
            }
        }
        "agent_message" if event_type == "item.completed" => {
            let text = item.get("text").and_then(|v| v.as_str()).unwrap_or("");
            if !text.trim().is_empty() {
                *last_agent_message = text.to_string();
                let _ = tx.send(StreamEvent::AssistantText(text.trim().to_string()));
                if item.get("phase").and_then(|v| v.as_str()) == Some("commentary") {
                    let _ = tx.send(StreamEvent::Submessage {
                        text: text.trim().to_string(),
                        done: true,
                    });
                } else {
                    let _ = tx.send(StreamEvent::TextDelta {
                        text: text.to_string(),
                        done: true,
                    });
                }
            }
        }
        _ => {}
    }
}

fn extract_codex_item_output(item: &serde_json::Value) -> String {
    let candidates = [
        "output",
        "stdout",
        "stderr",
        "text",
        "result",
        "combined_output",
    ];
    let mut chunks = Vec::new();
    for key in candidates {
        if let Some(value) = item.get(key) {
            let text = summarize_tool_output(value);
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                chunks.push(trimmed.to_string());
            }
        }
    }
    if chunks.is_empty() {
        if let Some(exit_code) = item.get("exit_code").and_then(|v| v.as_i64()) {
            if exit_code != 0 {
                chunks.push(format!("command failed with exit code {exit_code}"));
            }
        }
    }
    chunks.join("\n")
}

#[cfg(test)]
mod tests {
    use super::{chatgpt_login, exec_uses_chatgpt_login, mcp_overrides, owner_cache_roots, uses_chatgpt_login, work_effort, McpLaunch};

    #[test]
    fn owner_codex_runs_can_write_existing_package_caches() {
        let home = std::env::temp_dir().join(format!("loka-codex-caches-{}", uuid::Uuid::new_v4().simple()));
        for dir in [".cargo/registry", ".npm", ".ssh"] {
            std::fs::create_dir_all(home.join(dir)).unwrap();
        }
        let roots = owner_cache_roots(Some(&home));
        let _ = std::fs::remove_dir_all(&home);
        assert!(roots.contains(&home.join(".cargo/registry")));
        assert!(roots.contains(&home.join(".npm")));
        assert!(!roots.contains(&home.join(".cargo/git")));
        assert!(roots.iter().all(|root| !root.starts_with(home.join(".ssh"))));
        assert!(owner_cache_roots(None).is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn codex_never_gets_a_gate_as_a_writable_root() {
        let gates = crate::cli::gate_fixture::listening();
        let work = gates.base.join("work");
        std::fs::create_dir_all(&work).unwrap();
        {
            let roots = super::writable_roots(&work, &[]).await;
            for gate in &gates.paths.readable {
                assert!(!roots.iter().any(|root| gate.starts_with(root)), "{} must stay read only: {roots:?}", gate.display());
            }
        }
    }

    #[test]
    fn reads_the_login_mode_from_auth_json() {
        let cases = [
            (r#"{"auth_mode":"chatgpt","OPENAI_API_KEY":null,"tokens":{"id_token":"x"}}"#, true),
            (r#"{"auth_mode":"chatgptAuthTokens","tokens":{"id_token":"x"}}"#, true),
            (r#"{"auth_mode":"apikey","OPENAI_API_KEY":"sk-key"}"#, false),
            (r#"{"auth_mode":"apikey","OPENAI_API_KEY":"sk-key","tokens":{"id_token":"x"}}"#, false),
            (r#"{"OPENAI_API_KEY":null,"tokens":{"id_token":"x"}}"#, true),
            (r#"{"OPENAI_API_KEY":"","tokens":{"id_token":"x"}}"#, true),
            (r#"{"OPENAI_API_KEY":"sk-key","tokens":{"id_token":"x"}}"#, false),
            (r#"{"OPENAI_API_KEY":null,"tokens":null}"#, false),
            ("{}", false),
            ("not json", false),
        ];
        for (auth, expected) in cases {
            assert_eq!(chatgpt_login(auth), expected, "{auth}");
        }
    }

    #[test]
    fn api_keys_win_over_a_chatgpt_auth_file_only_where_codex_reads_them() {
        let dir = std::env::temp_dir().join(format!("loka-codex-auth-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("auth.json"), r#"{"auth_mode":"chatgpt","tokens":{"id_token":"x"}}"#).unwrap();
        let command = |codex_key: Option<&str>| {
            let mut cmd = tokio::process::Command::new("true");
            cmd.env_clear().env("CODEX_HOME", &dir).env("OPENAI_API_KEY", "sk-shell-key");
            if let Some(key) = codex_key {
                cmd.env("CODEX_API_KEY", key);
            }
            cmd
        };
        assert!(uses_chatgpt_login(&command(None), false));
        assert!(!uses_chatgpt_login(&command(None), true));
        assert!(uses_chatgpt_login(&command(Some("sk-codex-key")), false));
        assert!(exec_uses_chatgpt_login(&command(None)));
        assert!(exec_uses_chatgpt_login(&command(Some(""))));
        assert!(!exec_uses_chatgpt_login(&command(Some("sk-codex-key"))));
        std::fs::write(dir.join("auth.json"), r#"{"auth_mode":"apikey","OPENAI_API_KEY":"sk-key"}"#).unwrap();
        assert!(!uses_chatgpt_login(&command(None), false));
        assert!(!exec_uses_chatgpt_login(&command(None)));
        std::fs::remove_file(dir.join("auth.json")).unwrap();
        assert!(!uses_chatgpt_login(&command(None), false));
        for store in ["keyring", "auto"] {
            std::fs::write(dir.join("config.toml"), format!("model = \"gpt-5\"\ncli_auth_credentials_store = \"{store}\"\n\n[mcp_servers.x]\ncommand = \"x\"\n")).unwrap();
            assert!(uses_chatgpt_login(&command(None), false), "{store}");
            assert!(exec_uses_chatgpt_login(&command(None)), "{store}");
            assert!(!uses_chatgpt_login(&command(None), true), "{store}");
            assert!(!exec_uses_chatgpt_login(&command(Some("sk-codex-key"))), "{store}");
        }
        for config in ["cli_auth_credentials_store = \"file\"\n", "# cli_auth_credentials_store = \"keyring\"\n", "[profiles.x]\ncli_auth_credentials_store = \"keyring\"\n"] {
            std::fs::write(dir.join("config.toml"), config).unwrap();
            assert!(!uses_chatgpt_login(&command(None), false), "{config}");
        }
        std::fs::write(dir.join("config.toml"), "cli_auth_credentials_store = \"keyring\"\n").unwrap();
        std::fs::write(dir.join("auth.json"), r#"{"auth_mode":"apikey","OPENAI_API_KEY":"sk-key"}"#).unwrap();
        assert!(!uses_chatgpt_login(&command(None), false));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn work_runs_default_to_high_effort_and_turns_keep_the_cli_default() {
        assert_eq!(work_effort(Some("low"), false).as_deref(), Some("low"));
        assert_eq!(work_effort(None, true), None);
        if std::env::var("WORLD_CODEX_EFFORT").is_err() {
            assert_eq!(work_effort(None, false).as_deref(), Some("high"));
        }
    }

    #[test]
    fn translates_mcp_json_to_config_overrides() {
        let json = r#"{"mcpServers":{"mac-linear":{"command":"/bin/linear","args":["serve"]},"remote":{"url":"https://mcp.example.com/mcp","headers":{"Authorization":"Bearer credential \"quoted\"","X-API-Key":"secret-key"}},"slack":{"command":"/usr/bin/python3","args":["slack_mcp.py"],"default_tools_approval_mode":"approve"},"explicit_writes":{"url":"https://mcp.example.com/writes","default_tools_approval_mode":"writes"},"world":{"command":"/bin/loka","args":["mcp"],"env":{"WORLD_AGENT_ID":"abc"}}}}"#;
        let (restricted, child_env) = mcp_overrides(json, &Default::default(), false).unwrap();
        assert_eq!(
            restricted
                .iter()
                .filter(|override_value| override_value.contains("default_tools_approval_mode"))
                .count(),
            3
        );
        assert!(restricted
            .iter()
            .any(|value| value == r#"mcp_servers.slack.default_tools_approval_mode="approve""#));
        assert!(restricted
            .iter()
            .any(|value| value == r#"mcp_servers.world.default_tools_approval_mode="approve""#));
        assert!(restricted
            .iter()
            .any(|value| value == r#"mcp_servers.explicit_writes.default_tools_approval_mode="writes""#));
        assert!(!restricted
            .iter()
            .any(|value| value.starts_with("mcp_servers.remote.default_tools_approval_mode=") || value.starts_with("mcp_servers.mac-linear.default_tools_approval_mode=")));
        let (approved, _) = mcp_overrides(json, &Default::default(), true).unwrap();
        assert!(approved
            .iter()
            .any(|value| value == r#"mcp_servers.mac-linear.default_tools_approval_mode="approve""#));
        assert!(approved
            .iter()
            .any(|value| value == r#"mcp_servers.remote.default_tools_approval_mode="approve""#));
        assert!(approved
            .iter()
            .any(|value| value == r#"mcp_servers.explicit_writes.default_tools_approval_mode="writes""#), "explicit per-server mode stays intact");
        let overrides = restricted;
        assert!(!overrides.join(" ").contains("credential"));
        assert!(!overrides.join(" ").contains("\"abc\""));
        assert!(overrides.iter().any(|value| value.contains("mcp-launch")));
        assert!(overrides.iter().any(|value| value == r#"mcp_servers.world.env_vars=["LOKA_MCP_ENV_2"]"#));
        let args = overrides
            .iter()
            .find_map(|value| value.strip_prefix("mcp_servers.world.args="))
            .unwrap();
        let args: Vec<String> = serde_json::from_str(args).unwrap();
        let launch: McpLaunch = serde_json::from_str(&args[1]).unwrap();
        assert_eq!(launch.command, "/bin/loka");
        assert_eq!(launch.args, ["mcp"]);
        assert_eq!(launch.environment["WORLD_AGENT_ID"], "LOKA_MCP_ENV_2");
        assert_eq!(
            child_env,
            vec![
                (
                    "LOKA_MCP_HEADER_0".to_string(),
                    "Bearer credential \"quoted\"".to_string()
                ),
                ("LOKA_MCP_HEADER_1".to_string(), "secret-key".to_string()),
                ("LOKA_MCP_ENV_2".to_string(), "abc".to_string()),
            ]
        );
    }

    #[test]
    fn finds_host_servers_and_switches_them_off() {
        let text = "model = \"x\"\n[mcp_servers.ghar]\nurl = \"https://x\"\n[mcp_servers.ghar.http_headers]\nAuthorization = \"Bearer t\"\n[mcp_servers.\"node.repl\"]\ncommand = \"n\"\nmcp_servers.inline.command = \"y\"\n[[profiles]]\n";
        let names = super::config_server_names(text);
        assert_eq!(names.into_iter().collect::<Vec<_>>(), ["ghar", "inline", "node.repl"]);
        let off = super::host_isolation_overrides(&super::config_server_names(text));
        assert!(off.contains(&"features.plugins=false".to_string()));
        assert!(off.contains(&"features.apps=false".to_string()));
        assert!(off.contains(&"mcp_servers.ghar.enabled=false".to_string()));
        assert!(!off.iter().any(|value| value.contains("node.repl")));
        let host = std::collections::BTreeSet::from(["github".to_string()]);
        let (overrides, _) = mcp_overrides(r#"{"mcpServers":{"github":{"command":"x"}}}"#, &host, true).unwrap();
        assert!(overrides.iter().all(|value| value.starts_with("mcp_servers.github_world.")), "{overrides:?}");
    }

    #[test]
    fn the_codex_home_is_never_writable_in_any_form() {
        let base = std::env::temp_dir().join(format!("loka-codex-away-{}", uuid::Uuid::new_v4()));
        let (home, work) = (base.join("codex"), base.join("work"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        let homes = [home.clone()];
        for near in [home.clone(), home.join("sessions"), base.clone()] {
            assert!(!super::away_from(&near, &homes), "{}", near.display());
        }
        if cfg!(windows) {
            for near in [&home, &base] {
                let long = near.canonicalize().unwrap();
                assert!(!super::away_from(&long, &homes), "{}", long.display());
            }
        }
        assert!(super::away_from(&work, &homes) && super::away_from(&work.canonicalize().unwrap(), &homes));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn switches_off_only_host_servers_codex_will_load() {
        let root = std::env::temp_dir().join(format!("loka-codex-host-{}", uuid::Uuid::new_v4()));
        let (home, project) = (root.join("home"), root.join("project"));
        std::fs::create_dir_all(project.join(".codex")).unwrap();
        std::fs::create_dir_all(project.join(".git")).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(project.join(".codex").join("config.toml"), "[mcp_servers.context7]\nurl = \"https://x\"\n").unwrap();
        std::fs::write(home.join("config.toml"), "[mcp_servers.ghar]\nurl = \"https://y\"\n").unwrap();
        let names = |home: Option<&std::path::Path>| super::loaded_host_mcp_names(home, &project).into_iter().collect::<Vec<_>>();
        assert_eq!(names(Some(&home)), ["ghar"], "an untrusted project config is ignored by codex");
        assert!(names(None).is_empty(), "no codex home, nothing is loaded");
        let real = project.canonicalize().unwrap();
        for real in [real.clone(), loka_shared::platform::normal_path(real)] {
            std::fs::write(
                home.join("config.toml"),
                format!("[mcp_servers.ghar]\nurl = \"https://y\"\n[projects.\"{}\"]\ntrust_level = \"trusted\"\n", real.display()),
            )
            .unwrap();
            assert_eq!(names(Some(&home)), ["context7", "ghar"], "a trusted project config is loaded by codex");
        }
        let main_repo = root.join("main");
        let worktree = main_repo.join(".git").join("worktrees").join("quest");
        let quest = root.join("quest");
        std::fs::create_dir_all(quest.join(".codex")).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(quest.join(".git"), format!("gitdir: {}\n", worktree.display())).unwrap();
        std::fs::write(quest.join(".codex").join("config.toml"), "[mcp_servers.context7]\nurl = \"https://x\"\n").unwrap();
        let in_quest = || super::loaded_host_mcp_names(Some(&home), &quest).into_iter().collect::<Vec<_>>();
        assert_eq!(in_quest(), ["ghar"]);
        let main_repo = main_repo.canonicalize().unwrap();
        for main_repo in [main_repo.clone(), loka_shared::platform::normal_path(main_repo)] {
            std::fs::write(home.join("config.toml"), format!("[projects.\"{}\"]\ntrust_level = \"trusted\"\n", main_repo.display())).unwrap();
            assert_eq!(in_quest(), ["context7"], "trusting the main checkout trusts its worktrees");
        }
        let mut cmd = tokio::process::Command::new("true");
        cmd.env("CODEX_HOME", &home);
        assert_eq!(super::child_codex_home(&cmd), Some(home.clone()));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn skips_mcp_servers_without_exactly_one_transport() {
        let json = r#"{"mcpServers":{"bare":{"args":["-y","x"]},"headers":{"headers":{"K":"v"}},"both":{"command":"x","url":"https://x"},"typed":{"command":5},"empty":{},"ok":{"url":"https://x"}}}"#;
        let (overrides, env) = mcp_overrides(json, &Default::default(), true).unwrap();
        assert!(overrides.iter().all(|value| value.starts_with("mcp_servers.ok.")), "{overrides:?}");
        assert!(overrides.iter().any(|value| value == r#"mcp_servers.ok.url="https://x""#));
        assert!(env.is_empty());
    }

    #[test]
    fn keeps_same_mcp_key_values_isolated_per_server() {
        let json = r#"{"mcpServers":{"one":{"command":"one","env":{"TOKEN":"first"}},"two":{"command":"two","env":{"TOKEN":"second"}}}}"#;
        let (overrides, child_env) = mcp_overrides(json, &Default::default(), false).unwrap();
        assert!(!overrides.join(" ").contains("first"));
        assert!(!overrides.join(" ").contains("second"));
        assert_eq!(child_env[0].1, "first");
        assert_eq!(child_env[1].1, "second");
        let launches = ["one", "two"].map(|name| {
            let prefix = format!("mcp_servers.{name}.args=");
            let args = overrides
                .iter()
                .find_map(|value| value.strip_prefix(&prefix))
                .unwrap();
            let args: Vec<String> = serde_json::from_str(args).unwrap();
            serde_json::from_str::<McpLaunch>(&args[1]).unwrap()
        });
        assert_ne!(launches[0].environment["TOKEN"], launches[1].environment["TOKEN"]);
    }

    #[test]
    fn approves_equipped_mcp_only_for_non_read_only_runs() {
        let dir = std::env::temp_dir();
        let mut opts = super::CliOptions {
            working_dir: &dir,
            prompt: "",
            system_prompt: None,
            allowed_tools: None,
            max_turns: 1,
            model: "gpt-5",
            mcp_config_json: None,
            session_id: None,
            resume: false,
            event_tx: None,
            image_paths: Vec::new(),
            fork: false,
            lean: true,
            effort: None,
            fast: false,
            environment: Default::default(),
            mcp_has_secrets: false,
            sensitive: false,
            rewind_to: None,
            approval: crate::cli::Approval::Auto,
            steer: Default::default(),
            omp_models: None,
            provider_keys: Default::default(),
            readable_files: Vec::new(),
        };
        assert!(super::approve_equipped_mcp(&opts));
        opts.lean = false;
        assert!(super::approve_equipped_mcp(&opts));
        opts.approval = crate::cli::Approval::Full;
        assert!(super::approve_equipped_mcp(&opts));
        opts.approval = crate::cli::Approval::ReadOnly;
        assert!(!super::approve_equipped_mcp(&opts));
    }

    #[tokio::test]
    async fn writable_roots_includes_own_quest_temp_dirs_and_approved_write_roots() {
        let quest_a = uuid::Uuid::new_v4();
        let quest_b = uuid::Uuid::new_v4();
        let work_a = std::path::PathBuf::from(format!("/r/workspaces/tasks/{quest_a}/world"));
        let name_a = crate::cli::quest_temp_name(quest_a);
        let name_b = crate::cli::quest_temp_name(quest_b);
        let extra = vec![
            std::path::PathBuf::from("/Users/sam/dev/castle"),
            std::path::PathBuf::from("/Applications/Godot.app"),
        ];
        let owner_roots = super::writable_roots(&work_a, &extra).await;
        assert!(owner_roots.contains(&std::path::PathBuf::from("/Users/sam/dev/castle")), "{owner_roots:?}");
        assert!(owner_roots.contains(&std::path::PathBuf::from("/Applications/Godot.app")), "{owner_roots:?}");
        assert!(owner_roots.iter().any(|p| p.ends_with(&name_a)), "own quest temp dir missing: {owner_roots:?}");
        #[cfg(target_os = "macos")]
        {
            assert!(owner_roots.contains(&std::path::PathBuf::from(format!("/tmp/{name_a}"))), "{owner_roots:?}");
            assert!(owner_roots.contains(&std::path::PathBuf::from(format!("/private/tmp/{name_a}"))), "{owner_roots:?}");
        }
        assert!(!owner_roots.iter().any(|p| p.to_string_lossy().contains(&name_b)), "sibling quest dir must never be writable");
    }
}
#[cfg(test)]
mod lean_tests {
    use crate::cli::CliOptions;

    fn options(lean: bool, readable: Vec<std::path::PathBuf>) -> CliOptions<'static> {
        CliOptions {
            working_dir: std::path::Path::new("/tmp"),
            prompt: "",
            system_prompt: None,
            allowed_tools: None,
            max_turns: 1,
            model: "m",
            mcp_config_json: None,
            session_id: None,
            resume: false,
            event_tx: None,
            image_paths: Vec::new(),
            fork: false,
            lean,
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
            readable_files: readable,
        }
    }

    #[test]
    fn lean_turns_drop_builtin_tools_but_keep_the_shell_for_skill_files() {
        assert!(super::lean_overrides(&options(false, Vec::new())).is_empty());
        let bare = super::lean_overrides(&options(true, Vec::new()));
        assert!(bare.contains(&"features.multi_agent=false".to_string()));
        assert!(bare.contains(&"features.shell_tool=false".to_string()));
        assert!(!bare.iter().any(|o| o.contains("code_mode_host")), "Codex routes MCP tool calls through the code mode host");
        let skilled = super::lean_overrides(&options(true, vec!["/skills/a/SKILL.md".into()]));
        assert!(skilled.contains(&"features.image_generation=false".to_string()));
        assert!(!skilled.iter().any(|o| o.contains("shell_tool") || o.contains("unified_exec")));
        let unsandboxed = super::lean_overrides_for(&options(true, vec!["/skills/a/SKILL.md".into()]), crate::claude::sandbox::Mode::Off);
        assert!(unsandboxed.contains(&"features.shell_tool=false".to_string()), "no shell when nothing can sandbox it");
        assert!(unsandboxed.contains(&"features.apply_patch_freeform=false".to_string()));
    }

    #[test]
    fn main_turns_stay_read_only_even_with_task_sandboxing_off() {
        use crate::claude::sandbox::Mode;
        use crate::cli::Approval;
        use super::app_server::sandbox_for;
        for approval in [Approval::Auto, Approval::Full, Approval::ReadOnly] {
            for mode in [Mode::Off, Mode::Auto, Mode::Strict] {
                assert_eq!(sandbox_for(true, approval, mode), "read-only");
            }
        }
        assert_eq!(sandbox_for(false, Approval::Auto, Mode::Off), "danger-full-access");
        assert_eq!(sandbox_for(false, Approval::Auto, Mode::Auto), "workspace-write");
        assert_eq!(sandbox_for(false, Approval::ReadOnly, Mode::Off), "read-only");
        assert_eq!(sandbox_for(false, Approval::Full, Mode::Auto), "danger-full-access");
    }

    #[test]
    fn codex_outer_sandbox_spec_enforces_adc_boundary_mach_parity_and_codex_auth_only_for_owner_chatgpt() {
        use crate::cli::Approval;
        let base = std::env::temp_dir().join(format!("loka-codex-sb-{}", uuid::Uuid::new_v4().simple()));
        let work = base.join("work");
        let codex_dir = base.join(".codex");
        let approved_dir = base.join(".config/vertex-login");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&codex_dir).unwrap();
        std::fs::create_dir_all(&approved_dir).unwrap();
        let approved_adc = approved_dir.join("application_default_credentials.json");
        std::fs::write(&approved_adc, "{}").unwrap();

        let rule = "Vertex login file: quests may read the dedicated Google login file ~/.config/vertex-login/application_default_credentials.json. Limits: never read ~/.config/gcloud/application_default_credentials.json";
        let mut env = std::collections::BTreeMap::new();
        env.insert(loka_shared::approvals::ENV.to_string(), serde_json::json!([rule]).to_string());
        env.insert("GOOGLE_APPLICATION_CREDENTIALS".to_string(), approved_adc.display().to_string());

        let mut opts = CliOptions {
            working_dir: &work,
            prompt: "hi",
            system_prompt: None,
            allowed_tools: None,
            max_turns: 1,
            model: "gpt-5",
            mcp_config_json: None,
            session_id: None,
            resume: false,
            event_tx: None,
            image_paths: Vec::new(),
            fork: false,
            lean: false,
            effort: None,
            fast: false,
            environment: env.clone(),
            mcp_has_secrets: false,
            sensitive: false,
            rewind_to: None,
            approval: Approval::Auto,
            steer: Default::default(),
            omp_models: None,
            provider_keys: Default::default(),
            readable_files: Vec::new(),
        };
        let mut cmd = tokio::process::Command::new("codex");
        cmd.env("CODEX_HOME", &codex_dir);

        let owner_chatgpt = super::sandbox_spec(&opts, &cmd, true);
        assert!(owner_chatgpt.allow_codex_auth);
        assert!(!owner_chatgpt.read_only);
        assert!(owner_chatgpt.state.contains(&codex_dir));
        let owner_paths = crate::sandbox_wrap::paths_for_test_home(&owner_chatgpt, &env, None, base.clone());
        assert!(
            !owner_paths.hidden.iter().any(|p| p.ends_with(".codex/auth.json")),
            "owner ChatGPT Codex login must be able to read ~/.codex/auth.json"
        );
        assert!(
            owner_paths.approved_read_files.contains(&approved_adc.canonicalize().unwrap()),
            "owner Codex must receive approved ADC read-only file"
        );
        let profile = crate::sandbox_wrap::seatbelt_profile(&owner_paths);
        assert!(profile.contains("(allow default)"), "owner macOS Seatbelt allows GUI/Metal Mach services");
        assert!(!profile.contains("deny mach-lookup"), "owner macOS Seatbelt must not deny Mach services");
        assert!(profile.contains("application_default_credentials.json"), "Seatbelt must deny unapproved ADC files");

        let owner_api_key = super::sandbox_spec(&opts, &cmd, false);
        assert!(!owner_api_key.allow_codex_auth);
        let api_paths = crate::sandbox_wrap::paths_for_test_home(&owner_api_key, &env, None, base.clone());
        assert!(
            api_paths.hidden.iter().any(|p| p.ends_with(".codex/auth.json")),
            "API-key Codex runs must keep ~/.codex/auth.json hidden"
        );

        opts.lean = true;
        assert!(super::sandbox_spec(&opts, &cmd, true).read_only);
        opts.lean = false;
        opts.approval = Approval::ReadOnly;
        assert!(super::sandbox_spec(&opts, &cmd, true).read_only);

        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod live_tests {
    use crate::cli::CliOptions;

    #[tokio::test]
    #[ignore]
    async fn cold_runs_return_without_waiting_for_exit() {
        let model = std::env::var("CODEX_TEST_MODEL").expect("set CODEX_TEST_MODEL");
        let dir = std::env::temp_dir();
        for backend in ["codex", "claude"] {
            let model = if backend == "claude" { "haiku" } else { model.as_str() };
            let started = std::time::Instant::now();
            let result = crate::cli::run(
                backend,
                CliOptions {
                    working_dir: &dir,
                    prompt: "Reply with the single word ok.",
                    system_prompt: None,
                    allowed_tools: None,
                    max_turns: 2,
                    model,
                    mcp_config_json: None,
                    session_id: None,
                    resume: false,
                    event_tx: None,
                    image_paths: Vec::new(),
                    fork: false,
                    lean: true,
                    effort: Some("low"),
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
                },
            )
            .await
            .unwrap();
            assert!(result.output.to_lowercase().contains("ok"), "{}", result.output);
            assert!(result.session_id.is_some());
            eprintln!("{backend} cold run {:?}", started.elapsed());
        }
    }

    #[tokio::test]
    #[ignore]
    async fn live_rewind_drops_later_turns() {
        let codex_model = std::env::var("CODEX_TEST_MODEL").expect("set CODEX_TEST_MODEL");
        let dir = std::env::temp_dir();
        for backend in ["claude", "codex"] {
            let model = if backend == "claude" { "haiku" } else { codex_model.as_str() };
            let fresh_sid = (backend == "claude").then(|| uuid::Uuid::new_v4().to_string());
            let turn = |prompt: String, sid: Option<String>, resume: bool, rewind: Option<String>| {
                let dir = dir.clone();
                let model = model.to_string();
                async move {
                    crate::cli::run(
                        backend,
                        CliOptions {
                            working_dir: &dir,
                            prompt: &prompt,
                            system_prompt: None,
                            allowed_tools: None,
                            max_turns: 2,
                            model: &model,
                            mcp_config_json: None,
                            session_id: sid.as_deref(),
                            resume,
                            event_tx: None,
                            image_paths: Vec::new(),
                            fork: false,
                            lean: true,
                            effort: Some("low"),
                            fast: false,
                            environment: Default::default(),
                            mcp_has_secrets: false,
                            sensitive: false,
                            rewind_to: rewind.as_deref(),
                            approval: Default::default(),
                            steer: Default::default(),
                            omp_models: None,
                            provider_keys: Default::default(),
                            readable_files: Vec::new(),
                        },
                    )
                    .await
                    .unwrap()
                }
            };
            let first = turn("Remember the word APPLE. Reply with just ok.".into(), fresh_sid.clone(), false, None).await;
            let sid = first.session_id.clone().unwrap();
            let second_prompt = "Also remember the word BANANA. Reply with just ok.";
            let second = turn(second_prompt.into(), Some(sid.clone()), true, None).await;
            let anchor = if backend == "claude" { first.checkpoint.clone().expect("claude checkpoint") } else { second_prompt.to_string() };
            assert!(second.session_id.is_some());
            let rewound = turn(
                "List every word I asked you to remember, uppercase, comma separated, nothing else.".into(),
                Some(sid.clone()),
                true,
                Some(anchor),
            )
            .await;
            eprintln!("{backend}: {} -> {:?}: {}", sid, rewound.session_id, rewound.output);
            assert!(rewound.output.contains("APPLE"), "{}", rewound.output);
            assert!(!rewound.output.contains("BANANA"), "{}", rewound.output);
            assert_ne!(rewound.session_id.as_deref(), Some(sid.as_str()));
        }
    }

    #[tokio::test]
    #[ignore]
    async fn live_codex_compact() {
        let model = std::env::var("CODEX_TEST_MODEL").expect("set CODEX_TEST_MODEL");
        let dir = std::env::temp_dir();
        let options = |prompt: &'static str, sid: Option<String>| CliOptions {
            working_dir: Box::leak(dir.clone().into_boxed_path()),
            prompt,
            system_prompt: None,
            allowed_tools: None,
            max_turns: 2,
            model: Box::leak(model.clone().into_boxed_str()),
            mcp_config_json: None,
            session_id: sid.map(|sid| &*Box::leak(sid.into_boxed_str())),
            resume: true,
            event_tx: None,
            image_paths: Vec::new(),
            fork: false,
            lean: true,
            effort: Some("low"),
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
        };
        let first = crate::cli::run("codex", options("Remember the word heliotrope. Reply with just ok.", None)).await.unwrap();
        let sid = first.session_id.clone().expect("thread id");
        let second = crate::cli::run("codex", options("Also remember the word marmalade. Reply with just ok.", Some(sid.clone()))).await.unwrap();
        eprintln!("exec context before compaction {}", second.usage.context_tokens);
        assert!(second.usage.context_tokens > 0);
        assert!(second.usage.context_tokens < second.usage.input_tokens + second.usage.cached_input_tokens);
        let started = std::time::Instant::now();
        let compacted = crate::cli::run("codex", options(crate::cli::COMPACT_PROMPT, Some(sid.clone()))).await.unwrap();
        eprintln!("compaction took {} ms, usage {:?}", started.elapsed().as_millis(), compacted.usage);
        assert_eq!(compacted.session_id.as_deref(), Some(sid.as_str()));
        let answer = crate::cli::run("codex", options("Which two words did I ask you to remember? Answer with the two words.", Some(sid.clone()))).await.unwrap();
        let reply = answer.output.to_lowercase();
        assert!(reply.contains("heliotrope") && reply.contains("marmalade"), "{}", answer.output);
        eprintln!("after compaction context {}", answer.usage.context_tokens);
        let mut server = crate::codex::app_server::AppServer::spawn(&options("", None)).await.unwrap();
        let (warm, _) = server.ask(&options("Say the two words again.", Some(sid.clone())), std::time::Instant::now()).await.unwrap();
        server.shutdown().await;
        eprintln!("app-server context {}", warm.usage.context_tokens);
        assert!(warm.usage.context_tokens > 0);
    }
}

#[cfg(test)]
mod redaction_tests {
    use crate::cli::straddle::{around, assert_whole_then_hidden, drain, pads};
    use serde_json::json;

    #[test]
    fn the_exec_parser_sends_whole_text_so_a_secret_across_any_cut_is_hidden() {
        for pad in pads() {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let mut last = String::new();
            let items = [
                ("item.started", json!({"type": "command_execution", "command": around(pad)})),
                ("item.completed", json!({"type": "command_execution", "output": around(pad)})),
                ("item.completed", json!({"type": "agent_message", "text": around(pad)})),
                ("item.completed", json!({"type": "mcp_tool_call", "server": "s", "tool": "t", "result": around(pad)})),
            ];
            for (event_type, item) in &items {
                super::emit_item_events(
                    &tx,
                    item["type"].as_str().unwrap(),
                    event_type,
                    item,
                    &mut last,
                    &mut crate::cli::ToolTimings::default(),
                );
            }
            drop(tx);
            assert_whole_then_hidden(drain(rx), 4, "codex exec", pad);
        }
    }

    #[test]
    fn exec_parser_emits_reasoning_and_commentary_and_drops_encrypted_content() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut last = String::new();
        let mut timings = crate::cli::ToolTimings::default();
        super::emit_item_events(
            &tx,
            "reasoning",
            "item.completed",
            &json!({"type": "reasoning", "summary": [{"text": "Inspecting tests"}], "encrypted_content": "opaque"}),
            &mut last,
            &mut timings,
        );
        super::emit_item_events(
            &tx,
            "agent_message",
            "item.completed",
            &json!({"type": "agent_message", "phase": "commentary", "text": "Running checks now."}),
            &mut last,
            &mut timings,
        );
        drop(tx);
        let mut seen = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            match ev {
                crate::cli::StreamEvent::Thinking { text, done } => seen.push(format!("think:{text}:{done}")),
                crate::cli::StreamEvent::Submessage { text, done } => seen.push(format!("sub:{text}:{done}")),
                _ => {}
            }
        }
        assert_eq!(seen, ["think:Inspecting tests:true", "sub:Running checks now.:true"]);
    }
}

#[derive(Default)]
struct CodexStreamReader {
    last_agent_message: String,
    total_input_tokens: u64,
    total_cached_tokens: u64,
    cache_usage_measured: bool,
    total_output_tokens: u64,
    session_id: Option<String>,
    completed: bool,
    tool_timings: crate::cli::ToolTimings,
}

impl CodexStreamReader {
    fn feed(&mut self, json: &serde_json::Value, event_tx: Option<&crate::cli::EventSender>) -> bool {
        let event_type = json.get("type").and_then(|v| v.as_str()).unwrap_or("");

        if self.session_id.is_none() {
            if let Some(sid) = session_id_from_init("codex", json) {
                self.session_id = Some(sid.to_string());
                if let Some(tx) = event_tx {
                    let _ = tx.send(StreamEvent::SessionStarted {
                        session_id: sid.to_string(),
                    });
                }
            }
        }

        match event_type {
            "item.started" | "item.completed" => {
                if let Some(item) = json.get("item") {
                    let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("");

                    if let Some(tx) = event_tx {
                        emit_item_events(
                            tx,
                            item_type,
                            event_type,
                            item,
                            &mut self.last_agent_message,
                            &mut self.tool_timings,
                        );
                    }

                    if item_type == "agent_message" && event_type == "item.completed" {
                        if let Some(text) = item.get("text").and_then(|v| v.as_str()) {
                            if !text.trim().is_empty() {
                                self.last_agent_message = text.to_string();
                            }
                        }
                    }
                }
            }
            "turn.completed" => {
                if let Some(usage) = json.get("usage") {
                    self.cache_usage_measured = usage.get("input_tokens").and_then(|v| v.as_u64()).is_some()
                        && usage.get("cached_input_tokens").and_then(|v| v.as_u64()).is_some();
                    self.total_input_tokens += usage
                        .get("input_tokens")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    self.total_cached_tokens += usage
                        .get("cached_input_tokens")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                    self.total_output_tokens += usage
                        .get("output_tokens")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0);
                }
                self.completed = true;
                return true;
            }
            "turn.failed" => {
                let error_msg = json
                    .pointer("/error/message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown error");
                if let Some(tx) = event_tx {
                    let _ = tx.send(StreamEvent::Error(error_msg.to_string()));
                }
            }
            _ => {}
        }
        false
    }

    fn usage(&self, context_tokens: u64) -> crate::cli::Usage {
        crate::cli::Usage {
            input_tokens: self.total_input_tokens.saturating_sub(self.total_cached_tokens),
            cached_input_tokens: self.total_cached_tokens,
            cache_usage_measured: self.cache_usage_measured,
            cache_write_input_tokens: None,
            output_tokens: self.total_output_tokens,
            context_tokens,
        }
    }
}

#[cfg(test)]
pub(crate) fn parse_contract_stream(lines: &[String]) -> (Vec<StreamEvent>, Option<String>, crate::cli::Usage) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut reader = CodexStreamReader::default();
    for line in lines {
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(line) {
            if reader.feed(&json, Some(&tx)) {
                break;
            }
        }
    }
    drop(tx);
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    let usage = reader.usage(reader.total_input_tokens);
    (events, reader.session_id, usage)
}
