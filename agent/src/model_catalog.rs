use std::collections::{BTreeMap, HashSet};
use std::process::Stdio;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use loka_shared::effort::{Effort, EffortCatalog};
use loka_shared::platform::{npm_script_in, program_in};
use serde_json::{json, Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tracing::{debug, info, warn};

const REFRESH_EVERY: Duration = Duration::from_secs(30 * 60);
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Debug, Clone, PartialEq)]
pub struct ModelOption {
    pub id: String,
    pub label: String,
    pub efforts: Option<Vec<Effort>>,
    pub aliases: Vec<String>,
}

impl ModelOption {
    pub fn named(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self { id: id.into(), label: label.into(), efforts: None, aliases: Vec::new() }
    }
}

static CACHE: LazyLock<Mutex<Map<String, Value>>> = LazyLock::new(|| Mutex::new(Map::new()));
static EFFORTS: LazyLock<Mutex<EffortCatalog>> = LazyLock::new(|| Mutex::new(EffortCatalog::default()));

pub fn snapshot() -> Value {
    Value::Object(CACHE.lock().unwrap().clone())
}

pub fn efforts_snapshot() -> Value {
    EFFORTS.lock().unwrap().to_value()
}

fn record_efforts(catalog: &mut EffortCatalog, backend: &str, models: &[ModelOption]) {
    catalog.clear_cli(backend);
    for model in models {
        if let Some(levels) = &model.efforts {
            catalog.insert(backend, &model.id, levels);
            for alias in &model.aliases {
                catalog.insert_missing(backend, alias, levels);
            }
        }
    }
}

pub fn spawn_refresh() {
    tokio::spawn(async {
        loop {
            refresh().await;
            tokio::time::sleep(REFRESH_EVERY).await;
        }
    });
}

async fn refresh() {
    let mut found = Map::new();
    let mut found_efforts: Vec<(&'static str, Vec<ModelOption>)> = Vec::new();
    let mut candidates: Vec<&'static str> = crate::cli::registry()
        .all()
        .iter()
        .filter(|adapter| adapter.is_available_on_runner())
        .map(|adapter| adapter.name())
        .collect();
    if command_exists("grok") {
        candidates.push("grok");
    }
    let active: HashSet<&'static str> = candidates.iter().copied().collect();
    for backend in candidates {
        match tokio::time::timeout(DISCOVERY_TIMEOUT, discover(backend)).await {
            Ok(Ok(models)) if !models.is_empty() => {
                found.insert(
                    backend.to_string(),
                    Value::Array(models.iter().map(|m| json!([m.id, m.label])).collect()),
                );
                found_efforts.push((backend, models));
            }
            Ok(Ok(_)) => debug!(backend, "CLI reported no models"),
            Ok(Err(error)) => warn!(
                backend,
                error = %crate::cli::host_redactor().redact(&format!("{error:#}")),
                "Model discovery failed"
            ),
            Err(_) => debug!(backend, "Model discovery timed out"),
        }
    }
    {
        let mut current = CACHE.lock().unwrap();
        for (backend, models) in found {
            if current.get(&backend) != Some(&models) {
                info!(backend = %backend, count = models.as_array().map_or(0, Vec::len), "Discovered CLI models");
            }
            current.insert(backend, models);
        }
    }
    let mut efforts = EFFORTS.lock().unwrap();
    for backend in crate::cli::registry().all().iter().map(|adapter| adapter.name()) {
        if !active.contains(backend) {
            efforts.clear_cli(backend);
        }
    }
    for (backend, models) in found_efforts {
        record_efforts(&mut efforts, backend, &models);
    }
}

pub fn command_exists(command: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| command_in(command, &paths))
}

pub(crate) fn command_in(command: &str, paths: &std::ffi::OsStr) -> bool {
    std::env::split_paths(paths).filter_map(|dir| program_in(&dir, command)).any(|program| program.is_file())
}

pub(crate) fn only_npm_script(command: &str, paths: &std::ffi::OsStr) -> bool {
    !command_in(command, paths)
        && std::env::split_paths(paths).filter_map(|dir| npm_script_in(&dir, command)).any(|script| script.is_file())
}

pub async fn discover(backend: &str) -> Result<Vec<ModelOption>> {
    if let Some(adapter) = crate::cli::registry().for_cli(backend) {
        return adapter.discover_models().await;
    }
    if backend == "grok" {
        return grok().await;
    }
    Err(anyhow!("no model discovery for {backend}"))
}

pub(crate) fn command(bin: impl AsRef<std::ffi::OsStr>) -> Result<Command> {
    let mut cmd = crate::cli::job_command(bin);
    crate::cli::configure_child_environment(&mut cmd, &BTreeMap::new())?;
    cmd.kill_on_drop(true).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    Ok(cmd)
}

pub(crate) async fn output(mut cmd: Command) -> Result<String> {
    let mut child = cmd.spawn()?;
    let stderr = crate::cli::stderr_tail(child.stderr.take(), crate::cli::host_redactor());
    let out = child.wait_with_output().await?;
    anyhow::ensure!(out.status.success(), "exited with {}: {}", out.status, stderr.lock().unwrap().trim());
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

pub(crate) async fn converse(mut cmd: Command, requests: &[Value], done: impl Fn(&Value) -> bool) -> Result<Value> {
    cmd.stdin(Stdio::piped());
    let state = crate::cli::own_cli_state().await;
    let mut child: Child = cmd.spawn()?;
    drop(state);
    let stderr = crate::cli::stderr_tail(child.stderr.take(), crate::cli::host_redactor());
    let mut stdin = child.stdin.take().context("stdin")?;
    for request in requests {
        stdin.write_all(format!("{request}\n").as_bytes()).await?;
    }
    stdin.flush().await?;
    let mut lines = BufReader::new(child.stdout.take().context("stdout")?).lines();
    while let Some(line) = lines.next_line().await? {
        if let Ok(value) = serde_json::from_str::<Value>(&line) {
            if done(&value) {
                drop(stdin);
                let _ = child.kill().await;
                return Ok(value);
            }
        }
    }
    drop(stdin);
    let status = child.wait().await?;
    Err(anyhow!("CLI exited with {status} before reporting models: {}", stderr.lock().unwrap().trim()))
}

fn claude_efforts(model: &Value) -> Option<Vec<Effort>> {
    if model.get("supportsEffort").and_then(Value::as_bool) == Some(false) {
        return Some(Vec::new());
    }
    let levels = model.get("supportedEffortLevels").and_then(Value::as_array)?;
    Some(Effort::parse_all(levels.iter().filter_map(Value::as_str)))
}

pub(crate) fn parse_claude(response: &Value) -> Vec<ModelOption> {
    response
        .pointer("/response/response/models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m.get("value")?.as_str()?;
            if id == "default" {
                return None;
            }
            let mut aliases = Vec::new();
            if let Some(resolved) = m.get("resolvedModel").and_then(Value::as_str) {
                if resolved != id {
                    aliases.push(resolved.to_string());
                }
            }
            Some(ModelOption {
                id: id.to_string(),
                label: m.get("displayName").and_then(Value::as_str).unwrap_or(id).to_string(),
                efforts: claude_efforts(m),
                aliases,
            })
        })
        .collect()
}

fn codex_efforts(model: &Value) -> Option<Vec<Effort>> {
    let levels = model.get("supportedReasoningEfforts").and_then(Value::as_array)?;
    Some(Effort::parse_all(
        levels
            .iter()
            .filter_map(|entry| entry.get("reasoningEffort").and_then(Value::as_str)),
    ))
}

pub(crate) fn parse_codex(response: &Value) -> Vec<ModelOption> {
    response
        .pointer("/result/data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|m| !m.get("hidden").and_then(Value::as_bool).unwrap_or(false))
        .filter_map(|m| {
            let id = m.get("model").or_else(|| m.get("id"))?.as_str()?;
            Some(ModelOption {
                id: id.to_string(),
                label: m.get("displayName").and_then(Value::as_str).unwrap_or(id).to_string(),
                efforts: codex_efforts(m),
                aliases: Vec::new(),
            })
        })
        .collect()
}

fn configured_providers(models_yml: Option<&str>) -> HashSet<String> {
    models_yml
        .and_then(|text| serde_yaml::from_str::<serde_yaml::Value>(text).ok())
        .and_then(|config| config.get("providers").and_then(serde_yaml::Value::as_mapping).cloned())
        .map(|providers| providers.keys().filter_map(|k| k.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

fn omp_efforts(model: &Value) -> Option<Vec<Effort>> {
    if model.get("reasoning").and_then(Value::as_bool) == Some(false) {
        return Some(Vec::new());
    }
    let thinking = model.get("thinking")?;
    if thinking.is_null() {
        return (model.get("reasoning").and_then(Value::as_bool) == Some(false)).then(Vec::new);
    }
    let levels = thinking.get("efforts").and_then(Value::as_array)?;
    Some(Effort::parse_all(levels.iter().filter_map(Value::as_str)))
}

pub(crate) fn parse_omp(listing: &Value, models_yml: Option<&str>, signed_in: Option<&str>) -> Vec<ModelOption> {
    let mut configured = configured_providers(models_yml);
    if !configured.is_empty() {
        configured.extend(signed_in.map(str::to_string));
    }
    listing
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|m| m.get("kind").and_then(Value::as_str).is_none_or(|k| k == "chat"))
        .filter(|m| {
            configured.is_empty()
                || m.get("provider").and_then(Value::as_str).is_some_and(|p| configured.contains(p))
        })
        .filter_map(|m| {
            let id = m.get("selector")?.as_str()?;
            let mut aliases = Vec::new();
            if let Some(short) = m.get("id").and_then(Value::as_str) {
                if short != id {
                    aliases.push(short.to_string());
                }
            }
            Some(ModelOption {
                id: id.to_string(),
                label: m.get("name").and_then(Value::as_str).unwrap_or(id).to_string(),
                efforts: omp_efforts(m),
                aliases,
            })
        })
        .collect()
}

pub(crate) fn parse_cursor(text: &str) -> Vec<ModelOption> {
    let mut seen = HashSet::new();
    text.lines()
        .filter_map(|line| line.trim().split_once(" - "))
        .map(|(id, label)| (id.trim(), label.trim().trim_end_matches("(current)").trim_end_matches("(default)").trim()))
        .filter(|(id, _)| !id.is_empty() && !id.contains(' ') && *id != "auto" && seen.insert(id.to_string()))
        .map(|(id, label)| ModelOption::named(id, label))
        .collect()
}

async fn grok() -> Result<Vec<ModelOption>> {
    let mut cmd = command("grok")?;
    cmd.arg("models");
    let text = output(cmd).await?;
    let listed = text.split_once("Available models:").map(|(_, rest)| rest).unwrap_or_default();
    Ok(parse_lines(listed, |_| true))
}

pub(crate) fn parse_lines(text: &str, keep: impl Fn(&str) -> bool) -> Vec<ModelOption> {
    let mut seen = HashSet::new();
    text.lines()
        .filter_map(|line| line.trim().trim_start_matches("* ").split_whitespace().next())
        .filter(|id| keep(id) && seen.insert(id.to_string()))
        .map(|id| ModelOption::named(id, id))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_command_is_an_exe_in_a_full_path_and_an_npm_script_alone_is_noticed() {
        let root = std::env::temp_dir().join(format!("loka-commands-{}", uuid::Uuid::new_v4().simple()));
        let planted = std::path::PathBuf::from(format!("planted-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&planted).unwrap();
        for name in ["codex.exe", "codex.cmd"] {
            std::fs::write(planted.join(name), "").unwrap();
        }
        let paths = std::env::join_paths([planted.as_path(), &root]).unwrap();
        let seen = || (command_in("codex", &paths), only_npm_script("codex", &paths));
        let nothing = seen();
        std::fs::write(root.join("codex"), "").unwrap();
        std::fs::write(root.join("codex.cmd"), "").unwrap();
        let npm = seen();
        std::fs::write(root.join("codex.exe"), "").unwrap();
        let native = seen();
        std::fs::remove_dir_all(&planted).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!((nothing, npm, native), ((false, false), (false, true), (true, false)));
    }

    #[test]
    fn claude_skips_the_default_alias() {
        let response = json!({"response": {"response": {"models": [
            {"value": "default", "displayName": "Default"},
            {"value": "opus", "displayName": "Opus 5.5"},
            {"value": "claude-fable-5-1", "displayName": "Fable 5.1"}
        ]}}});
        let ids: Vec<_> = parse_claude(&response).into_iter().map(|m| m.id).collect();
        assert_eq!(ids, ["opus", "claude-fable-5-1"]);
    }

    #[test]
    fn codex_skips_hidden_models() {
        let response = json!({"result": {"data": [
            {"id": "gpt-6.1-sol", "model": "gpt-6.1-sol", "displayName": "GPT-6.1-Sol", "hidden": false},
            {"id": "internal", "model": "internal", "hidden": true}
        ]}});
        assert_eq!(
            parse_codex(&response),
            [ModelOption::named("gpt-6.1-sol", "GPT-6.1-Sol")]
        );
    }

    #[test]
    fn omp_keeps_only_configured_providers() {
        let listing = json!({"models": [
            {"provider": "amazon-bedrock", "kind": "chat", "selector": "amazon-bedrock/kimi", "name": "Kimi"},
            {"provider": "fal", "kind": "chat", "selector": "fal/kimi-k3", "name": "fal Kimi-K3"},
            {"provider": "fal", "kind": "image", "selector": "fal/flux", "name": "Flux"},
            {"provider": "stencil", "kind": "chat", "selector": "stencil/anthropic/claude-opus-5-5", "name": "Claude Opus 5.5"}
        ]});
        let yml = include_str!("../../shared/omp-models.yml");
        let ids: Vec<_> = parse_omp(&listing, Some(yml), None).into_iter().map(|m| m.id).collect();
        assert_eq!(ids, ["fal/kimi-k3"]);
        let signed_in: Vec<_> = parse_omp(&listing, Some(yml), Some("stencil")).into_iter().map(|m| m.id).collect();
        assert_eq!(signed_in, ["fal/kimi-k3", "stencil/anthropic/claude-opus-5-5"]);
        assert_eq!(parse_omp(&listing, None, None).len(), 3);
    }

    #[test]
    fn cursor_listing_keeps_ids_and_labels() {
        let text = "Available models\n\nauto - Auto (default)\ncomposer-2.5 - Composer 2.5 (current)\ngpt-5.2 - GPT-5.2\nTip: use --model\n";
        let models = parse_cursor(text);
        assert_eq!(models, vec![
            ModelOption::named("composer-2.5", "Composer 2.5"),
            ModelOption::named("gpt-5.2", "GPT-5.2"),
        ]);
    }

    #[test]
    fn grok_and_opencode_text_listings() {
        let grok = "You are not authenticated.\n\nDefault model: grok-build\n\nAvailable models:\n  * grok-build (default)\n  grok-4\n";
        let listed = grok.split_once("Available models:").unwrap().1;
        let ids: Vec<_> = parse_lines(listed, |_| true).into_iter().map(|m| m.id).collect();
        assert_eq!(ids, ["grok-build", "grok-4"]);
        let opencode = "openrouter/moonshotai/kimi-k2.6\nanthropic/claude-sonnet-5\nnot a model\n";
        assert_eq!(parse_lines(opencode, |l| l.contains('/')).len(), 2);
    }

    #[test]
    fn parses_per_model_efforts_across_claude_codex_and_omp() {
        let claude = json!({"response": {"response": {"models": [
            {"value": "opus", "resolvedModel": "claude-opus-4-7", "displayName": "Opus", "supportsEffort": true, "supportedEffortLevels": ["low", "medium", "high", "max"]},
            {"value": "haiku", "displayName": "Haiku", "supportsEffort": false},
            {"value": "old", "displayName": "Old"}
        ]}}});
        let claude_models = parse_claude(&claude);
        assert_eq!(claude_models[0].efforts, Some(vec![Effort::Low, Effort::Medium, Effort::High, Effort::Max]));
        assert_eq!(claude_models[0].aliases, vec!["claude-opus-4-7"]);
        assert_eq!(claude_models[1].efforts, Some(Vec::new()));
        assert_eq!(claude_models[2].efforts, None);

        let codex = json!({"result": {"data": [
            {"id": "gpt-5.4", "displayName": "GPT-5.4", "supportedReasoningEfforts": [
                {"reasoningEffort": "none"},
                {"reasoningEffort": "low"},
                {"reasoningEffort": "xhigh"}
            ]},
            {"id": "gpt-plain", "displayName": "Plain", "supportedReasoningEfforts": []}
        ]}});
        let codex_models = parse_codex(&codex);
        assert_eq!(codex_models[0].efforts, Some(vec![Effort::Low, Effort::XHigh]));
        assert_eq!(codex_models[1].efforts, Some(Vec::new()));

        let omp = json!({"models": [
            {"provider": "fal", "id": "glm-5.3", "selector": "fal/glm-5.3", "reasoning": true, "thinking": {"efforts": ["low", "high", "max"]}},
            {"provider": "fal", "id": "plain", "selector": "fal/plain", "reasoning": false, "thinking": null},
            {"provider": "fal", "id": "legacy", "selector": "fal/legacy", "reasoning": true}
        ]});
        let omp_models = parse_omp(&omp, None, None);
        assert_eq!(omp_models[0].efforts, Some(vec![Effort::Low, Effort::High, Effort::Max]));
        assert_eq!(omp_models[0].aliases, vec!["glm-5.3"]);
        assert_eq!(omp_models[1].efforts, Some(Vec::new()));
        assert_eq!(omp_models[2].efforts, None);

        let mut catalog = EffortCatalog::default();
        record_efforts(&mut catalog, "claude", &claude_models);
        assert_eq!(catalog.get("claude", "claude-opus-4-7"), Some(vec![Effort::Low, Effort::Medium, Effort::High, Effort::Max]));
        record_efforts(&mut catalog, "claude", &claude_models[1..]);
        assert_eq!(catalog.get("claude", "claude-opus-4-7"), None);
        assert_eq!(catalog.get("claude", "haiku"), Some(Vec::new()));
    }

    #[tokio::test]
    #[ignore]
    async fn live_discovery() {
        for adapter in crate::cli::registry().all() {
            if adapter.is_available_on_runner() {
                let backend = adapter.name();
                println!("{backend}: {:?}", discover(backend).await.map(|m| m.into_iter().map(|m| m.id).collect::<Vec<_>>()));
            }
        }
    }
}
