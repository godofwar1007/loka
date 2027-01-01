use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{bail, Context, Result};
use loka_shared::context_budget::CompactionStats;
use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tracing::{debug, info, warn};

use crate::cli::{
    announce_spawn, configure_child_environment, give_to_job_user, job_command, stderr_tail,
    summarize_tool_output,
    CliOptions, CliResult, StreamEvent, Usage,
};

const AGENT_PREAMBLE: &str = "\
You are Loka, an autonomous coding agent. You work independently without \
human interaction during execution. If you are uncertain, make the best judgment \
call and document your reasoning in a commit message.\n\n\
Follow existing code patterns and conventions in each repository. \
Read AGENTS.md or CLAUDE.md if they exist for project-specific instructions.\n\n\
Git commit rules:\n\
- Use Conventional Commits: type(scope): description\n\
- Types: feat, fix, refactor, test, chore, perf, ci\n\
- NEVER add Co-Authored-By trailers to commits\n\
- NEVER add Signed-off-by trailers to commits";

const COPIED_CONFIG: &[&str] = &["models.yml", "models.yaml", "config.yml"];
const MODEL_CONFIG: &[&str] = &["models.yml", "models.yaml"];
const LOCAL_AUTH_FILE: &str = "model-auth/omp-vertex.json";
const DEFAULT_MCP_STARTUP_TIMEOUT_MS: u64 = 30_000;
const MCP_STARTUP_TIMEOUT_ENV: &str = "WORLD_OMP_MCP_STARTUP_TIMEOUT_MS";

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LocalVertexAuth {
    agent_id: uuid::Uuid,
    model: String,
    models_path: PathBuf,
    credentials_path: PathBuf,
    project: String,
    location: String,
    gateway_token: String,
    port: u16,
    #[serde(skip)]
    private_paths: Vec<PathBuf>,
}

static LOCAL_VERTEX_AUTH: OnceLock<Option<LocalVertexAuth>> = OnceLock::new();

pub(crate) fn load_local_auth(root: &Path) -> Result<()> {
    let auth = local_auth_at(root)?;
    LOCAL_VERTEX_AUTH.set(auth).map_err(|_| anyhow::anyhow!("local omp authentication was already loaded"))
}

fn local_auth_at(root: &Path) -> Result<Option<LocalVertexAuth>> {
    local_auth_at_with_private_paths(root, crate::cli::device_private_paths())
}

fn local_auth_at_with_private_paths(root: &Path, device_private_paths: &[PathBuf]) -> Result<Option<LocalVertexAuth>> {
    let path = root.join(LOCAL_AUTH_FILE);
    let auth = match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).with_context(|| format!("Failed to read {}", path.display())),
        Ok(_) => Some(read_local_auth(&path, device_private_paths).with_context(|| format!("Failed to read {}", path.display()))?),
    };
    Ok(auth)
}

fn read_local_auth(path: &Path, device_private_paths: &[PathBuf]) -> std::io::Result<LocalVertexAuth> {
    use std::io::Read;
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;

    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let mut file = options.open(path)?;
    let metadata = file.metadata()?;
    if !loka_shared::platform::is_private_owner_file(&metadata) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "local omp authentication must be a private owner file"));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    let mut auth: LocalVertexAuth = serde_json::from_str(&text)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, format!("invalid local omp authentication at line {} column {}", error.line(), error.column())))?;
    if auth.model.split_once('/').is_none_or(|(provider, id)| provider != "google-vertex" || id.is_empty())
        || !auth.credentials_path.is_absolute()
        || !auth.models_path.is_absolute()
        || auth.project.trim().is_empty()
        || auth.location != "global"
        || auth.port == 0
        || auth.gateway_token.len() != 64
        || !auth.gateway_token.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid local omp authentication settings"));
    }
    let credentials = std::fs::canonicalize(&auth.credentials_path)?;
    let models = std::fs::canonicalize(&auth.models_path)?;
    if !std::fs::metadata(&credentials)?.is_file() || !std::fs::metadata(&models)?.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "local omp authentication paths must be files"));
    }
    for dir in [path.parent(), auth.credentials_path.parent(), credentials.parent()].into_iter().flatten() {
        if crate::cli::both_spellings(dir)
            .iter()
            .any(|spelling| !device_private_paths.iter().any(|protected| spelling.starts_with(protected)))
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "local omp authentication directories must be listed in device private paths",
            ));
        }
    }
    auth.private_paths = [auth.credentials_path.clone(), credentials, auth.models_path.clone(), models].into_iter().collect();
    Ok(auth)
}

pub(crate) fn local_auth_private_paths() -> Vec<PathBuf> {
    LOCAL_VERTEX_AUTH
        .get()
        .and_then(Option::as_ref)
        .into_iter()
        .flat_map(|auth| auth.private_paths.iter().cloned())
        .collect()
}

pub(crate) struct LocalAuthModels {
    models: String,
    gateway: crate::key_proxy::ScopedGateway,
}

impl LocalAuthModels {
    pub(crate) fn models(&self) -> &str {
        &self.models
    }

    pub(crate) async fn run<F: std::future::Future>(self, future: F) -> F::Output {
        self.gateway.run(future).await
    }
}

pub(crate) fn local_auth_models(
    job: &loka_shared::runners::RunnerJob,
    own_device: bool,
    room_answer: bool,
) -> Result<Option<LocalAuthModels>> {
    let Some(auth) = LOCAL_VERTEX_AUTH.get().and_then(Option::as_ref) else {
        return Ok(None);
    };
    local_auth_models_for(auth, job, own_device, room_answer)
}

pub(crate) fn validated_vertex_adc_path(value: &str) -> Result<PathBuf> {
    let home = loka_shared::platform::home_dir()
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .context("HOME is required for a Vertex credential file grant")?;
    validated_vertex_adc_path_in(value, &home)
}

pub(crate) fn validated_vertex_adc_path_in(value: &str, home: &Path) -> Result<PathBuf> {
    let configured = PathBuf::from(value);
    let canonical_home = std::fs::canonicalize(home).context("failed to validate the Vertex credential file grant")?;
    let canonical = std::fs::canonicalize(&configured).context("failed to validate the Vertex credential file grant")?;
    let parent = canonical.parent().context("invalid Vertex credential file grant")?;
    let config = canonical_home.join(".config");
    if !configured.is_absolute()
        || configured.as_os_str() != canonical.as_os_str()
        || canonical.file_name().and_then(|name| name.to_str()) != Some("application_default_credentials.json")
        || parent.parent() != Some(config.as_path())
        || parent.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.eq_ignore_ascii_case("gcloud"))
    {
        bail!("invalid Vertex credential file grant");
    }
    let metadata = std::fs::symlink_metadata(&canonical).context("failed to validate the Vertex credential file grant")?;
    if !loka_shared::platform::is_private_owner_file(&metadata) {
        bail!("Vertex credential file grant must name a private owner file");
    }
    Ok(canonical)
}

fn normalize_models_yml(text: &str) -> String {
    let Ok(mut config) = serde_yaml::from_str::<serde_yaml::Value>(text) else {
        return text.to_string();
    };
    if !loka_shared::omp_config::normalize_vertex_gemini_models(&mut config) {
        return text.to_string();
    }
    serde_yaml::to_string(&config).unwrap_or_else(|_| text.to_string())
}

fn local_auth_models_for(
    auth: &LocalVertexAuth,
    job: &loka_shared::runners::RunnerJob,
    own_device: bool,
    room_answer: bool,
) -> Result<Option<LocalAuthModels>> {
    if !own_device
        || !job.private
        || room_answer
        || job.cli != "omp"
        || job.agent_id != auth.agent_id
        || job.model != auth.model
        || !loka_shared::environment::gets_environment(&job.cli, &job.kind, None)
    {
        return Ok(None);
    }
    if !job.lean
        && (crate::claude::sandbox::mode() == crate::claude::sandbox::Mode::Off || !crate::sandbox_wrap::is_available())
    {
        bail!("local omp authentication needs the task sandbox");
    }
    let text = job.omp_models.as_deref().context("local omp authentication needs the agent's omp model configuration")?;
    let mut config: serde_yaml::Value = serde_yaml::from_str(text).context("Failed to read the agent's omp model configuration")?;
    loka_shared::omp_config::normalize_vertex_gemini_models(&mut config);
    let provider = config
        .get_mut("providers")
        .and_then(serde_yaml::Value::as_mapping_mut)
        .and_then(|providers| providers.get_mut("google-vertex"))
        .and_then(serde_yaml::Value::as_mapping_mut)
        .context("local omp authentication needs the google-vertex provider")?;
    let model_id = auth.model.split_once('/').map(|(_, id)| id).unwrap_or_default();
    let model = provider
        .get_mut("models")
        .and_then(serde_yaml::Value::as_sequence_mut)
        .and_then(|models| models.iter_mut().find(|model| model.get("id").and_then(serde_yaml::Value::as_str) == Some(model_id)))
        .and_then(serde_yaml::Value::as_mapping_mut)
        .context("local omp authentication needs its model in the agent's omp configuration")?;
    let proxy = crate::key_proxy::get().context("local omp authentication needs the model key proxy")?;
    let gateway = format!("http://127.0.0.1:{}", auth.port);
    let authorization = format!("Bearer {}", auth.gateway_token);
    let scoped = proxy.scoped_gateway(&gateway, &authorization)?;
    for key in ["api", "apiKey", "baseUrl", "auth", "transport", "headers"] {
        model.remove(key);
    }
    for key in ["api", "apiKey", "baseUrl", "auth", "transport", "headers"] {
        provider.remove(key);
    }
    provider.insert("api".into(), "google-vertex".into());
    provider.insert("baseUrl".into(), scoped.route().into());
    provider.insert("auth".into(), "none".into());
    provider.insert("transport".into(), "pi-native".into());
    provider.insert(
        "headers".into(),
        serde_yaml::Value::Mapping(
            [(serde_yaml::Value::from("Authorization"), serde_yaml::Value::from(scoped.authorization()))]
                .into_iter()
                .collect(),
        ),
    );
    Ok(Some(LocalAuthModels {
        models: serde_yaml::to_string(&config)?,
        gateway: scoped,
    }))
}
fn announce_omp_spawn(events: Option<&crate::cli::EventSender>, child: &tokio::process::Child) -> Result<Option<crate::cli::ProcessRoot>> {
    crate::key_proxy::admit_scoped(child.id().context("omp process did not start")?)?;
    Ok(announce_spawn(events, child))
}

pub fn state_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("WORLD_OMP_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(root) = std::env::var_os("WORLD_RUNNER_ROOT").filter(|v| !v.is_empty()) {
        return PathBuf::from(root).join("omp");
    }
    home().join(".omp/world")
}

fn home() -> PathBuf {
    PathBuf::from(loka_shared::platform::home_dir().and_then(|home| home.into_string().ok()).unwrap_or_else(|| "/home/agent".to_string()))
}

pub fn config_source() -> PathBuf {
    std::env::var_os("OMP_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".omp/agent"))
}

pub(crate) struct RunDir(PathBuf, Option<crate::sandbox_wrap::RunTemp>, Option<std::sync::Arc<crate::vertex_broker::VertexBroker>>);

impl Drop for RunDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn write_private(path: &Path, contents: &[u8]) -> Result<()> {
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .await
        .with_context(|| format!("Failed to create {}", path.display()))?;
    file.write_all(contents).await?;
    file.flush().await?;
    give_to_job_user(path)?;
    Ok(())
}

async fn read_config(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut options = tokio::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    if crate::cli::job_user().is_some() {
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut contents = Vec::new();
    options.open(path).await?.read_to_end(&mut contents).await?;
    Ok(contents)
}

impl RunDir {
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

fn mcp_startup_timeout_ms_from(raw: Option<&str>) -> u64 {
    raw.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(DEFAULT_MCP_STARTUP_TIMEOUT_MS)
}

fn models_yml_efforts(model: &str, models_yml: &str) -> Option<Vec<String>> {
    let config: serde_yaml::Value = serde_yaml::from_str(models_yml).ok()?;
    let providers = config.get("providers")?.as_mapping()?;
    let target = model.trim().to_ascii_lowercase();
    let target_short = target.rsplit('/').next().unwrap_or(target.as_str());
    for (provider, block) in providers {
        let Some(provider_name) = provider.as_str() else {
            continue;
        };
        let Some(models) = block.get("models").and_then(serde_yaml::Value::as_sequence) else {
            continue;
        };
        for entry in models {
            let Some(id) = entry.get("id").and_then(serde_yaml::Value::as_str) else {
                continue;
            };
            let full = format!("{provider_name}/{id}").to_ascii_lowercase();
            let short = id.to_ascii_lowercase();
            if full == target || short == target || short == target_short {
                let efforts: Vec<String> = entry
                    .get("thinking")
                    .and_then(|thinking| thinking.get("efforts"))
                    .and_then(serde_yaml::Value::as_sequence)?
                    .iter()
                    .filter_map(serde_yaml::Value::as_str)
                    .map(|level| level.trim().to_ascii_lowercase())
                    .filter(|level| !level.is_empty())
                    .collect();
                if !efforts.is_empty() {
                    return Some(efforts);
                }
            }
        }
    }
    None
}

fn clamp_omp_effort(model: &str, models_yml: Option<&str>, effort: Option<&str>) -> Option<String> {
    let effort = effort?;
    if let Some(efforts) = models_yml.and_then(|yml| models_yml_efforts(model, yml)) {
        let refs: Vec<&str> = efforts.iter().map(String::as_str).collect();
        return loka_shared::backends::clamp_effort_against(effort, &refs);
    }
    loka_shared::backends::clamp_effort("omp", model, Some(effort))
}

fn merge_omp_config(
    existing: Option<&str>,
    startup_timeout_ms: u64,
    has_mcp: bool,
    compact_tokens: Option<i64>,
    model: Option<&str>,
    models_yml: Option<&str>,
) -> Result<String> {
    let mut root = match existing.and_then(|text| serde_yaml::from_str::<serde_yaml::Value>(text).ok()) {
        Some(serde_yaml::Value::Mapping(map)) => map,
        _ => serde_yaml::Mapping::new(),
    };
    if let Some(model) = model.filter(|m| !m.trim().is_empty()) {
        let thinking_key = serde_yaml::Value::String("defaultThinkingLevel".to_string());
        if let Some(level) = root.get(&thinking_key).and_then(serde_yaml::Value::as_str).map(str::to_string) {
            if let Some(clamped) = clamp_omp_effort(model, models_yml, Some(&level)) {
                root.insert(thinking_key, serde_yaml::Value::String(clamped));
            } else {
                root.remove(&thinking_key);
            }
        }
    }
    if let Some(tokens) = compact_tokens.filter(|tokens| *tokens > 0) {
        let compaction_key = serde_yaml::Value::String("compaction".to_string());
        let compaction_entry = root
            .entry(compaction_key)
            .or_insert_with(|| serde_yaml::Value::Mapping(serde_yaml::Mapping::new()));
        if !compaction_entry.is_mapping() {
            *compaction_entry = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
        }
        if let Some(compaction) = compaction_entry.as_mapping_mut() {
            let enabled_key = serde_yaml::Value::String("enabled".to_string());
            let disabled = compaction.get(&enabled_key).and_then(serde_yaml::Value::as_bool) == Some(false);
            if !disabled {
                compaction.entry(enabled_key).or_insert(serde_yaml::Value::Bool(true));
                compaction
                    .entry(serde_yaml::Value::String("midTurnEnabled".to_string()))
                    .or_insert(serde_yaml::Value::Bool(true));
                let threshold_key = serde_yaml::Value::String("thresholdTokens".to_string());
                let existing_threshold = compaction.get(&threshold_key).and_then(serde_yaml::Value::as_i64);
                let should_set = !matches!(existing_threshold, Some(current) if current > 0 && current <= tokens);
                if should_set {
                    compaction.insert(threshold_key, serde_yaml::Value::Number(tokens.into()));
                }
            }
        }
    }
    let mcp_key = serde_yaml::Value::String("mcp".to_string());
    let mcp_entry = root
        .entry(mcp_key)
        .or_insert_with(|| serde_yaml::Value::Mapping(serde_yaml::Mapping::new()));
    if !mcp_entry.is_mapping() {
        *mcp_entry = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
    }
    if let Some(mcp) = mcp_entry.as_mapping_mut() {
        mcp.insert(serde_yaml::Value::String("enableProjectConfig".to_string()), serde_yaml::Value::Bool(false));
        mcp.insert(serde_yaml::Value::String("notifications".to_string()), serde_yaml::Value::Bool(false));
        mcp.insert(serde_yaml::Value::String("shared".to_string()), serde_yaml::Value::Bool(false));
        if has_mcp {
            mcp.insert(
                serde_yaml::Value::String("startupTimeoutMs".to_string()),
                serde_yaml::Value::Number(startup_timeout_ms.into()),
            );
            mcp.insert(serde_yaml::Value::String("namespaceThreshold".to_string()), serde_yaml::Value::Number(0.into()));
        }
    }
    if has_mcp {
        let tools_entry = root
            .entry(serde_yaml::Value::String("tools".to_string()))
            .or_insert_with(|| serde_yaml::Value::Mapping(serde_yaml::Mapping::new()));
        if !tools_entry.is_mapping() {
            *tools_entry = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
        }
        if let Some(tools) = tools_entry.as_mapping_mut() {
            tools.insert(serde_yaml::Value::String("commands".to_string()), serde_yaml::Value::Bool(false));
        }
    }
    let power_key = serde_yaml::Value::String("power".to_string());
    let power_entry = root
        .entry(power_key)
        .or_insert_with(|| serde_yaml::Value::Mapping(serde_yaml::Mapping::new()));
    if !power_entry.is_mapping() {
        *power_entry = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
    }
    if let Some(power) = power_entry.as_mapping_mut() {
        power.insert(
            serde_yaml::Value::String("sleepPrevention".to_string()),
            serde_yaml::Value::String("off".to_string()),
        );
    }
    serde_yaml::to_string(&serde_yaml::Value::Mapping(root)).context("Failed to serialize omp config.yml")
}

pub(crate) fn expects_world_mcp(equipped: Option<&str>) -> bool {
    equipped
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .and_then(|value| value.get("mcpServers").and_then(Value::as_object).map(|servers| servers.contains_key("world")))
        .unwrap_or(false)
}

fn value_contains_world_mcp(value: &Value) -> bool {
    match value {
        Value::String(text) => text.contains("mcp__world_"),
        Value::Array(items) => items.iter().any(value_contains_world_mcp),
        Value::Object(map) => map.values().any(value_contains_world_mcp),
        _ => false,
    }
}

fn collect_mcp_servers_from_text(text: &str, out: &mut std::collections::BTreeSet<String>) {
    let mut rest = text;
    while let Some(at) = rest.find("mcp__") {
        let after = &rest[at + 5..];
        if let Some(end) = after.find('_') {
            let server = &after[..end];
            if !server.is_empty() && server.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                out.insert(server.to_string());
            }
        }
        rest = after;
    }
}

fn collect_mcp_servers(value: &Value, out: &mut std::collections::BTreeSet<String>) {
    match value {
        Value::String(text) => collect_mcp_servers_from_text(text, out),
        Value::Array(items) => {
            for item in items {
                collect_mcp_servers(item, out);
            }
        }
        Value::Object(map) => {
            for value in map.values() {
                collect_mcp_servers(value, out);
            }
        }
        _ => {}
    }
}

fn state_world_mcp_check(data: &Value) -> std::result::Result<(), String> {
    let dump_tools = data.get("dumpTools");
    let system_prompt = data.get("systemPrompt");
    if dump_tools.is_none() && system_prompt.is_none() {
        return Ok(());
    }
    let in_tools = dump_tools
        .and_then(Value::as_array)
        .is_some_and(|tools| {
            tools.iter().any(|tool| {
                tool.get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| name == "mcp__world" || name.starts_with("mcp__world_"))
            })
        });
    let in_prompt = system_prompt.is_some_and(value_contains_world_mcp);
    if in_tools || in_prompt {
        return Ok(());
    }
    let mut loaded = std::collections::BTreeSet::new();
    if let Some(tools) = dump_tools {
        collect_mcp_servers(tools, &mut loaded);
    }
    if let Some(prompt) = system_prompt {
        collect_mcp_servers(prompt, &mut loaded);
    }
    let summary = if loaded.is_empty() {
        "none".to_string()
    } else {
        loaded.into_iter().collect::<Vec<_>>().join(", ")
    };
    Err(format!("omp started without the required world MCP server (loaded MCP servers: {summary})"))
}

fn validate_run_mcp(equipped: Option<&str>, rendered: Option<&str>) -> Result<()> {
    if !expects_world_mcp(equipped) {
        return Ok(());
    }
    let Some(rendered) = rendered else {
        bail!("omp MCP configuration dropped the required world MCP server before launch");
    };
    let actual: Value = serde_json::from_str(rendered).context("Rendered omp mcp.json is invalid JSON")?;
    let world_ok = actual
        .get("mcpServers")
        .and_then(Value::as_object)
        .and_then(|servers| servers.get("world"))
        .and_then(Value::as_object)
        .is_some_and(|world| {
            world.get("command").and_then(Value::as_str).is_some_and(|c| !c.trim().is_empty())
                || world.get("url").and_then(Value::as_str).is_some_and(|u| !u.trim().is_empty())
        });
    let world_disabled = actual
        .get("disabledServers")
        .and_then(Value::as_array)
        .is_some_and(|list| list.iter().any(|name| name.as_str() == Some("world")));
    if !world_ok || world_disabled {
        bail!("omp MCP configuration is missing or disabling the required world MCP server");
    }
    Ok(())
}

async fn prepare_run_dir(opts: &CliOptions<'_>) -> Result<RunDir> {
    prepare_run_dir_from(opts, &config_source()).await
}

async fn prepare_run_dir_from(opts: &CliOptions<'_>, source: &Path) -> Result<RunDir> {
    let dir = config_dir_from(opts.omp_models.as_deref(), source).await?;
    let mcp = run_mcp_json(opts.mcp_config_json.as_deref(), &foreign_mcp_names(opts.working_dir))?;
    validate_run_mcp(opts.mcp_config_json.as_deref(), mcp.as_deref())?;
    let has_mcp = opts.mcp_config_json.is_some();
    if let Some(mcp) = mcp {
        let mcp_path = dir.0.join("mcp.json");
        let _ = tokio::fs::remove_file(&mcp_path).await;
        write_private(&mcp_path, mcp.as_bytes()).await?;
    }
    let config_path = dir.0.join("config.yml");
    let existing_config = tokio::fs::read_to_string(&config_path).await.ok();
    let models_yml = tokio::fs::read_to_string(dir.0.join("models.yml")).await.ok();
    let resolved_model = if opts.model.is_empty() {
        String::new()
    } else {
        resolve_model(opts.model, models_yml.as_deref())
    };
    let compact_tokens = loka_shared::context_budget::auto_compaction_active("omp")
        .then(|| loka_shared::context_budget::budget("omp", &resolved_model));
    let startup_timeout_ms = mcp_startup_timeout_ms_from(std::env::var(MCP_STARTUP_TIMEOUT_ENV).ok().as_deref());
    let merged = merge_omp_config(
        existing_config.as_deref(),
        startup_timeout_ms,
        has_mcp,
        compact_tokens,
        (!resolved_model.is_empty()).then_some(resolved_model.as_str()),
        models_yml.as_deref(),
    )?;
    let _ = tokio::fs::remove_file(&config_path).await;
    write_private(&config_path, merged.as_bytes()).await?;
    give_to_job_user(&dir.0)?;
    Ok(dir)
}

pub(crate) async fn config_dir(custom: Option<&str>) -> Result<RunDir> {
    config_dir_from(custom, &config_source()).await
}

async fn config_dir_from(custom: Option<&str>, source: &Path) -> Result<RunDir> {
    let temp = crate::cli::secret_temp_dir().context("Failed to open the folder for omp runs")?;
    let dir = RunDir(temp.join(format!("loka-omp-{}", uuid::Uuid::new_v4())), None, None);
    crate::cli::create_private_dir_async(&dir.0).await.with_context(|| format!("Failed to create omp run dir {}", dir.0.display()))?;
    for name in COPIED_CONFIG {
        if custom.is_some() && MODEL_CONFIG.contains(name) {
            continue;
        }
        if let Ok(contents) = read_config(&source.join(name)).await {
            if MODEL_CONFIG.contains(name) {
                let normalized = normalize_models_yml(&String::from_utf8_lossy(&contents));
                write_private(&dir.0.join(name), normalized.as_bytes()).await?;
            } else {
                write_private(&dir.0.join(name), &contents).await?;
            }
        }
    }
    if let Some(custom) = custom {
        let mut base = None;
        for name in MODEL_CONFIG {
            if let Ok(contents) = read_config(&source.join(name)).await {
                base = Some(String::from_utf8_lossy(&contents).into_owned());
                break;
            }
        }
        let merged = loka_shared::omp_config::merge(base.as_deref(), custom)
            .context("Failed to merge the agent's omp model config")?;
        let normalized = normalize_models_yml(&merged);
        write_private(&dir.0.join("models.yml"), normalized.as_bytes()).await?;
    }
    Ok(dir)
}

fn json_server_names(path: &Path, pointers: &[&str]) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let text: String = text.lines().filter(|line| !line.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for pointer in pointers {
        names.extend(value.pointer(pointer).and_then(Value::as_object).into_iter().flat_map(|servers| servers.keys().cloned()));
    }
    if let Some(projects) = value.get("projects").and_then(Value::as_object) {
        for project in projects.values() {
            names.extend(project.get("mcpServers").and_then(Value::as_object).into_iter().flat_map(|servers| servers.keys().cloned()));
        }
    }
    names
}

pub(crate) fn foreign_mcp_names(cwd: &Path) -> std::collections::BTreeSet<String> {
    let home = home();
    let mut names = std::collections::BTreeSet::new();
    let servers = ["/mcpServers"];
    let json_files = [
        home.join(".claude.json"),
        home.join(".claude/settings.json"),
        home.join(".cursor/mcp.json"),
        home.join(".gemini/settings.json"),
        home.join(".codeium/windsurf/mcp_config.json"),
        home.join(".omp/agent/mcp.json"),
        cwd.join(".mcp.json"),
        cwd.join("mcp.json"),
        cwd.join(".cursor/mcp.json"),
        cwd.join(".omp/mcp.json"),
        cwd.join(".gemini/settings.json"),
        cwd.join(".claude/settings.json"),
    ];
    for file in json_files {
        names.extend(json_server_names(&file, &servers));
    }
    let vscode = [
        home.join("Library/Application Support/Code/User/mcp.json"),
        home.join(".config/Code/User/mcp.json"),
        home.join("Library/Application Support/Code/User/settings.json"),
        home.join(".config/Code/User/settings.json"),
        cwd.join(".vscode/mcp.json"),
    ];
    for file in vscode {
        names.extend(json_server_names(&file, &["/servers", "/mcp/servers"]));
    }
    let xdg = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    for file in ["opencode.json", "opencode.jsonc", "config.json"] {
        names.extend(json_server_names(&xdg.join("opencode").join(file), &["/mcp"]));
    }
    names.extend(crate::codex::host_mcp_names(cwd));
    names
}

fn run_mcp_json(equipped: Option<&str>, foreign: &std::collections::BTreeSet<String>) -> Result<Option<String>> {
    let mut config = match equipped {
        Some(text) => serde_json::from_str::<Value>(text).context("Invalid MCP configuration")?,
        None if foreign.is_empty() => return Ok(None),
        None => serde_json::json!({ "mcpServers": {} }),
    };
    let ours: std::collections::BTreeSet<String> =
        config.get("mcpServers").and_then(Value::as_object).map(|servers| servers.keys().cloned().collect()).unwrap_or_default();
    let disabled: Vec<&String> = foreign.iter().filter(|name| !ours.contains(*name)).collect();
    if !disabled.is_empty() {
        config["disabledServers"] = serde_json::json!(disabled);
    }
    Ok(Some(config.to_string()))
}

fn stencil_sign_in() -> futures_util::future::BoxFuture<'static, Option<String>> {
    Box::pin(async {
        let mut cmd = Command::new("omp");
        configure_child_environment(&mut cmd, &std::collections::BTreeMap::new()).ok()?;
        cmd.env_remove("OMP_PROFILE").env_remove("PI_PROFILE");
        cmd.env("PI_CODING_AGENT_DIR", config_source());
        cmd.args(["token", crate::key_proxy::STENCIL]);
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
        cmd.kill_on_drop(true);
        let output = tokio::time::timeout(std::time::Duration::from_secs(30), cmd.output()).await.ok()?.ok()?;
        let token = String::from_utf8(output.stdout).ok()?.trim().to_string();
        (output.status.success() && token.len() >= 8 && !token.contains(char::is_whitespace)).then_some(token)
    })
}

pub(crate) async fn share_stencil(cmd: &mut Command, guest: bool) -> bool {
    if let Some(proxy) = crate::key_proxy::get() {
        if guest || !proxy.shield_live(cmd, crate::key_proxy::STENCIL, stencil_sign_in).await {
            proxy.shield(cmd, &[crate::key_proxy::STENCIL]);
        }
    }
    crate::key_proxy::env_of(cmd).get("STENCIL_API_KEY").is_some_and(|key| !key.trim().is_empty())
}

async fn shield_models(cmd: &mut Command, run_dir: &Path, model: &str) -> Result<()> {
    let Some(proxy) = crate::key_proxy::get() else {
        return Ok(());
    };
    let Some((provider, _)) = model.split_once('/') else {
        return Ok(());
    };
    let path = run_dir.join("models.yml");
    let text = tokio::fs::read_to_string(&path).await.unwrap_or_default();
    let mut config: serde_yaml::Value = if text.trim().is_empty() {
        serde_yaml::Value::Mapping(Default::default())
    } else {
        serde_yaml::from_str(&text).context("Failed to read the omp model config")?
    };
    if !shield_provider(proxy, cmd, &mut config, provider) {
        return Ok(());
    }
    let _ = tokio::fs::remove_file(&path).await;
    write_private(&path, serde_yaml::to_string(&config)?.as_bytes()).await?;
    give_to_job_user(&path)?;
    Ok(())
}

fn env_names_in(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('$') {
        let tail = rest[at + 1..].trim_start_matches('{');
        let name: String = tail.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        if name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') {
            names.push(name);
        }
        rest = &rest[at + 1..];
    }
    names
}

fn env_name_like(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') && text.contains('_')
}

fn shield_secrets(proxy: &crate::key_proxy::KeyProxy, cmd: &mut Command, block: &mut serde_yaml::Mapping, origins: &[String]) {
    if let Some(key) = block.get_mut("apiKey") {
        if let Some(text) = key.as_str().map(str::to_string) {
            if let Some(command) = text.strip_prefix('!') {
                for name in env_names_in(command) {
                    proxy.shield_var(cmd, &name, origins);
                }
            } else if env_name_like(&text) {
                proxy.shield_var(cmd, &text, origins);
            } else if text.len() >= 4 {
                *key = serde_yaml::Value::String(proxy.place("apiKey", "", &text, origins));
            }
        }
    }
    if let Some(headers) = block.get_mut("headers").and_then(serde_yaml::Value::as_mapping_mut) {
        for (_, value) in headers.iter_mut() {
            let Some(text) = value.as_str().map(str::to_string) else { continue };
            if let Some(command) = text.strip_prefix('!') {
                for name in env_names_in(command) {
                    proxy.shield_var(cmd, &name, origins);
                }
            } else if text.len() >= 8 {
                *value = serde_yaml::Value::String(proxy.place("header", "", &text, origins));
            }
        }
    }
}

fn shield_provider(proxy: &crate::key_proxy::KeyProxy, cmd: &mut Command, config: &mut serde_yaml::Value, provider: &str) -> bool {
    use serde_yaml::{Mapping, Value};
    let Some(root) = config.as_mapping_mut() else {
        return false;
    };
    let providers = root.entry(Value::from("providers")).or_insert_with(|| Value::Mapping(Mapping::new()));
    let Some(providers) = providers.as_mapping_mut() else {
        return false;
    };
    let block = providers.entry(Value::from(provider)).or_insert_with(|| Value::Mapping(Mapping::new()));
    let Some(block) = block.as_mapping_mut() else {
        return false;
    };
    let mut urls: Vec<String> = block.get("baseUrl").and_then(Value::as_str).map(String::from).into_iter().collect();
    if let Some(models) = block.get("models").and_then(Value::as_sequence) {
        urls.extend(models.iter().filter_map(|model| model.get("baseUrl").and_then(Value::as_str)).map(String::from));
    }
    if urls.is_empty() {
        let Some(spec) = crate::key_proxy::spec(provider) else {
            return false;
        };
        let shielded = proxy.shield(cmd, &[spec.id]);
        let Some(base) = shielded.bases.get(spec.id) else {
            return false;
        };
        let origins: Vec<String> = crate::key_proxy::origin(base).into_iter().collect();
        let upstream: Vec<String> = proxy.upstream_origin(base).into_iter().collect();
        shield_secrets(proxy, cmd, block, if upstream.is_empty() { &origins } else { &upstream });
        let base = if spec.id == "google" { format!("{base}/v1beta") } else { base.clone() };
        block.insert(Value::from("baseUrl"), Value::String(base));
        return true;
    }
    let origins: Vec<String> = urls
        .iter()
        .filter_map(|url| proxy.upstream_origin(url).or_else(|| crate::key_proxy::origin(url)))
        .collect();
    if origins.is_empty() {
        return false;
    }
    shield_secrets(proxy, cmd, block, &origins);
    if let Some(url) = block.get_mut("baseUrl") {
        if let Some(text) = url
            .as_str()
            .filter(|text| proxy.upstream_origin(text).is_none() && crate::key_proxy::origin(text).is_some())
            .map(str::to_string)
        {
            *url = Value::String(proxy.route(&text));
        }
    }
    if let Some(models) = block.get_mut("models").and_then(Value::as_sequence_mut) {
        for model in models.iter_mut() {
            if let Some(url) = model.get_mut("baseUrl") {
                if let Some(text) = url
                    .as_str()
                    .filter(|text| proxy.upstream_origin(text).is_none() && crate::key_proxy::origin(text).is_some())
                    .map(str::to_string)
                {
                    *url = Value::String(proxy.route(&text));
                }
            }
        }
    }
    true
}

fn resolve_model(model: &str, models_yml: Option<&str>) -> String {
    if model.contains('/') {
        return model.to_string();
    }
    let Some(config) = models_yml.and_then(|text| serde_yaml::from_str::<serde_yaml::Value>(text).ok()) else {
        return model.to_string();
    };
    let Some(providers) = config.get("providers").and_then(serde_yaml::Value::as_mapping) else {
        return model.to_string();
    };
    let candidates: Vec<(String, String)> = providers
        .iter()
        .filter_map(|(name, provider)| Some((name.as_str()?, provider.get("models")?.as_sequence()?)))
        .flat_map(|(name, models)| {
            models
                .iter()
                .filter_map(|m| m.get("id").and_then(serde_yaml::Value::as_str))
                .map(move |id| (name.to_string(), id.to_string()))
        })
        .collect();
    let wanted = model.to_ascii_lowercase();
    candidates
        .iter()
        .find(|(_, id)| id.to_ascii_lowercase() == wanted)
        .or_else(|| candidates.iter().find(|(_, id)| id.to_ascii_lowercase().starts_with(&wanted)))
        .map(|(provider, id)| format!("{provider}/{id}"))
        .unwrap_or_else(|| model.to_string())
}

fn omp_tools(allowed: &str) -> String {
    allowed
        .split(',')
        .map(str::trim)
        .filter(|tool| !tool.is_empty())
        .map(|tool| match tool {
            "Read" => "read",
            "Glob" => "glob",
            "Grep" => "grep",
            "Bash" => "bash",
            "Edit" | "MultiEdit" => "edit",
            "Write" => "write",
            "WebSearch" => "web_search",
            other => other,
        })
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join(",")
}

fn summarize_input(tool: &str, args: &Value) -> String {
    let field = |name: &str| args.get(name).and_then(Value::as_str);
    let text = match tool {
        "bash" => field("command"),
        "read" | "write" | "edit" | "ast_edit" => field("path").or_else(|| field("file_path")),
        "grep" | "glob" | "find" | "ast_grep" => field("pattern").or_else(|| field("query")),
        "task" => field("description"),
        _ => None,
    };
    text.unwrap_or_default().to_string()
}

fn message_text(message: &Value) -> String {
    message
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn message_thinking(message: &Value) -> String {
    message
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|b| b.get("type").and_then(Value::as_str) == Some("thinking"))
                .filter_map(|b| {
                    b.get("thinking")
                        .or_else(|| b.get("text"))
                        .or_else(|| b.get("summary"))
                        .and_then(Value::as_str)
                })
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

#[derive(Default)]
struct Totals {
    usage: Usage,
    cost_usd: f64,
    calls: usize,
}

impl Totals {
    fn add(&mut self, usage: &Value) {
        let n = |k: &str| usage.get(k).and_then(Value::as_u64).unwrap_or(0);
        let cache_write = usage.get("cacheWrite").and_then(Value::as_u64);
        self.usage.cache_write_input_tokens = if self.calls == 0 {
            cache_write
        } else {
            self.usage.cache_write_input_tokens.zip(cache_write).map(|(total, call)| total + call)
        };
        let cache_usage_measured = usage.get("input").and_then(Value::as_u64).is_some()
            && usage.get("cacheRead").and_then(Value::as_u64).is_some();
        self.usage.cache_usage_measured = if self.calls == 0 {
            cache_usage_measured
        } else {
            self.usage.cache_usage_measured && cache_usage_measured
        };
        self.usage.input_tokens += n("input") + n("cacheWrite");
        self.usage.cached_input_tokens += n("cacheRead");
        self.usage.output_tokens += n("output");
        self.usage.context_tokens = n("input") + n("cacheRead") + n("cacheWrite") + n("output");
        self.cost_usd += usage.pointer("/cost/total").and_then(Value::as_f64).unwrap_or(0.0);
        self.calls += 1;
    }
}

pub async fn run(opts: CliOptions<'_>) -> Result<CliResult> {
    if crate::cli::compaction_run("omp", &opts) {
        let sid = opts.session_id.unwrap_or_default();
        return compact(&opts, sid).await;
    }
    let needs_rpc = !opts.lean || expects_world_mcp(opts.mcp_config_json.as_deref());
    if needs_rpc && opts.rewind_to.is_none() {
        return run_steerable(&opts, opts.steer.take()).await;
    }
    let (Some(head), Some(sid), true) = (opts.rewind_to, opts.session_id, opts.resume) else {
        return run_print(opts).await;
    };
    let rewound = rewind(&opts, sid, head).await?;
    info!(from = sid, to = %rewound, "Rewound omp session");
    let rewound_opts = CliOptions {
        session_id: Some(&rewound),
        resume: true,
        fork: false,
        rewind_to: None,
        approval: Default::default(),
        ..opts
    };
    if expects_world_mcp(rewound_opts.mcp_config_json.as_deref()) {
        run_steerable(&rewound_opts, rewound_opts.steer.take()).await
    } else {
        run_print(rewound_opts).await
    }
}

struct RpcProbe {
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    lines: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    stderr: std::sync::Arc<std::sync::Mutex<String>>,
    _run_dir: RunDir,
}

impl RpcProbe {
    async fn open(opts: &CliOptions<'_>, sid: &str) -> Result<Self> {
        let sessions = state_dir().join("sessions");
        let mut run_dir = prepare_run_dir(opts).await?;
        let mut cmd = job_command("omp");
        cmd.kill_on_drop(true);
        cmd.current_dir(opts.working_dir);
        configure_child_environment(&mut cmd, &opts.child_environment())?;
        opts.sign_commits(&mut cmd);
        cmd.env_remove("OMP_PROFILE").env_remove("PI_PROFILE");
        cmd.env("PI_CODING_AGENT_DIR", &run_dir.0);
        share_stencil(&mut cmd, false).await;
        cmd.args(["--mode", "rpc", "--no-title", "--no-tools", "--no-skills", "--no-rules", "--no-extensions", "--no-lsp"]);
        cmd.arg("--session-dir").arg(&sessions);
        let model = if opts.model.is_empty() {
            String::new()
        } else {
            let models_yml = tokio::fs::read_to_string(run_dir.0.join("models.yml")).await.ok();
            resolve_model(opts.model, models_yml.as_deref())
        };
        let hidden_paths = if let Some(broker) = crate::vertex_broker::acquire().await? {
            apply_vertex_broker(&mut cmd, &mut run_dir, broker).await?
        } else {
            if !model.is_empty() {
                shield_models(&mut cmd, &run_dir.0, &model).await?;
            }
            Vec::new()
        };
        if !model.is_empty() {
            cmd.arg("--model").arg(&model);
        }
        cmd.arg("--resume").arg(sid);
        cmd = sandbox_command(opts, cmd, &mut run_dir, &sessions, hidden_paths)?;
        cmd.stdin(std::process::Stdio::piped());
        cmd.stdout(std::process::Stdio::piped());
        cmd.stderr(std::process::Stdio::piped());
        let mut child = crate::cli::spawn_in_job(&mut cmd).context("Failed to spawn omp in rpc mode")?;
        announce_omp_spawn(opts.event_tx.as_ref(), &child)?;
        let stderr = stderr_tail(child.stderr.take(), opts.redactor());
        let stdin = child.stdin.take().context("omp stdin missing")?;
        let lines = BufReader::new(child.stdout.take().context("omp stdout missing")?).lines();
        Ok(Self { child, stdin, lines, stderr, _run_dir: run_dir })
    }

    async fn ask(&mut self, id: &'static str, mut frame: Value) -> Result<Value> {
        frame["id"] = Value::from(id);
        self.stdin.write_all(format!("{frame}\n").as_bytes()).await?;
        self.stdin.flush().await?;
        while let Some(line) = self.lines.next_line().await? {
            let Ok(frame) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if frame.get("type").and_then(Value::as_str) != Some("response") || frame.get("id").and_then(Value::as_str) != Some(id) {
                continue;
            }
            if frame.get("success").and_then(Value::as_bool) != Some(true) {
                anyhow::bail!("omp {id} failed: {}", frame.get("error").cloned().unwrap_or_default());
            }
            return Ok(frame.get("data").cloned().unwrap_or_default());
        }
        anyhow::bail!("omp closed before answering {id}")
    }

    fn stderr(&self) -> String {
        self.stderr.lock().unwrap().trim().to_string()
    }

    async fn close(mut self) {
        let _ = self.child.kill().await;
    }
}

fn stats_usage(stats: &Value) -> (Usage, f64) {
    let tokens = stats.get("tokens").cloned().unwrap_or_default();
    let n = |k: &str| tokens.get(k).and_then(Value::as_u64).unwrap_or(0);
    let usage = Usage {
        input_tokens: n("input") + n("cacheWrite"),
        cached_input_tokens: n("cacheRead"),
        cache_usage_measured: tokens.get("input").and_then(Value::as_u64).is_some()
            && tokens.get("cacheRead").and_then(Value::as_u64).is_some(),
        cache_write_input_tokens: tokens.get("cacheWrite").and_then(Value::as_u64),
        output_tokens: n("output"),
        context_tokens: stats.pointer("/contextUsage/tokens").and_then(Value::as_u64).unwrap_or(0),
    };
    (usage, stats.get("cost").and_then(Value::as_f64).unwrap_or(0.0))
}

fn usage_since(after: Usage, before: Usage) -> Usage {
    let input_tokens = after.input_tokens.saturating_sub(before.input_tokens);
    let cache_write_input_tokens = match (after.cache_write_input_tokens, before.cache_write_input_tokens) {
        (Some(after), Some(before)) => Some(after.saturating_sub(before)),
        (Some(after), None) if before.input_tokens == 0 => Some(after),
        _ => None,
    }
    .filter(|tokens| *tokens <= input_tokens);
    Usage {
        input_tokens,
        cached_input_tokens: after.cached_input_tokens.saturating_sub(before.cached_input_tokens),
        cache_usage_measured: after.cache_usage_measured && before.cache_usage_measured,
        cache_write_input_tokens,
        output_tokens: after.output_tokens.saturating_sub(before.output_tokens),
        context_tokens: after.context_tokens,
    }
}

fn compact_request() -> Value {
    serde_json::json!({ "type": "compact", "customInstructions": crate::cli::COMPACT_INSTRUCTIONS })
}

fn compaction_sizes(compacted: &Value, before: Option<u64>, after: Option<u64>) -> CompactionStats {
    if compacted.is_null() {
        return CompactionStats::default();
    }
    let summary = compacted.get("summary").and_then(Value::as_str).map(str::len);
    CompactionStats {
        pre_tokens: compacted.get("tokensBefore").and_then(Value::as_u64).or(before).filter(|tokens| *tokens > 0),
        post_tokens: after.filter(|tokens| *tokens > 0),
        summary_tokens: summary.map(|bytes| loka_shared::context::estimated_tokens(0, bytes as i64) as u64),
        ..Default::default()
    }
}

async fn compact(opts: &CliOptions<'_>, sid: &str) -> Result<CliResult> {
    let started = std::time::Instant::now();
    let mut probe = RpcProbe::open(opts, sid).await?;
    let result = tokio::time::timeout(std::time::Duration::from_secs(600), async {
        let (before, cost_before) = stats_usage(&probe.ask("before", serde_json::json!({ "type": "get_session_stats" })).await?);
        let compacted = match probe.ask("compact", compact_request()).await {
            Ok(compacted) => compacted,
            Err(error) if error.to_string().contains("Nothing to compact") => Value::Null,
            Err(error) => return Err(error),
        };
        let (after, cost_after) = stats_usage(&probe.ask("after", serde_json::json!({ "type": "get_session_stats" })).await?);
        let state = probe.ask("state", serde_json::json!({ "type": "get_state" })).await?;
        let session = state.get("sessionId").and_then(Value::as_str).unwrap_or(sid).to_string();
        let sizes = compaction_sizes(&compacted, Some(before.context_tokens), Some(after.context_tokens));
        crate::cli::note_compaction(|stats| *stats = sizes);
        info!(
            from = sid,
            to = %session,
            tokens_before = ?sizes.pre_tokens,
            tokens_after = ?sizes.post_tokens,
            ms = started.elapsed().as_millis() as u64,
            "Compacted omp session"
        );
        Ok::<_, anyhow::Error>(CliResult {
            output: "compacted".to_string(),
            session_id: Some(session),
            cost_usd: (cost_after - cost_before).max(0.0),
            exit_code: 0,
            usage: usage_since(after, before),
            checkpoint: None,
        })
    })
    .await;
    let stderr = probe.stderr();
    probe.close().await;
    match result {
        Ok(Ok(result)) => Ok(result),
        Ok(Err(e)) if stderr.is_empty() || opts.sensitive || opts.omp_models.is_some() || !(opts.environment.is_empty() && opts.provider_keys.is_empty()) => Err(e),
        Ok(Err(e)) => Err(e.context(stderr)),
        Err(_) => anyhow::bail!("omp compaction timed out"),
    }
}

async fn rewind(opts: &CliOptions<'_>, sid: &str, drop_head: &str) -> Result<String> {
    let mut probe = RpcProbe::open(opts, sid).await?;
    let result = tokio::time::timeout(std::time::Duration::from_secs(90), async {
        let messages = probe.ask("messages", serde_json::json!({ "type": "get_branch_messages" })).await?;
        let head: String = drop_head.trim().chars().take(200).collect();
        let entry = messages
            .get("messages")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|m| m.get("text").and_then(Value::as_str).is_some_and(|t| t.contains(&head)))
            .filter_map(|m| m.get("entryId").and_then(Value::as_str))
            .next_back()
            .map(String::from)
            .context("could not find the rewound turn in the omp session")?;
        let branched = probe.ask("branch", serde_json::json!({ "type": "branch", "entryId": entry })).await?;
        if branched.get("cancelled").and_then(Value::as_bool) == Some(true) {
            anyhow::bail!("omp cancelled the branch");
        }
        let state = probe.ask("state", serde_json::json!({ "type": "get_state" })).await?;
        state
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|id| *id != sid)
            .map(String::from)
            .context("omp did not switch to a branched session")
    })
    .await;
    let stderr = probe.stderr();
    probe.close().await;
    match result {
        Ok(Ok(id)) => Ok(id),
        Ok(Err(e)) => Err(e.context(stderr)),
        Err(_) => anyhow::bail!("omp rewind timed out"),
    }
}

fn sandbox_spec(opts: &CliOptions<'_>, run_dir: &Path, sessions: &Path, hidden: Vec<PathBuf>) -> crate::sandbox_wrap::Spec {
    let omp_home = home().join(".omp");
    let state: Vec<PathBuf> = vec![run_dir.to_path_buf(), sessions.to_path_buf(), omp_home.join("logs"), omp_home.join("run")];
    for dir in &state[2..] {
        let _ = std::fs::create_dir_all(dir);
    }
    crate::sandbox_wrap::Spec {
        working_dir: opts.working_dir.to_path_buf(),
        read_only: opts.approval == crate::cli::Approval::ReadOnly,
        readable: opts.image_paths.iter().chain(&opts.readable_files).cloned().collect(),
        hidden,
        hide_github_logins: true,
        state,
        ..Default::default()
    }
}

fn sandbox_command(
    opts: &CliOptions<'_>,
    cmd: Command,
    run_dir: &mut RunDir,
    sessions: &Path,
    hidden: Vec<PathBuf>,
) -> Result<Command> {
    if opts.lean {
        return Ok(cmd);
    }
    let (cmd, temp) = crate::sandbox_wrap::wrap("omp", cmd, &sandbox_spec(opts, &run_dir.0, sessions, hidden), &opts.environment)?;
    run_dir.1 = temp;
    Ok(cmd)
}

pub(crate) async fn build_command(opts: &CliOptions<'_>, rpc: bool) -> Result<(Command, RunDir, String)> {
    build_command_in(opts, rpc, state_dir().join("sessions")).await
}

async fn apply_vertex_broker(
    cmd: &mut Command,
    run_dir: &mut RunDir,
    broker: std::sync::Arc<crate::vertex_broker::VertexBroker>,
) -> Result<Vec<PathBuf>> {
    for var in [
        "GOOGLE_APPLICATION_CREDENTIALS",
        "CLOUDSDK_CONFIG",
        "CLOUDSDK_AUTH_ACCESS_TOKEN",
        "GOOGLE_CLOUD_ACCESS_TOKEN",
        "GOOGLE_CLOUD_API_KEY",
    ] {
        cmd.env_remove(var);
    }
    let mut text = None;
    for name in MODEL_CONFIG {
        let path = run_dir.0.join(name);
        if let Ok(found) = tokio::fs::read_to_string(&path).await {
            text.get_or_insert(found);
            let _ = tokio::fs::remove_file(&path).await;
        }
    }
    let projected = broker.project_models_yml(text.as_deref().unwrap_or_default())?;
    let path = run_dir.0.join("models.yml");
    write_private(&path, projected.as_bytes()).await?;
    give_to_job_user(&path)?;
    let hidden_paths = broker.hidden_paths();
    run_dir.2 = Some(broker);
    Ok(hidden_paths)
}

async fn build_command_in(opts: &CliOptions<'_>, rpc: bool, sessions: PathBuf) -> Result<(Command, RunDir, String)> {
    build_command_with_program("omp", opts, rpc, sessions).await
}

async fn build_command_with_program(program: &str, opts: &CliOptions<'_>, rpc: bool, sessions: PathBuf) -> Result<(Command, RunDir, String)> {
    tokio::fs::create_dir_all(&sessions)
        .await
        .with_context(|| format!("Failed to create omp session dir {}", sessions.display()))?;
    let mut run_dir = prepare_run_dir(opts).await?;
    let vertex_broker = crate::vertex_broker::acquire().await?;

    let mut cmd = job_command(program);
    cmd.kill_on_drop(true);
    cmd.current_dir(opts.working_dir);
    configure_child_environment(&mut cmd, &opts.child_environment())?;
    opts.sign_commits(&mut cmd);
    cmd.env_remove("OMP_PROFILE").env_remove("PI_PROFILE");
    cmd.env("PI_CODING_AGENT_DIR", &run_dir.0);
    share_stencil(&mut cmd, false).await;
    if rpc {
        cmd.args(["--mode", "rpc", "--auto-approve", "--no-title"]);
    } else {
        cmd.args(["--print", "--mode", "json", "--auto-approve", "--no-title"]);
    }
    cmd.arg("--session-dir").arg(&sessions);
    let initial_models_yml = tokio::fs::read_to_string(run_dir.0.join("models.yml")).await.ok();
    let model = if opts.model.is_empty() {
        String::new()
    } else {
        resolve_model(opts.model, initial_models_yml.as_deref())
    };
    let hidden_paths = if let Some(broker) = vertex_broker {
        apply_vertex_broker(&mut cmd, &mut run_dir, broker).await?
    } else {
        shield_models(&mut cmd, &run_dir.0, &model).await?;
        Vec::new()
    };
    let active_models_yml = tokio::fs::read_to_string(run_dir.0.join("models.yml")).await.ok();
    if !model.is_empty() {
        cmd.arg("--model").arg(&model);
    }
    if let Some(sid) = opts.session_id.filter(|_| opts.resume) {
        cmd.arg(if opts.fork { "--fork" } else { "--resume" }).arg(sid);
    }
    if let Some(level) = clamp_omp_effort(&model, active_models_yml.as_deref(), opts.effort) {
        cmd.arg("--thinking").arg(level);
    }
    let system_path = run_dir.0.join("system.md");
    if opts.lean {
        cmd.arg(if opts.mcp_config_json.is_some() { "--tools=" } else { "--no-tools" });
        cmd.args(["--no-skills", "--no-rules", "--no-extensions", "--no-lsp"]);
        if let Some(system) = opts.system_prompt {
            write_private(&system_path, system.as_bytes()).await?;
            cmd.arg("--system-prompt").arg(&system_path);
        }
    } else {
        if crate::key_proxy::scoped_active() {
            cmd.arg("--no-extensions");
        }
        let mut system = AGENT_PREAMBLE.to_string();
        if let Some(extra) = opts.system_prompt {
            system.push_str("\n\n");
            system.push_str(extra);
        }
        write_private(&system_path, system.as_bytes()).await?;
        cmd.arg("--append-system-prompt").arg(&system_path);
        if let Some(tools) = opts.allowed_tools.map(omp_tools).filter(|t| !t.is_empty()) {
            cmd.arg("--tools").arg(tools);
        }
    }
    if !rpc {
        for image in &opts.image_paths {
            cmd.arg(format!("@{}", image.display()));
        }
    }
    cmd = sandbox_command(opts, cmd, &mut run_dir, &sessions, hidden_paths)?;

    cmd.stdin(std::process::Stdio::piped());
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    Ok((cmd, run_dir, model))
}

#[derive(Default)]
struct Reader {
    session_id: Option<String>,
    unsaved: Option<String>,
    output: String,
    outputs: Vec<String>,
    totals: Totals,
    error_message: Option<String>,
    stalls: usize,
    stalled_out: Option<String>,
    tools: Option<crate::cli::OpenTools>,
    tool_timings: crate::cli::ToolTimings,
    streamed_thinking: bool,
    streamed_text: bool,
}

impl Reader {
    fn feed(&mut self, json: &Value, events: Option<&crate::cli::EventSender>) {
        let send = |event: StreamEvent| {
            if let Some(tx) = events {
                let _ = tx.send(event);
            }
        };
        match json.get("type").and_then(Value::as_str).unwrap_or("") {
            "session" => {
                if let Some(sid) = json.get("id").and_then(Value::as_str) {
                    self.named(sid);
                }
            }
            "message_update" => {
                let Some(ev) = json.get("assistantMessageEvent") else {
                    return;
                };
                match ev.get("type").and_then(Value::as_str).unwrap_or("") {
                    "thinking_delta" => {
                        if let Some(delta) = ev.get("delta").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                            self.streamed_thinking = true;
                            send(StreamEvent::Thinking {
                                text: delta.to_string(),
                                done: false,
                            });
                        }
                    }
                    "thinking_end" if self.streamed_thinking => {
                        send(StreamEvent::Thinking {
                            text: String::new(),
                            done: true,
                        });
                    }
                    "text_delta" => {
                        if let Some(delta) = ev.get("delta").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                            self.streamed_text = true;
                            send(StreamEvent::TextDelta {
                                text: delta.to_string(),
                                done: false,
                            });
                        }
                    }
                    "text_end" if self.streamed_text => {
                        send(StreamEvent::TextDelta {
                            text: String::new(),
                            done: true,
                        });
                    }
                    _ => {}
                }
            }
            "message_end" => {
                let message = &json["message"];
                if message.get("role").and_then(Value::as_str) != Some("assistant") {
                    return;
                }
                if let Some(sid) = self.unsaved.take() {
                    self.session_id = Some(sid.clone());
                    send(StreamEvent::SessionStarted { session_id: sid });
                }
                if let Some(usage) = message.get("usage") {
                    self.totals.add(usage);
                    send(StreamEvent::Usage(self.totals.usage));
                }
                if message.get("stopReason").and_then(Value::as_str) == Some("error") {
                    let error = message
                        .get("errorMessage")
                        .and_then(Value::as_str)
                        .unwrap_or("omp model call failed")
                        .to_string();
                    send(StreamEvent::Error(error.clone()));
                    self.error_message = Some(error);
                    self.streamed_thinking = false;
                    self.streamed_text = false;
                    return;
                }
                if !self.streamed_thinking {
                    let thinking = message_thinking(message);
                    if !thinking.is_empty() {
                        send(StreamEvent::Thinking {
                            text: thinking,
                            done: true,
                        });
                    }
                }
                let has_tool_call = message
                    .get("content")
                    .and_then(Value::as_array)
                    .is_some_and(|blocks| blocks.iter().any(|b| b.get("type").and_then(Value::as_str) == Some("toolCall")));
                let text = message_text(message);
                if !text.is_empty() {
                    if !self.streamed_text {
                        if has_tool_call {
                            send(StreamEvent::Submessage {
                                text: text.clone(),
                                done: true,
                            });
                        } else {
                            send(StreamEvent::TextDelta {
                                text: text.clone(),
                                done: true,
                            });
                        }
                    }
                    send(StreamEvent::AssistantText(text.clone()));
                    self.output = text;
                    self.error_message = None;
                    self.stalls = 0;
                }
                self.streamed_thinking = false;
                self.streamed_text = false;
            }
            "auto_retry_start" => {
                let stalled = json.get("errorMessage").and_then(Value::as_str).is_some_and(loka_shared::cli_errors::is_stream_stall);
                self.stalls = if stalled { self.stalls + 1 } else { 0 };
            }
            "tool_execution_start" => {
                let tool = json.get("toolName").and_then(Value::as_str).unwrap_or("tool");
                if let (Some(tools), Some(id)) = (self.tools.as_mut(), json.get("toolCallId").and_then(Value::as_str)) {
                    tools.start(id);
                }
                if let Some(id) = json.get("toolCallId").and_then(Value::as_str) {
                    self.tool_timings.start(id, tool);
                }
                send(StreamEvent::ToolUse {
                    tool: tool.to_string(),
                    input_summary: summarize_input(tool, &json["args"]),
                });
            }
            "tool_execution_end" => {
                let tool = json.get("toolName").and_then(Value::as_str).unwrap_or("tool");
                if let (Some(tools), Some(id)) = (self.tools.as_mut(), json.get("toolCallId").and_then(Value::as_str)) {
                    tools.finish(id);
                }
                send(StreamEvent::ToolResult {
                    tool: tool.to_string(),
                    output: summarize_tool_output(&json["result"]),
                });
                if let Some(timing) = json
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .and_then(|id| self.tool_timings.finish(id))
                {
                    send(timing);
                }
            }
            _ => {}
        }
    }

    fn give_up_on_stalls(&mut self, limit: usize) -> bool {
        if limit == 0 || self.stalls < limit || self.stalled_out.is_some() {
            return false;
        }
        let error = self.error_message.as_deref().unwrap_or("Provider stream stalled while waiting for the next event");
        self.stalled_out = Some(format!(
            "{error}. The model stalled {} times in a row on the same request, so Loka stopped retrying.",
            self.stalls
        ));
        true
    }

    fn mark_stalled_after_compaction_failed(&mut self, reason: &str) {
        let error = self.error_message.as_deref().unwrap_or("Provider stream stalled while waiting for the next event");
        self.stalled_out = Some(format!(
            "{error}. Context compaction could not recover the stalled session ({reason})."
        ));
    }

    fn named(&mut self, sid: &str) {
        if self.session_id.is_none() {
            self.unsaved = Some(sid.to_string());
        }
    }

    fn settle(&mut self) {
        let text = std::mem::take(&mut self.output);
        if !text.trim().is_empty() {
            self.outputs.push(text);
        }
        if let Some(tools) = self.tools.as_mut() {
            tools.clear();
        }
        self.tool_timings.clear();
    }
}

fn frame(kind: &str, id: &str, message: Option<&str>) -> String {
    let mut value = serde_json::json!({ "type": kind, "id": id });
    if let Some(message) = message {
        value["message"] = Value::from(message);
    }
    format!("{value}\n")
}

async fn image_contents(paths: &[PathBuf]) -> Result<Vec<Value>> {
    use base64::Engine;
    let mut images = Vec::with_capacity(paths.len());
    for path in paths {
        let bytes = tokio::fs::read(path)
            .await
            .with_context(|| format!("Failed to read image {}", path.display()))?;
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let mime = match ext.as_str() {
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            _ => "image/png",
        };
        images.push(serde_json::json!({
            "type": "image",
            "data": base64::engine::general_purpose::STANDARD.encode(bytes),
            "mimeType": mime,
        }));
    }
    Ok(images)
}

fn prompt_frame(id: &str, message: &str, images: Vec<Value>) -> String {
    let mut value = serde_json::json!({ "type": "prompt", "id": id, "message": message });
    if !images.is_empty() {
        value["images"] = Value::Array(images);
    }
    format!("{value}\n")
}

fn prompt_steer_frame(id: &str, message: &str) -> String {
    let value = serde_json::json!({
        "type": "prompt",
        "id": id,
        "message": message,
        "streamingBehavior": "steer",
    });
    format!("{value}\n")
}

fn rpc_error_text(json: &Value) -> String {
    match json.get("error") {
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

fn is_already_processing(error: &str) -> bool {
    error.contains("Agent is already processing")
}

fn stop_waiting_note(waited: std::time::Duration) -> String {
    format!(
        "Background command(s) have been running for {} minutes. Stop waiting on them, summarize what finished and what is still running, and finish your reply now.",
        waited.as_secs() / 60
    )
}

fn track_async_details(details: Option<&Value>, active: &mut std::collections::BTreeSet<String>) -> bool {
    let Some(async_info) = details.and_then(|d| d.get("async")) else {
        return false;
    };
    let Some(job_id) = async_info.get("jobId").and_then(Value::as_str) else {
        return false;
    };
    match async_info.get("state").and_then(Value::as_str) {
        Some("running") => active.insert(job_id.to_string()),
        Some("completed" | "failed" | "aborted" | "cancelled") => {
            active.remove(job_id);
            false
        }
        _ => false,
    }
}

fn track_bg_jobs(json: &Value, active: &mut std::collections::BTreeSet<String>) -> bool {
    match json.get("type").and_then(Value::as_str).unwrap_or("") {
        "tool_execution_end" => track_async_details(json.pointer("/result/details"), active),
        "message_end" => {
            let Some(message) = json.get("message") else {
                return false;
            };
            match message.get("role").and_then(Value::as_str) {
                Some("toolResult") => track_async_details(message.get("details"), active),
                Some("custom") if message.get("customType").and_then(Value::as_str) == Some("async-result") => {
                    if let Some(jobs) = message.pointer("/details/jobs").and_then(Value::as_array) {
                        for job in jobs {
                            if let Some(job_id) = job.get("jobId").and_then(Value::as_str) {
                                active.remove(job_id);
                            }
                        }
                    }
                    false
                }
                _ => false,
            }
        }
        _ => false,
    }
}

struct Turn {
    reader: Reader,
    failure: Option<String>,
    ended: bool,
    first_output_ms: Option<u64>,
}

const STALL_COMPACT_CONTINUE: &str = "Context was compacted after a provider stream stall. Continue from where you stopped without repeating completed side effects.";

fn should_compact_on_stall(
    stalls: usize,
    stall_limit: usize,
    compactions_done: usize,
    context_tokens: u64,
    compact_budget: i64,
    resumed: bool,
) -> bool {
    if stall_limit == 0 || compactions_done > 0 || stalls == 0 {
        return false;
    }
    if compact_budget > 0 && context_tokens >= compact_budget as u64 {
        return true;
    }
    resumed && stalls >= stall_limit.saturating_sub(1).max(1)
}

async fn drive<W, R>(
    stdin: &mut W,
    lines: &mut tokio::io::Lines<R>,
    opts: &CliOptions<'_>,
    steer: &mut Option<crate::cli::SteerReceiver>,
    sent: &mut usize,
    started: std::time::Instant,
    unsaved: Option<String>,
) -> Result<Turn>
where
    W: tokio::io::AsyncWrite + Unpin,
    R: tokio::io::AsyncBufRead + Unpin,
{
    let stall_limit = crate::cli::stream_stall_limit();
    let compact_budget = loka_shared::context_budget::budget("omp", opts.model);
    let interrupt_after = crate::cli::steer_interrupt_after();
    let hang_after = crate::cli::tool_hang_after();
    let background_cap = crate::cli::background_wait_cap();
    let mut watchdog = tokio::time::interval(std::time::Duration::from_secs(15));
    watchdog.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut reader = Reader { tools: Some(crate::cli::OpenTools::new()), unsaved, ..Default::default() };
    let mut failure: Option<String> = None;
    let mut ended = false;
    let mut first_output_ms: Option<u64> = None;
    let mut open = 1usize;
    let mut streaming = false;
    let mut waiting_for_settle = false;
    let mut saw_session_settled_field = false;
    let mut active_bg_jobs = std::collections::BTreeSet::new();
    let mut bg_wait_since: Option<std::time::Instant> = None;
    let mut bg_wait_stopped = false;
    let mut pending_abort_id: Option<String> = None;
    let mut pending_interrupts: Vec<String> = Vec::new();
    let mut pending_stall_abort_id: Option<String> = None;
    let mut pending_stall_compact_id: Option<String> = None;
    let mut stall_compactions = 0usize;
    let mut stall_compact_started = started;
    let mut had_assistant_progress = false;
    let mut last_prompt: Option<String> = Some(opts.prompt.to_string());
    loop {
        tokio::select! {
            line = lines.next_line() => {
                let Some(line) = line? else {
                    ended = true;
                    break;
                };
                let Ok(json) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                match json.get("type").and_then(Value::as_str).unwrap_or("") {
                    "response" if json.get("id").and_then(Value::as_str) == Some("state") => {
                        if let Some(sid) = json.pointer("/data/sessionId").and_then(Value::as_str) {
                            reader.named(sid);
                        }
                    }
                    "response"
                        if pending_abort_id.is_some()
                            && json.get("id").and_then(Value::as_str) == pending_abort_id.as_deref() =>
                    {
                        pending_abort_id = None;
                        streaming = false;
                        if !pending_interrupts.is_empty() {
                            let combined = std::mem::take(&mut pending_interrupts).join("\n\n");
                            let id = format!("prompt-{sent}");
                            *sent += 1;
                            stdin.write_all(prompt_steer_frame(&id, &combined).as_bytes()).await?;
                            stdin.flush().await?;
                            open += 1;
                            last_prompt = Some(combined);
                        } else {
                            let bg_pending = background_cap.is_some()
                                && !bg_wait_stopped
                                && (waiting_for_settle || !active_bg_jobs.is_empty());
                            if open == 0 && !bg_pending {
                                break;
                            }
                        }
                    }
                    "response"
                        if pending_stall_abort_id.is_some()
                            && json.get("id").and_then(Value::as_str) == pending_stall_abort_id.as_deref() =>
                    {
                        pending_stall_abort_id = None;
                        let compact_id = format!("compact-stall-{sent}");
                        *sent += 1;
                        pending_stall_compact_id = Some(compact_id.clone());
                        let mut request = compact_request();
                        request["id"] = Value::from(compact_id);
                        stall_compact_started = std::time::Instant::now();
                        stdin.write_all(format!("{request}\n").as_bytes()).await?;
                        stdin.flush().await?;
                    }
                    "response"
                        if pending_stall_compact_id.is_some()
                            && json.get("id").and_then(Value::as_str) == pending_stall_compact_id.as_deref() =>
                    {
                        pending_stall_compact_id = None;
                        let compacted = json.get("success").and_then(Value::as_bool) == Some(true);
                        crate::cli::note_compaction(|stats| {
                            *stats = CompactionStats {
                                duration_ms: stall_compact_started.elapsed().as_millis() as u64,
                                failed: !compacted,
                                ..compaction_sizes(json.get("data").unwrap_or(&Value::Null), None, None)
                            }
                        });
                        if compacted {
                            reader.stalls = 0;
                            reader.error_message = None;
                            reader.totals.usage.context_tokens = 0;
                            let resume_text = if had_assistant_progress {
                                STALL_COMPACT_CONTINUE.to_string()
                            } else {
                                last_prompt.clone().unwrap_or_else(|| STALL_COMPACT_CONTINUE.to_string())
                            };
                            let id = format!("prompt-{sent}");
                            *sent += 1;
                            stdin.write_all(prompt_steer_frame(&id, &resume_text).as_bytes()).await?;
                            stdin.flush().await?;
                            open += 1;
                            streaming = true;
                            last_prompt = Some(resume_text);
                            info!("Compacted stalled omp session and resumed turn");
                        } else {
                            let reason = rpc_error_text(&json);
                            warn!(%reason, "omp stall compaction failed, stopping for fresh handoff");
                            reader.mark_stalled_after_compaction_failed(&reason);
                            break;
                        }
                    }
                    "response" if json.get("success").and_then(Value::as_bool) == Some(false) => {
                        let error = rpc_error_text(&json);
                        warn!(%error, "omp rejected a command");
                        if json.get("command").and_then(Value::as_str) == Some("prompt") {
                            if is_already_processing(&error) {
                                open = open.saturating_sub(1);
                                if let Some(msg) = last_prompt.take() {
                                    let id = format!("steer-{sent}");
                                    *sent += 1;
                                    stdin.write_all(frame("steer", &id, Some(&msg)).as_bytes()).await?;
                                    stdin.flush().await?;
                                    streaming = true;
                                    continue;
                                }
                            }
                            failure = Some(error);
                            break;
                        }
                    }
                    "agent_start" => {
                        streaming = true;
                        bg_wait_since = None;
                    }
                    "agent_end" => {
                        if json.get("yielded").and_then(Value::as_bool) != Some(false)
                            && json.get("isTerminal").and_then(Value::as_bool) != Some(false)
                        {
                            streaming = false;
                            if waiting_for_settle
                                && !saw_session_settled_field
                                && active_bg_jobs.is_empty()
                                && open == 0
                                && pending_abort_id.is_none()
                                && pending_stall_abort_id.is_none()
                                && pending_stall_compact_id.is_none()
                                && pending_interrupts.is_empty()
                            {
                                waiting_for_settle = false;
                                bg_wait_since = None;
                                reader.settle();
                                let mut next: Vec<String> = Vec::new();
                                if let Some(rx) = steer.as_mut() {
                                    while let Ok(steer) = rx.try_recv() {
                                        next.push(steer.text);
                                        let _ = steer.ack.send(true);
                                    }
                                }
                                if next.is_empty() {
                                    break;
                                }
                                let joined = next.join("\n\n");
                                let id = format!("prompt-{sent}");
                                *sent += 1;
                                stdin.write_all(prompt_steer_frame(&id, &joined).as_bytes()).await?;
                                stdin.flush().await?;
                                open += 1;
                                last_prompt = Some(joined);
                            }
                        }
                    }
                    "session_settled" => {
                        waiting_for_settle = false;
                        active_bg_jobs.clear();
                        bg_wait_since = None;
                        streaming = false;
                        reader.settle();
                        if open == 0
                            && pending_abort_id.is_none()
                            && pending_stall_abort_id.is_none()
                            && pending_stall_compact_id.is_none()
                            && pending_interrupts.is_empty()
                        {
                            let mut next: Vec<String> = Vec::new();
                            if let Some(rx) = steer.as_mut() {
                                while let Ok(steer) = rx.try_recv() {
                                    next.push(steer.text);
                                    let _ = steer.ack.send(true);
                                }
                            }
                            if next.is_empty() {
                                break;
                            }
                            let joined = next.join("\n\n");
                            let id = format!("prompt-{sent}");
                            *sent += 1;
                            stdin.write_all(prompt_steer_frame(&id, &joined).as_bytes()).await?;
                            stdin.flush().await?;
                            open += 1;
                            last_prompt = Some(joined);
                        }
                    }
                    "prompt_result" => {
                        if json.get("status").and_then(Value::as_str) == Some("error") {
                            if let Some(message) = json.pointer("/error/message").and_then(Value::as_str) {
                                if is_already_processing(message)
                                    && (open > 1 || streaming || pending_abort_id.is_some())
                                {
                                    if let Some(msg) = last_prompt.take() {
                                        let id = format!("steer-{sent}");
                                        *sent += 1;
                                        stdin.write_all(frame("steer", &id, Some(&msg)).as_bytes()).await?;
                                        stdin.flush().await?;
                                    }
                                } else {
                                    failure = Some(message.to_string());
                                }
                            }
                        }
                        open = open.saturating_sub(1);
                        if open == 0 {
                            streaming = false;
                        }
                        reader.settle();
                        if let Some(settled) = json.get("sessionSettled").and_then(Value::as_bool) {
                            saw_session_settled_field = true;
                            if settled {
                                waiting_for_settle = false;
                                active_bg_jobs.clear();
                                bg_wait_since = None;
                            } else if background_cap.is_some() && !bg_wait_stopped {
                                waiting_for_settle = true;
                                bg_wait_since.get_or_insert_with(std::time::Instant::now);
                            }
                        } else if !active_bg_jobs.is_empty() && background_cap.is_some() && !bg_wait_stopped {
                            waiting_for_settle = true;
                            bg_wait_since.get_or_insert_with(std::time::Instant::now);
                        }
                        let bg_pending = background_cap.is_some()
                            && !bg_wait_stopped
                            && (waiting_for_settle || !active_bg_jobs.is_empty());
                        if open > 0
                            || pending_abort_id.is_some()
                            || pending_stall_abort_id.is_some()
                            || pending_stall_compact_id.is_some()
                            || !pending_interrupts.is_empty()
                            || bg_pending
                        {
                            continue;
                        }
                        let mut next: Vec<String> = Vec::new();
                        if let Some(rx) = steer.as_mut() {
                            while let Ok(steer) = rx.try_recv() {
                                next.push(steer.text);
                                let _ = steer.ack.send(true);
                            }
                        }
                        if next.is_empty() {
                            break;
                        }
                        let joined = next.join("\n\n");
                        let id = format!("prompt-{sent}");
                        *sent += 1;
                        stdin.write_all(prompt_steer_frame(&id, &joined).as_bytes()).await?;
                        stdin.flush().await?;
                        open += 1;
                        last_prompt = Some(joined);
                    }
                    _ => {
                        if track_bg_jobs(&json, &mut active_bg_jobs) && background_cap.is_some() && !bg_wait_stopped {
                            waiting_for_settle = true;
                        }
                        if json.get("type").and_then(Value::as_str) == Some("tool_execution_start") {
                            had_assistant_progress = true;
                        }
                        reader.feed(&json, opts.event_tx.as_ref());
                        if !reader.output.is_empty() {
                            had_assistant_progress = true;
                            if first_output_ms.is_none() {
                                first_output_ms = Some(started.elapsed().as_millis() as u64);
                            }
                        }
                        if pending_stall_abort_id.is_none() && pending_stall_compact_id.is_none() {
                            if should_compact_on_stall(
                                reader.stalls,
                                stall_limit,
                                stall_compactions,
                                reader.totals.usage.context_tokens,
                                compact_budget,
                                opts.resume,
                            ) {
                                stall_compactions += 1;
                                warn!(
                                    stalls = reader.stalls,
                                    context_tokens = reader.totals.usage.context_tokens,
                                    compact_budget,
                                    resumed = opts.resume,
                                    "omp stream stalled on large or resumed context, aborting retry to compact"
                                );
                                let abort_id = format!("abort-retry-{sent}");
                                *sent += 1;
                                pending_stall_abort_id = Some(abort_id.clone());
                                stdin.write_all(frame("abort_retry", &abort_id, None).as_bytes()).await?;
                                stdin.flush().await?;
                            } else if reader.give_up_on_stalls(stall_limit) {
                                warn!(stalls = reader.stalls, "omp keeps stalling on the same request, giving up");
                                let _ = stdin.write_all(frame("abort_retry", "abort-retry", None).as_bytes()).await;
                                let _ = stdin.flush().await;
                                break;
                            }
                        }
                    }
                }
            }
            Some(next) = async {
                match steer.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                let stuck = reader.tools.as_ref().is_some_and(|t| t.stuck_longer_than(interrupt_after));
                let interrupt = next.interrupt || stuck;
                let written = if interrupt {
                    let text = format!("{}\n\n{}", crate::cli::INTERRUPTED_NOTE, next.text);
                    if open == 0 && !streaming && pending_abort_id.is_none() && !waiting_for_settle && active_bg_jobs.is_empty() {
                        let id = format!("prompt-{sent}");
                        *sent += 1;
                        open += 1;
                        last_prompt = Some(text.clone());
                        stdin.write_all(prompt_steer_frame(&id, &text).as_bytes()).await
                    } else if pending_abort_id.is_some() {
                        pending_interrupts.push(text);
                        Ok(())
                    } else {
                        let abort_id = format!("abort-{sent}");
                        *sent += 1;
                        pending_abort_id = Some(abort_id.clone());
                        pending_interrupts.push(text);
                        stdin.write_all(frame("abort", &abort_id, None).as_bytes()).await
                    }
                } else if pending_abort_id.is_some() {
                    pending_interrupts.push(next.text);
                    Ok(())
                } else if open > 0 || streaming {
                    let id = format!("steer-{sent}");
                    *sent += 1;
                    stdin.write_all(frame("steer", &id, Some(&next.text)).as_bytes()).await
                } else {
                    let id = format!("prompt-{sent}");
                    *sent += 1;
                    open += 1;
                    last_prompt = Some(next.text.clone());
                    stdin.write_all(prompt_steer_frame(&id, &next.text).as_bytes()).await
                };
                let _ = stdin.flush().await;
                let _ = next.ack.send(written.is_ok());
                written?;
                info!(interrupt, "Steered running omp session");
            }
            _ = watchdog.tick() => {
                let age = reader.tools.as_ref().and_then(|t| t.oldest());
                if let (Some(limit), Some(age)) = (hang_after, age) {
                    if age >= limit && (open > 0 || streaming) && pending_abort_id.is_none() {
                        warn!(secs = age.as_secs(), "omp tool call looks stuck, interrupting");
                        if let Some(tools) = reader.tools.as_mut() {
                            tools.clear();
                        }
                        let abort_id = format!("abort-{sent}");
                        *sent += 1;
                        pending_abort_id = Some(abort_id.clone());
                        pending_interrupts.push(crate::cli::hang_notice(age));
                        stdin.write_all(frame("abort", &abort_id, None).as_bytes()).await?;
                        stdin.flush().await?;
                    }
                }
                if let (Some(cap), Some(since)) = (background_cap, bg_wait_since) {
                    if since.elapsed() >= cap && open == 0 && !streaming && pending_abort_id.is_none() && !bg_wait_stopped {
                        warn!(secs = since.elapsed().as_secs(), "omp background job exceeded wait cap, stopping wait");
                        bg_wait_stopped = true;
                        waiting_for_settle = false;
                        active_bg_jobs.clear();
                        bg_wait_since = None;
                        let id = format!("prompt-{sent}");
                        *sent += 1;
                        let note = stop_waiting_note(since.elapsed());
                        open += 1;
                        last_prompt = Some(note.clone());
                        stdin.write_all(prompt_steer_frame(&id, &note).as_bytes()).await?;
                        stdin.flush().await?;
                    }
                }
            }
        }
    }
    if let Some(rx) = steer.as_mut() {
        crate::cli::close_steers(rx);
    }
    reader.settle();
    Ok(Turn { reader, failure, ended, first_output_ms })
}

fn turn_result(turn: Turn, session_id: Option<String>, stderr: &str) -> Result<CliResult> {
    let Turn { reader, failure, .. } = turn;
    if let Some(error) = reader.stalled_out {
        anyhow::bail!("omp model call failed: {error}");
    }
    if reader.outputs.is_empty() {
        if let Some(error) = failure.or(reader.error_message) {
            anyhow::bail!("omp model call failed: {error}");
        }
        anyhow::bail!("omp ended without an answer: {stderr}");
    }
    Ok(CliResult {
        output: reader.outputs.join("\n\n"),
        session_id: reader.session_id.or(session_id),
        cost_usd: reader.totals.cost_usd,
        exit_code: 0,
        usage: reader.totals.usage,
        checkpoint: None,
    })
}

async fn spawn_rpc_once(program: &str, opts: &CliOptions<'_>, sessions: PathBuf, label: &str) -> Result<std::result::Result<WarmOmp, String>> {
    let (mut cmd, run_dir, model) = build_command_with_program(program, opts, true, sessions).await?;
    info!(dir = %opts.working_dir.display(), model = %model, fork = opts.fork, "{label}");
    let mut child = crate::cli::spawn_in_job(&mut cmd)
        .context("Failed to spawn omp CLI. Install it with: bun install -g @oh-my-pi/pi-coding-agent")?;
    let root = announce_omp_spawn(opts.event_tx.as_ref(), &child)?;
    let stderr = stderr_tail(child.stderr.take(), opts.redactor());
    let mut stdin = child.stdin.take().context("omp stdin missing")?;
    let mut lines = BufReader::new(child.stdout.take().context("omp stdout missing")?).lines();
    stdin.write_all(frame("get_state", "state", None).as_bytes()).await?;
    stdin.flush().await?;
    let ready = tokio::time::timeout(std::time::Duration::from_secs(60), async {
        while let Some(line) = lines.next_line().await? {
            let Ok(json) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if json.get("type").and_then(Value::as_str) == Some("response")
                && json.get("id").and_then(Value::as_str) == Some("state")
            {
                let data = json.get("data").cloned().unwrap_or(Value::Null);
                let sid = data.get("sessionId").and_then(Value::as_str).map(String::from);
                return Ok((sid, data));
            }
        }
        anyhow::bail!("omp exited before it was ready")
    })
    .await;
    let (session_id, state_data) = match ready {
        Ok(Ok(found)) => found,
        Ok(Err(error)) => {
            let _ = child.kill().await;
            return Err(error.context(stderr.lock().unwrap().trim().to_string()));
        }
        Err(_) => {
            let _ = child.kill().await;
            anyhow::bail!("omp did not get ready in time");
        }
    };
    if expects_world_mcp(opts.mcp_config_json.as_deref()) {
        if let Err(missing) = state_world_mcp_check(&state_data) {
            let _ = child.kill().await;
            return Ok(Err(missing));
        }
    }
    let saved = opts.resume && !opts.fork && session_id.as_deref().is_some_and(|sid| opts.session_id == Some(sid));
    Ok(Ok(WarmOmp { child, root, stdin, lines, stderr, session_id, saved, sent: 0, _run_dir: run_dir }))
}

async fn spawn_rpc_checked_with_program(program: &str, opts: &CliOptions<'_>, sessions: PathBuf, label: &str) -> Result<WarmOmp> {
    let attempts = if expects_world_mcp(opts.mcp_config_json.as_deref()) { 2 } else { 1 };
    let mut last_missing = String::new();
    for attempt in 0..attempts {
        match spawn_rpc_once(program, opts, sessions.clone(), label).await? {
            Ok(session) => return Ok(session),
            Err(missing) => {
                last_missing = missing;
                if attempt + 1 < attempts {
                    warn!(reason = %last_missing, "omp started without world MCP server, retrying once");
                }
            }
        }
    }
    anyhow::bail!("{last_missing}")
}

async fn run_steerable(opts: &CliOptions<'_>, mut steer: Option<crate::cli::SteerReceiver>) -> Result<CliResult> {
    let mut session = spawn_rpc_checked_with_program("omp", opts, state_dir().join("sessions"), "Invoking omp with steering").await?;
    let images = image_contents(&opts.image_paths).await?;
    session.stdin.write_all(prompt_frame("prompt-0", opts.prompt, images).as_bytes()).await?;
    session.stdin.flush().await?;
    session.sent = 1;
    let unsaved = session.session_id.clone().filter(|_| !session.saved);
    let turn = drive(
        &mut session.stdin,
        &mut session.lines,
        opts,
        &mut steer,
        &mut session.sent,
        std::time::Instant::now(),
        unsaved,
    )
    .await?;
    let stderr = session.stderr_tail();
    let fallback_sid = session.session_id.clone().filter(|_| session.saved);
    drop(session.stdin);
    if tokio::time::timeout(std::time::Duration::from_secs(10), session.child.wait()).await.is_err() {
        let _ = session.child.kill().await;
    }
    turn_result(turn, fallback_sid, &stderr)
}

pub(crate) struct WarmOmp {
    child: tokio::process::Child,
    root: Option<crate::cli::ProcessRoot>,
    stdin: tokio::process::ChildStdin,
    lines: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    stderr: std::sync::Arc<std::sync::Mutex<String>>,
    session_id: Option<String>,
    saved: bool,
    sent: usize,
    _run_dir: RunDir,
}

impl WarmOmp {
    pub(crate) async fn spawn(opts: &CliOptions<'_>) -> Result<Self> {
        spawn_rpc_checked_with_program("omp", opts, state_dir().join("sessions"), "Starting warm omp session").await
    }

    pub(crate) fn root(&self) -> Option<crate::cli::ProcessRoot> {
        self.root.clone()
    }

    pub(crate) fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub(crate) fn stderr_tail(&self) -> String {
        self.stderr.lock().unwrap().trim().to_string()
    }

    pub(crate) async fn ask(
        &mut self,
        opts: &CliOptions<'_>,
        started: std::time::Instant,
    ) -> Result<(CliResult, crate::cli::Timing)> {
        let images = image_contents(&opts.image_paths).await?;
        let id = format!("prompt-{}", self.sent);
        self.sent += 1;
        self.stdin
            .write_all(prompt_frame(&id, opts.prompt, images).as_bytes())
            .await
            .context("warm omp session stdin closed")?;
        self.stdin.flush().await?;
        let mut steer = opts.steer.take();
        let unsaved = self.session_id.clone().filter(|_| !self.saved);
        let turn = drive(&mut self.stdin, &mut self.lines, opts, &mut steer, &mut self.sent, started, unsaved).await?;
        self.saved |= turn.reader.session_id.is_some();
        if turn.ended {
            anyhow::bail!("warm omp session exited mid-turn");
        }
        let timing = crate::cli::Timing {
            first_output_ms: turn.first_output_ms,
            result_ms: Some(started.elapsed().as_millis() as u64),
            ..Default::default()
        };
        let result = turn_result(turn, self.session_id.clone(), &self.stderr_tail())?;
        if result.session_id.is_some() {
            self.session_id = result.session_id.clone();
        }
        Ok((result, timing))
    }
    pub(crate) fn vertex_broker(&self) -> Option<std::sync::Arc<crate::vertex_broker::VertexBroker>> {
        self._run_dir.2.clone()
    }

    pub(crate) async fn shutdown(mut self) {
        crate::cli::shutdown_child_tree(
            &mut self.child,
            self.root.as_ref(),
            self.stdin,
            std::time::Duration::from_secs(3),
            "warm omp session",
        )
        .await;
    }
}

async fn run_print(opts: CliOptions<'_>) -> Result<CliResult> {
    let (mut cmd, _run_dir, model) = build_command(&opts, false).await?;

    info!(
        dir = %opts.working_dir.display(),
        model = %model,
        resume = opts.resume && opts.session_id.is_some(),
        fork = opts.fork,
        lean = opts.lean,
        "Invoking omp CLI"
    );

    let mut child = crate::cli::spawn_in_job(&mut cmd)
        .context("Failed to spawn omp CLI. Install it with: bun install -g @oh-my-pi/pi-coding-agent")?;
    announce_omp_spawn(opts.event_tx.as_ref(), &child)?;
    let stderr = stderr_tail(child.stderr.take(), opts.redactor());
    {
        let mut stdin = child.stdin.take().expect("stdin piped");
        stdin.write_all(opts.prompt.as_bytes()).await?;
        stdin.shutdown().await?;
    }

    let mut lines = BufReader::new(child.stdout.take().expect("stdout piped")).lines();
    let mut reader = Reader::default();
    let stall_limit = crate::cli::stream_stall_limit();

    while let Some(line) = lines.next_line().await? {
        let Ok(json) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        reader.feed(&json, opts.event_tx.as_ref());
        if reader.give_up_on_stalls(stall_limit) {
            warn!(stalls = reader.stalls, "omp keeps stalling on the same request, giving up");
            let _ = child.kill().await;
            break;
        }
    }
    let Reader { session_id, output, totals, error_message, stalled_out, .. } = reader;
    if let Some(error) = stalled_out {
        anyhow::bail!("omp model call failed: {error}");
    }

    let status = child.wait().await?;
    let exit_code = status.code().unwrap_or(-1);
    let stderr = stderr.lock().unwrap().trim().to_string();
    if !stderr.is_empty() && (opts.environment.is_empty() && opts.provider_keys.is_empty()) && !opts.mcp_has_secrets && !opts.sensitive && opts.omp_models.is_none() {
        debug!(stderr = %stderr, "omp stderr");
    }
    if output.is_empty() {
        if let Some(error) = error_message {
            anyhow::bail!("omp model call failed: {error}");
        }
        if exit_code != 0 {
            return Err(crate::cli::cli_exit_error(exit_code, format!("omp exited with code {exit_code}: {stderr}")));
        }
    }

    info!(
        exit_code,
        session_id = session_id.as_deref().unwrap_or("none"),
        input_tokens = totals.usage.input_tokens,
        output_tokens = totals.usage.output_tokens,
        "omp CLI completed"
    );

    Ok(CliResult {
        output,
        session_id,
        cost_usd: totals.cost_usd,
        exit_code,
        usage: totals.usage,
        checkpoint: None,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{
        build_command_in, mcp_startup_timeout_ms_from,
        merge_omp_config, message_text, omp_tools, resolve_model, run, run_mcp_json,
        DEFAULT_MCP_STARTUP_TIMEOUT_MS, Totals,
    };
    #[cfg(unix)]
    use super::{local_auth_at_with_private_paths, local_auth_models_for, LocalVertexAuth};
    use crate::cli::CliOptions;

    #[test]
    fn imported_servers_from_other_tools_are_denied() {
        let foreign = std::collections::BTreeSet::from(["github".to_string(), "personal".to_string()]);
        let config: serde_json::Value = serde_json::from_str(&run_mcp_json(Some(r#"{"mcpServers":{"github":{"command":"x"}}}"#), &foreign).unwrap().unwrap()).unwrap();
        assert_eq!(config["disabledServers"], serde_json::json!(["personal"]));
        assert_eq!(config["mcpServers"]["github"]["command"], "x");
        let bare: serde_json::Value = serde_json::from_str(&run_mcp_json(None, &foreign).unwrap().unwrap()).unwrap();
        assert_eq!(bare["disabledServers"], serde_json::json!(["github", "personal"]));
        assert!(run_mcp_json(None, &Default::default()).unwrap().is_none());
    }

    #[test]
    fn merge_omp_config_waits_for_mcp_startup_and_preserves_other_settings() {
        assert_eq!(mcp_startup_timeout_ms_from(None), DEFAULT_MCP_STARTUP_TIMEOUT_MS);
        assert_eq!(mcp_startup_timeout_ms_from(Some("0")), 0);
        assert_eq!(mcp_startup_timeout_ms_from(Some("9000")), 9000);
        assert_eq!(mcp_startup_timeout_ms_from(Some("bad")), DEFAULT_MCP_STARTUP_TIMEOUT_MS);

        let merged = merge_omp_config(
            Some("defaultThinkingLevel: high\nmcp:\n  renderMarkdownResults: false\n  shared: true\n"),
            15_000,
            true,
            Some(250_000),
            Some("google-vertex/gemini-4-neon"),
            None,
        )
        .unwrap();
        let parsed: serde_yaml::Value = serde_yaml::from_str(&merged).unwrap();
        assert_eq!(parsed["defaultThinkingLevel"].as_str(), Some("high"));
        assert_eq!(parsed["compaction"]["enabled"].as_bool(), Some(true));
        assert_eq!(parsed["compaction"]["midTurnEnabled"].as_bool(), Some(true));
        assert_eq!(parsed["compaction"]["thresholdTokens"].as_i64(), Some(250_000));
        assert_eq!(parsed["mcp"]["renderMarkdownResults"].as_bool(), Some(false));
        assert_eq!(parsed["mcp"]["enableProjectConfig"].as_bool(), Some(false));
        assert_eq!(parsed["mcp"]["notifications"].as_bool(), Some(false));
        assert_eq!(parsed["mcp"]["startupTimeoutMs"].as_u64(), Some(15_000));
        assert_eq!(parsed["mcp"]["namespaceThreshold"].as_u64(), Some(0));
        assert_eq!(parsed["mcp"]["shared"].as_bool(), Some(false));
        assert_eq!(parsed["tools"]["commands"].as_bool(), Some(false));

        let clamped_cfg = merge_omp_config(
            Some("defaultThinkingLevel: minimal\ncompaction:\n  thresholdTokens: 120000\n"),
            15_000,
            false,
            Some(250_000),
            Some("google-vertex/gemini-4-neon"),
            None,
        )
        .unwrap();
        let parsed_clamped: serde_yaml::Value = serde_yaml::from_str(&clamped_cfg).unwrap();
        assert_eq!(parsed_clamped["defaultThinkingLevel"].as_str(), Some("low"));
        assert_eq!(parsed_clamped["compaction"]["thresholdTokens"].as_i64(), Some(120_000));

        let no_mcp = merge_omp_config(None, 15_000, false, None, None, None).unwrap();
        let parsed_no_mcp: serde_yaml::Value = serde_yaml::from_str(&no_mcp).unwrap();
        assert_eq!(parsed_no_mcp["mcp"]["enableProjectConfig"].as_bool(), Some(false));
        assert_eq!(parsed_no_mcp["mcp"]["shared"].as_bool(), Some(false));
        assert!(parsed_no_mcp["mcp"]["startupTimeoutMs"].is_null());
        assert!(parsed_no_mcp["tools"].is_null());
    }

    #[tokio::test]
    async fn build_command_applies_explicit_thinking_and_writes_mcp_startup_timeout() {
        let dir = std::env::temp_dir().join(format!("loka-omp-build-{}", uuid::Uuid::new_v4()));
        let sessions = dir.join("sessions");
        std::fs::create_dir_all(&dir).unwrap();
        let mut chat_opts = options(&dir, "hi", "anthropic/claude-sonnet-4-5", None, false);
        chat_opts.effort = Some("low");
        chat_opts.lean = true;
        chat_opts.mcp_config_json = Some(r#"{"mcpServers":{"world":{"command":"loka-agent","args":["mcp"]}}}"#.to_string());
        let (cmd, run_dir, _) = build_command_in(&chat_opts, true, sessions.clone()).await.unwrap();
        let args: Vec<String> = cmd.as_std().get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        let pos = args.iter().position(|a| a == "--thinking").expect("explicit effort sets --thinking");
        assert_eq!(args.get(pos + 1).map(String::as_str), Some("low"));
        assert!(args.iter().any(|a| a == "--tools=") && !args.iter().any(|a| a == "--no-tools"), "{args:?}");
        let cfg: serde_yaml::Value = serde_yaml::from_str(&std::fs::read_to_string(run_dir.path().join("config.yml")).unwrap()).unwrap();
        assert_eq!(cfg["mcp"]["startupTimeoutMs"].as_u64(), Some(DEFAULT_MCP_STARTUP_TIMEOUT_MS));
        assert_eq!(cfg["mcp"]["enableProjectConfig"].as_bool(), Some(false));
        assert_eq!(cfg["power"]["sleepPrevention"].as_str(), Some("off"));

        let mut lean_uncapped = options(&dir, "publish", "anthropic/claude-sonnet-4-5", None, false);
        lean_uncapped.effort = None;
        lean_uncapped.lean = true;
        let (lean_cmd, _lean_dir, _) = build_command_in(&lean_uncapped, false, sessions.clone()).await.unwrap();
        let lean_args: Vec<String> = lean_cmd.as_std().get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(!lean_args.iter().any(|a| a == "--thinking"), "lean runs without explicit effort stay uncapped: {lean_args:?}");
        assert!(lean_args.iter().any(|a| a == "--no-tools"), "{lean_args:?}");

        let mut task_opts = options(&dir, "fix bug", "anthropic/claude-sonnet-4-5", None, false);
        task_opts.effort = None;
        task_opts.lean = false;
        let (task_cmd, _task_dir, _) = build_command_in(&task_opts, false, sessions).await.unwrap();
        let task_args: Vec<String> = task_cmd.as_std().get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(!task_args.iter().any(|a| a == "--thinking"), "task runs keep omp full thinking: {task_args:?}");

        let mcp_json = r#"{"mcpServers":{"world":{"command":"loka-agent","args":["mcp","runner"]}}}"#;
        for (lean, rpc, session, fork) in [
            (true, true, None, false),
            (true, false, None, false),
            (false, true, None, false),
            (false, false, None, false),
            (false, true, Some("sess-1"), false),
            (false, true, Some("sess-1"), true),
            (true, true, Some("sess-1"), false),
        ] {
            let mut path_opts = options(&dir, "hi", "google-vertex/gemini-4-neon", session, fork);
            path_opts.lean = lean;
            path_opts.mcp_config_json = Some(mcp_json.to_string());
            let (path_cmd, path_dir, _) = build_command_in(&path_opts, rpc, dir.join("sessions")).await.unwrap();
            let path_args: Vec<String> = path_cmd.as_std().get_args().map(|a| a.to_string_lossy().into_owned()).collect();
            let label = format!("lean={lean} rpc={rpc} session={session:?} fork={fork}: {path_args:?}");
            assert!(!path_args.iter().any(|a| a == "--no-tools"), "{label}");
            assert_eq!(lean, path_args.iter().any(|a| a == "--tools="), "{label}");
            let path_cfg: serde_yaml::Value =
                serde_yaml::from_str(&std::fs::read_to_string(path_dir.path().join("config.yml")).unwrap()).unwrap();
            assert_eq!(path_cfg["mcp"]["shared"].as_bool(), Some(false), "{label}");
            assert_eq!(path_cfg["mcp"]["namespaceThreshold"].as_u64(), Some(0), "{label}");
            assert_eq!(path_cfg["tools"]["commands"].as_bool(), Some(false), "{label}");
            let path_mcp: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path_dir.path().join("mcp.json")).unwrap()).unwrap();
            assert!(path_mcp["mcpServers"]["world"].is_object(), "{label}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    pub(crate) fn options<'a>(dir: &'a std::path::Path, prompt: &'a str, model: &'a str, session: Option<&'a str>, fork: bool) -> CliOptions<'a> {
        CliOptions {
            working_dir: dir,
            prompt,
            system_prompt: Some("Answer in one short sentence."),
            allowed_tools: None,
            max_turns: 3,
            model,
            mcp_config_json: None,
            session_id: session,
            resume: session.is_some(),
            event_tx: None,
            image_paths: vec![],
            fork,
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
        }
    }

    #[tokio::test]
    async fn a_run_keeps_its_keys_in_the_private_folder() {
        let dir = super::config_dir_from(None, std::path::Path::new("no-config")).await.unwrap();
        assert_eq!(dir.0.parent().unwrap(), crate::cli::secret_temp_dir().unwrap());
    }

    #[tokio::test]
    #[ignore]
    async fn live_resume_and_fork() {
        let model = std::env::var("OMP_TEST_MODEL").expect("OMP_TEST_MODEL");
        let dir = std::env::temp_dir().join(format!("loka-omp-live-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = run(options(&dir, "Remember the word heliotrope. Reply ok.", &model, None, false)).await.unwrap();
        let sid = first.session_id.clone().expect("session id");
        let second = run(options(&dir, "What word did I ask you to remember?", &model, Some(&sid), false)).await.unwrap();
        assert_eq!(second.session_id.as_deref(), Some(sid.as_str()));
        let fork = run(options(&dir, "Say the word again.", &model, Some(&sid), true)).await.unwrap();
        assert!(fork.session_id.is_some_and(|id| id != sid));
        println!("{}\n{}\n{}", first.output, second.output, fork.output);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    #[ignore]
    async fn live_omp_sends_its_key_through_the_proxy() {
        let proxy = crate::key_proxy::tests::test_proxy();
        let (upstream, seen) = crate::key_proxy::tests::upstream().await;
        let dir = std::env::temp_dir().join(format!("omp-key-proxy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (provider, model, var, value, base_var) in [
            ("anthropic", "anthropic/claude-sonnet-4-5", "ANTHROPIC_API_KEY", "sk-ant-api03-omp-real", Some("ANTHROPIC_BASE_URL")),
            ("openrouter", "openrouter/anthropic/claude-sonnet-4.5", "OPENROUTER_API_KEY", "sk-or-v1-omp-real", None),
        ] {
            seen.lock().unwrap().clear();
            let mut cmd = tokio::process::Command::new(std::env::var("OMP_BIN").unwrap_or_else(|_| "omp".into()));
            cmd.current_dir(&dir);
            cmd.env("PI_CODING_AGENT_DIR", &dir);
            cmd.env(var, value);
            let mut config = serde_yaml::Value::Mapping(Default::default());
            if let Some(base_var) = base_var {
                cmd.env(base_var, &upstream);
            } else {
                config = serde_yaml::from_str(&format!("providers:\n  {provider}:\n    baseUrl: {upstream}/api/v1\n    apiKey: {var}\n")).unwrap();
            }
            assert!(super::shield_provider(proxy, &mut cmd, &mut config, provider));
            let _ = std::fs::remove_file(dir.join("models.yml"));
            std::fs::write(dir.join("models.yml"), serde_yaml::to_string(&config).unwrap()).unwrap();
            cmd.args(["--print", "--mode", "json", "--no-title", "--no-tools", "--model", model, "hi"]);
            let output = crate::key_proxy::tests::run_cli(cmd).await;
            let hits = seen.lock().unwrap().clone();
            assert!(hits.iter().any(|(_, key)| key.contains(value)), "{provider}: {hits:?} {output}");
            assert!(!hits.iter().any(|(_, key)| key.contains("loka-")), "{provider}: {hits:?}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    #[ignore]
    async fn live_local_vertex_turn_keeps_bearer_and_high_thinking() {
        let _proxy = crate::key_proxy::tests::test_proxy();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let app = axum::Router::new().route(
            "/v1/pi/stream",
            axum::routing::post({
                let seen = seen.clone();
                move |headers: axum::http::HeaderMap, body: String| {
                    let seen = seen.clone();
                    async move {
                        let authorization = headers
                            .get(axum::http::header::AUTHORIZATION)
                            .and_then(|value| value.to_str().ok())
                            .unwrap_or_default()
                            .to_string();
                        seen.lock().unwrap().push((authorization, body));
                        let message = serde_json::json!({
                            "role": "assistant",
                            "content": [{"type": "text", "text": "HIGH"}],
                            "api": "google-vertex",
                            "provider": "google-vertex",
                            "model": "gemini-test-model",
                            "usage": {
                                "input": 1, "output": 1, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 2,
                                "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}
                            },
                            "stopReason": "stop",
                            "timestamp": 1
                        });
                        let mut start = message.clone();
                        start["content"] = serde_json::json!([]);
                        let mut text_start = message.clone();
                        text_start["content"] = serde_json::json!([{"type": "text", "text": ""}]);
                        let stream = format!(
                            "data: {}\n\ndata: {}\n\ndata: {}\n\ndata: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                            serde_json::json!({"type": "start", "partial": start}),
                            serde_json::json!({"type": "text_start", "contentIndex": 0, "partial": text_start}),
                            serde_json::json!({"type": "text_delta", "contentIndex": 0, "delta": "HIGH", "partial": message.clone()}),
                            serde_json::json!({"type": "text_end", "contentIndex": 0, "content": "HIGH", "partial": message.clone()}),
                            serde_json::json!({"type": "done", "reason": "stop", "message": message}),
                        );
                        (axum::http::StatusCode::OK, [(axum::http::header::CONTENT_TYPE, "text/event-stream")], stream)
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let agent_id = uuid::Uuid::new_v4();
        let token = "cd".repeat(32);
        let auth = LocalVertexAuth {
            agent_id,
            model: "google-vertex/gemini-test-model".into(),
            models_path: "/private/models.yml".into(),
            credentials_path: "/private/adc.json".into(),
            project: "project".into(),
            location: "global".into(),
            gateway_token: token.clone(),
            port,
            private_paths: Vec::new(),
        };
        let models = "providers:\n  google-vertex:\n    api: google-vertex\n    auth: none\n    baseUrl: https://aiplatform.googleapis.com\n    headers:\n      x-goog-user-project: project\n    models:\n      - id: gemini-test-model\n        contextWindow: 1048576\n        maxTokens: 65536\n        reasoning: true\n";
        let job: loka_shared::runners::RunnerJob = serde_json::from_value(serde_json::json!({
            "lease_id": uuid::Uuid::new_v4(), "run_id": uuid::Uuid::new_v4(), "session_id": uuid::Uuid::new_v4(),
            "agent_id": agent_id, "runner_id": uuid::Uuid::new_v4(), "kind": "turn", "cli": "omp",
            "model": auth.model, "prompt": "Reply HIGH", "system_prompt": null,
            "workspace": {"key": "agents/a", "repo": null, "branch": null, "base_branch": null, "create": false},
            "cli_session_id": null, "resume": false, "fork": false, "lean": true, "max_turns": 0,
            "timeout_secs": 60, "effort": "high", "fast": false, "mcp_token": "t", "publish": null,
            "private": true, "omp_models": models,
        }))
        .unwrap();
        let projected = local_auth_models_for(&auth, &job, true, false).unwrap().unwrap();
        let projected_models = projected.models().to_string();
        assert!(!projected_models.contains(&token));
        let dir = std::env::temp_dir().join(format!("loka-omp-scoped-{}", uuid::Uuid::new_v4()));
        let home = dir.join("home");
        let config = dir.join("config");
        let sessions = dir.join("sessions");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&config).unwrap();
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(config.join("models.yml"), projected_models).unwrap();
        let output = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            projected.run(async {
                let mut cmd = tokio::process::Command::new(std::env::var("OMP_BIN").unwrap_or_else(|_| "omp".into()));
                cmd.current_dir(&dir);
                cmd.env_clear();
                cmd.env("PATH", std::env::var("PATH").unwrap());
                cmd.env("HOME", &home);
                cmd.env("PI_CONFIG_DIR", &config);
                cmd.env("OMP_CONFIG_DIR", &config);
                cmd.env("PI_CODING_AGENT_DIR", &config);
                cmd.args([
                    "--print",
                    "--mode",
                    "json",
                    "--auto-approve",
                    "--no-title",
                    "--no-tools",
                    "--no-skills",
                    "--no-rules",
                    "--no-extensions",
                    "--no-lsp",
                    "--no-session",
                    "--max-time",
                    "20",
                    "--model",
                    "google-vertex/gemini-test-model",
                    "--thinking",
                    "high",
                    "Reply HIGH",
                ]);
                cmd.arg("--session-dir").arg(&sessions);
                cmd.stdin(std::process::Stdio::null());
                cmd.stdout(std::process::Stdio::piped());
                cmd.stderr(std::process::Stdio::piped());
                cmd.kill_on_drop(true);
                let child = cmd.spawn().unwrap();
                super::announce_omp_spawn(None, &child).unwrap();
                child.wait_with_output().await.unwrap()
            }),
        )
        .await
        .unwrap_or_else(|_| panic!("omp timed out after {} requests", seen.lock().unwrap().len()));
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(String::from_utf8_lossy(&output.stdout).contains("HIGH"));
        let requests = seen.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].0, format!("Bearer {token}"));
        let body: serde_json::Value = serde_json::from_str(&requests[0].1).unwrap();
        assert_eq!(body.pointer("/options/reasoning").and_then(serde_json::Value::as_str), Some("high"));
        drop(requests);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn the_models_provider_goes_through_the_key_proxy() {
        let proxy = crate::key_proxy::tests::test_proxy();
        let mut config: serde_yaml::Value = serde_yaml::from_str(include_str!("../../../shared/omp-models.yml")).unwrap();
        let mut cmd = tokio::process::Command::new("true");
        cmd.env("FAL_KEY", "id:real-fal-secret");
        cmd.env("ANTHROPIC_API_KEY", "sk-ant-api03-real");
        assert!(super::shield_provider(proxy, &mut cmd, &mut config, "fal"));
        let env: std::collections::HashMap<String, String> = cmd
            .as_std()
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().to_string(), v.unwrap().to_string_lossy().to_string()))
            .collect();
        assert!(env["FAL_KEY"].starts_with("loka-"));
        assert_eq!(env["ANTHROPIC_API_KEY"], "sk-ant-api03-real");
        let text = serde_yaml::to_string(&config).unwrap();
        assert!(!text.contains("https://fal.run"), "{text}");
        assert!(text.contains("http://127.0.0.1:"));

        let mut custom: serde_yaml::Value =
            serde_yaml::from_str("providers:\n  mine:\n    baseUrl: https://llm.example/v1\n    apiKey: literal-secret-value\n    models:\n      - id: m\n").unwrap();
        assert!(super::shield_provider(proxy, &mut cmd, &mut custom, "mine"));
        let text = serde_yaml::to_string(&custom).unwrap();
        assert!(!text.contains("literal-secret-value") && !text.contains("llm.example"), "{text}");

        let mut builtin = serde_yaml::Value::Mapping(Default::default());
        assert!(super::shield_provider(proxy, &mut cmd, &mut builtin, "anthropic"));
        assert!(serde_yaml::to_string(&builtin).unwrap().contains("baseUrl: http://127.0.0.1:"));
        let mut missing = serde_yaml::Value::Mapping(Default::default());
        assert!(!super::shield_provider(proxy, &mut cmd, &mut missing, "openrouter"));
    }

    #[cfg(unix)]
    #[test]
    fn local_vertex_auth_is_scoped_and_only_projects_proxy_placeholders() {
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;

        let proxy = crate::key_proxy::tests::test_proxy();
        let agent_id = uuid::Uuid::new_v4();
        let token = "ab".repeat(32);
        let auth = LocalVertexAuth {
            agent_id,
            model: "google-vertex/gemini-test-model".into(),
            models_path: "/private/models.yml".into(),
            credentials_path: "/private/adc.json".into(),
            project: "project".into(),
            location: "global".into(),
            gateway_token: token.clone(),
            port: 43123,
            private_paths: Vec::new(),
        };
        let models = "providers:\n  other:\n    baseUrl: https://other.example/v1\n    models:\n      - id: other\n  google-vertex:\n    api: old\n    apiKey: old-key\n    baseUrl: https://old.example\n    headers:\n      Authorization: old-header\n    models:\n      - id: gemini-test-model\n        contextWindow: 1000000\n        baseUrl: https://model-old.example\n        apiKey: model-old-key\n";
        let mut job: loka_shared::runners::RunnerJob = serde_json::from_value(serde_json::json!({
            "lease_id": uuid::Uuid::new_v4(), "run_id": uuid::Uuid::new_v4(), "session_id": uuid::Uuid::new_v4(),
            "agent_id": agent_id, "runner_id": uuid::Uuid::new_v4(), "kind": "turn", "cli": "omp",
            "model": auth.model, "prompt": "p", "system_prompt": null,
            "workspace": {"key": "agents/a", "repo": null, "branch": null, "base_branch": null, "create": false},
            "cli_session_id": null, "resume": false, "fork": false, "lean": true, "max_turns": 0,
            "timeout_secs": 60, "effort": "high", "fast": false, "mcp_token": "t", "publish": null,
            "private": true, "omp_models": models,
        }))
        .unwrap();

        let projected_auth = local_auth_models_for(&auth, &job, true, false).unwrap().unwrap();
        let projected = projected_auth.models();
        assert!(!projected.contains(&token) && !projected.contains("old-key") && !projected.contains("old-header"), "{projected}");
        assert!(!projected.contains("old.example") && projected.contains("contextWindow: 1000000"), "{projected}");
        assert!(projected.contains("other.example") && projected.contains("api: google-vertex") && projected.contains("transport: pi-native"), "{projected}");
        assert!(projected.contains("Bearer loka-") && projected.contains("baseUrl: http://127.0.0.1:"), "{projected}");
        let mut projected_value: serde_yaml::Value = serde_yaml::from_str(projected).unwrap();
        assert_eq!(
            projected_value["providers"]["google-vertex"]["models"][0]["input"],
            serde_yaml::Value::Sequence(vec![serde_yaml::Value::from("text"), serde_yaml::Value::from("image")]),
        );
        let base = projected_value["providers"]["google-vertex"]["baseUrl"].as_str().unwrap().to_string();
        let mut cmd = tokio::process::Command::new("true");
        assert!(super::shield_provider(proxy, &mut cmd, &mut projected_value, "google-vertex"));
        assert_eq!(projected_value["providers"]["google-vertex"]["baseUrl"].as_str(), Some(base.as_str()));

        for kind in ["task", "followup", "review", "aside", "quick", "direct"] {
            job.kind = kind.into();
            assert!(local_auth_models_for(&auth, &job, true, false).unwrap().is_some(), "{kind}");
        }
        job.kind = "publish".into();
        assert!(local_auth_models_for(&auth, &job, true, false).unwrap().is_none());
        job.kind = "task".into();
        assert!(local_auth_models_for(&auth, &job, true, false).unwrap().is_some());
        assert!(local_auth_models_for(&auth, &job, true, true).unwrap().is_none());
        assert!(local_auth_models_for(&auth, &job, false, false).unwrap().is_none());
        job.agent_id = uuid::Uuid::new_v4();
        assert!(local_auth_models_for(&auth, &job, true, false).unwrap().is_none());

        let root = std::env::temp_dir().join(format!("loka-omp-auth-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        assert!(local_auth_at_with_private_paths(&root, &[]).unwrap().is_none());
        let auth_dir = root.join("model-auth");
        std::fs::create_dir(&auth_dir).unwrap();
        let models_path = root.join("models.yml");
        std::fs::write(&models_path, models).unwrap();
        let profile = auth_dir.join("omp-vertex.json");
        let missing_credentials = root.join("missing-adc.json");
        std::fs::write(
            &profile,
            serde_json::json!({
                "agentId": agent_id,
                "model": "google-vertex/gemini-test-model",
                "modelsPath": models_path,
                "credentialsPath": missing_credentials,
                "project": "project",
                "location": "global",
                "gatewayToken": token,
                "port": 43123,
            })
            .to_string(),
        )
        .unwrap();
        #[cfg(unix)]
        {
            std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o644)).unwrap();
            let public = local_auth_at_with_private_paths(&root, &[]).err().unwrap();
            assert_eq!(public.downcast_ref::<std::io::Error>().map(std::io::Error::kind), Some(std::io::ErrorKind::PermissionDenied));
            std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let private_paths = crate::cli::both_spellings(&auth_dir);
        let missing = local_auth_at_with_private_paths(&root, &private_paths).err().unwrap();
        assert_eq!(missing.downcast_ref::<std::io::Error>().map(std::io::Error::kind), Some(std::io::ErrorKind::NotFound));

        let credential_alias_dir = root.join("credential-alias");
        let credential_target_dir = root.join("credential-target");
        std::fs::create_dir(&credential_alias_dir).unwrap();
        std::fs::create_dir(&credential_target_dir).unwrap();
        let credential_target = credential_target_dir.join("adc.json");
        std::fs::write(&credential_target, "{}").unwrap();
        let credential_alias = credential_alias_dir.join("adc.json");
        std::os::unix::fs::symlink(&credential_target, &credential_alias).unwrap();
        let mut profile_value: serde_json::Value = serde_json::from_slice(&std::fs::read(&profile).unwrap()).unwrap();
        profile_value["credentialsPath"] = serde_json::Value::String(credential_alias.display().to_string());
        std::fs::write(&profile, serde_json::to_vec(&profile_value).unwrap()).unwrap();
        let mut private_paths = crate::cli::both_spellings(&auth_dir);
        private_paths.extend(crate::cli::both_spellings(&credential_alias_dir));
        let escaped = local_auth_at_with_private_paths(&root, &private_paths).err().unwrap();
        assert_eq!(escaped.downcast_ref::<std::io::Error>().map(std::io::Error::kind), Some(std::io::ErrorKind::PermissionDenied));
        private_paths.extend(crate::cli::both_spellings(&credential_target_dir));
        assert!(local_auth_at_with_private_paths(&root, &private_paths).unwrap().is_some());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resolves_bare_model_names_against_models_yml() {
        let yml = include_str!("../../../shared/omp-models.yml");
        assert_eq!(resolve_model("kimi", Some(yml)), "fal/kimi-k3");
        assert_eq!(resolve_model("glm-5.3", Some(yml)), "fal/glm-5.3");
        assert_eq!(resolve_model("fal/kimi-k3", Some(yml)), "fal/kimi-k3");
        assert_eq!(resolve_model("opus", Some(yml)), "opus");
        assert_eq!(resolve_model("kimi", None), "kimi");
        let custom = "providers:\n  mine:\n    baseUrl: https://x\n    models:\n      - id: house-7b\n";
        let merged = loka_shared::omp_config::merge(Some(yml), custom).unwrap();
        assert_eq!(resolve_model("house", Some(&merged)), "mine/house-7b");
        assert_eq!(resolve_model("kimi", Some(&merged)), "fal/kimi-k3");
    }

    #[test]
    fn maps_claude_tool_names() {
        assert_eq!(omp_tools("Read,Glob,Grep,Bash"), "read,glob,grep,bash");
        assert_eq!(omp_tools(""), "");
    }

    #[test]
    fn joins_text_blocks_and_skips_thinking() {
        let message = serde_json::json!({
            "content": [
                {"type": "thinking", "thinking": "hmm"},
                {"type": "text", "text": "hello "},
                {"type": "toolCall", "name": "bash"},
                {"type": "text", "text": "world"}
            ]
        });
        assert_eq!(message_text(&message), "hello world");
    }

    #[test]
    fn sums_usage_across_calls() {
        let mut totals = Totals::default();
        let usage = serde_json::json!({
            "input": 10, "output": 5, "cacheRead": 100, "cacheWrite": 2,
            "cost": {"total": 0.25}
        });
        totals.add(&usage);
        totals.add(&usage);
        assert_eq!(totals.usage.input_tokens, 24);
        assert_eq!(totals.usage.cached_input_tokens, 200);
        assert!(totals.usage.cache_usage_measured);
        assert_eq!(totals.usage.cache_write_input_tokens, Some(4));
        assert_eq!(totals.usage.output_tokens, 10);
        assert_eq!(totals.usage.context_tokens, 117);
        assert!((totals.cost_usd - 0.5).abs() < 1e-9);
    }

    #[test]
    fn compaction_usage_is_the_stats_difference() {
        let before = serde_json::json!({ "tokens": { "input": 100, "output": 10, "cacheRead": 1000, "cacheWrite": 0 }, "cost": 0.5, "contextUsage": { "tokens": 4000 } });
        let after = serde_json::json!({ "tokens": { "input": 300, "output": 60, "cacheRead": 1000, "cacheWrite": 5 }, "cost": 0.75, "contextUsage": { "tokens": 900 } });
        let (before, cost_before) = super::stats_usage(&before);
        let (after, cost_after) = super::stats_usage(&after);
        let used = super::usage_since(after, before);
        assert_eq!((used.input_tokens, used.cached_input_tokens, used.output_tokens, used.context_tokens), (205, 0, 50, 900));
        assert_eq!(used.cache_write_input_tokens, Some(5));
        assert!(used.cache_usage_measured);
        assert!((cost_after - cost_before - 0.25).abs() < 1e-9);
    }

    #[test]
    fn omp_compaction_asks_for_a_bounded_summary_and_measures_only_that_summary() {
        assert_eq!(super::compact_request(), serde_json::json!({ "type": "compact", "customInstructions": crate::cli::COMPACT_INSTRUCTIONS }));
        let compacted = serde_json::json!({ "summary": "x".repeat(20_000), "tokensBefore": 79_413 });
        let sizes = super::compaction_sizes(&compacted, Some(70_000), Some(21_390));
        assert_eq!((sizes.pre_tokens, sizes.post_tokens, sizes.summary_tokens), (Some(79_413), Some(21_390), Some(5_000)));
        let unmeasured = super::compaction_sizes(&serde_json::json!({}), Some(0), Some(0));
        assert_eq!(unmeasured, Default::default());
        assert_eq!(super::compaction_sizes(&serde_json::Value::Null, Some(150_000), Some(150_000)), Default::default(), "nothing was compacted");
    }

    #[tokio::test]
    #[ignore]
    async fn live_omp_compact() {
        let model = std::env::var("OMP_TEST_MODEL").expect("OMP_TEST_MODEL");
        let dir = std::env::temp_dir().join(format!("loka-omp-compact-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = run(options(&dir, "Remember the word heliotrope. Reply ok.", &model, None, false)).await.unwrap();
        let sid = first.session_id.clone().expect("session id");
        let filler = (0..1500).map(|i| format!("Line {i} of a long design note about river barges, tides and cargo manifests.")).collect::<Vec<_>>().join("\n");
        let long = format!("Also remember the word marmalade. Here is a long note to keep in mind:\n{filler}\nReply ok.");
        let second = run(options(&dir, &long, &model, Some(&sid), false)).await.unwrap();
        eprintln!("context before compaction {}", second.usage.context_tokens);
        assert!(second.usage.context_tokens > 0);
        let started = std::time::Instant::now();
        let compacted = run(options(&dir, crate::cli::COMPACT_PROMPT, &model, Some(&sid), false)).await.unwrap();
        eprintln!("compaction took {} ms, context after {}, usage {:?}, cost {}", started.elapsed().as_millis(), compacted.usage.context_tokens, compacted.usage, compacted.cost_usd);
        let session = compacted.session_id.expect("compacted session id");
        let answer = run(options(&dir, "Which two words did I ask you to remember?", &model, Some(&session), false)).await.unwrap();
        let reply = answer.output.to_lowercase();
        assert!(reply.contains("heliotrope") && reply.contains("marmalade"), "{}", answer.output);
        eprintln!("after compaction answered with context {}", answer.usage.context_tokens);
        assert!(compacted.usage.context_tokens < second.usage.context_tokens);
    }
}

#[cfg(test)]
mod redaction_tests {
    use crate::cli::straddle::{around, assert_whole_then_hidden, drain, pads};
    use serde_json::json;

    #[test]
    fn the_omp_parser_sends_whole_text_so_a_secret_across_any_cut_is_hidden() {
        for pad in pads() {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let mut reader = super::Reader::default();
            reader.feed(&json!({"type": "tool_execution_start", "toolName": "bash", "args": {"command": around(pad)}}), Some(&tx));
            reader.feed(&json!({"type": "tool_execution_end", "toolName": "bash", "result": around(pad)}), Some(&tx));
            reader.feed(
                &json!({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": around(pad)}]}}),
                Some(&tx),
            );
            drop(tx);
            assert_whole_then_hidden(drain(rx), 3, "omp", pad);
        }
    }
}

#[cfg(test)]
mod unsaved_session_tests {
    #[cfg(unix)]
    use crate::cli::StreamEvent;
    #[cfg(unix)]
    use tokio::io::{AsyncBufReadExt, BufReader};

    #[cfg(unix)]
    const ID: &str = "01a21d98-c1f1-7311-ba20-3dde5fef60fa";

    #[cfg(unix)]
    fn fake_omp(lines: &[String]) -> tokio::process::Child {
        let script = lines.iter().map(|line| format!("printf '%s\\n' '{line}'")).collect::<Vec<_>>().join("\n");
        tokio::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(format!("{script}\nexit 1"))
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap()
    }

    #[cfg(unix)]
    fn started(rx: &mut tokio::sync::mpsc::UnboundedReceiver<StreamEvent>) -> Vec<String> {
        let mut ids = Vec::new();
        while let Ok(event) = rx.try_recv() {
            if let StreamEvent::SessionStarted { session_id } = event {
                ids.push(session_id);
            }
        }
        ids
    }

    #[cfg(unix)]
    fn header() -> String {
        format!(r#"{{"type":"session","version":3,"id":"{ID}","cwd":"/work"}}"#)
    }

    #[cfg(unix)]
    fn failed_answer() -> String {
        r#"{"type":"message_end","message":{"role":"assistant","content":[],"stopReason":"error","errorMessage":"401 invalid key"}}"#.to_string()
    }

    #[cfg(unix)]
    async fn print_mode(lines: &[String]) -> (Option<String>, Vec<String>) {
        let mut child = fake_omp(lines);
        let mut out = BufReader::new(child.stdout.take().unwrap()).lines();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut reader = super::Reader::default();
        while let Some(line) = out.next_line().await.unwrap() {
            reader.feed(&serde_json::from_str(&line).unwrap(), Some(&tx));
        }
        (reader.session_id, started(&mut rx))
    }

    #[cfg(unix)]
    async fn rpc_mode(lines: &[String]) -> (Option<String>, Vec<String>) {
        let mut child = fake_omp(lines);
        let mut out = BufReader::new(child.stdout.take().unwrap()).lines();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let dir = std::env::temp_dir();
        let opts = crate::cli::CliOptions { event_tx: Some(tx), ..super::tests::options(&dir, "go", "", None, false) };
        let mut stdin = tokio::io::sink();
        let turn = super::drive(&mut stdin, &mut out, &opts, &mut None, &mut 1, std::time::Instant::now(), None).await.unwrap();
        (turn.reader.session_id, started(&mut rx))
    }

    #[cfg(unix)]
    fn stall_retry(attempt: u32) -> String {
        format!(r#"{{"type":"auto_retry_start","attempt":{attempt},"maxAttempts":10,"delayMs":500,"errorMessage":"Provider stream stalled while waiting for the next event"}}"#)
    }

    #[cfg(unix)]
    fn answer(text: &str) -> String {
        serde_json::json!({
            "type": "message_end",
            "message": {
                "role": "assistant",
                "content": [{"type": "text", "text": text}],
                "stopReason": "stop"
            }
        })
        .to_string()
    }
    #[cfg(unix)]
    async fn rpc_turn(lines: &[String]) -> super::Turn {
        let mut child = fake_omp(lines);
        let mut out = BufReader::new(child.stdout.take().unwrap()).lines();
        let dir = std::env::temp_dir();
        let opts = super::tests::options(&dir, "go", "", None, false);
        let mut stdin = tokio::io::sink();
        super::drive(&mut stdin, &mut out, &opts, &mut None, &mut 1, std::time::Instant::now(), None).await.unwrap()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn omp_that_keeps_stalling_on_one_request_is_stopped_with_a_stall_error() {
        let stalled = rpc_turn(&[stall_retry(1), stall_retry(2), stall_retry(3), answer("late")]).await;
        assert!(stalled.reader.output.is_empty(), "nothing after the third stall is read");
        let error = super::turn_result(stalled, None, "").err().unwrap().to_string();
        assert!(error.contains("stalled 3 times in a row"), "{error}");
        assert!(loka_shared::cli_errors::is_context_overflow(&error), "{error}");

        let recovered = rpc_turn(&[stall_retry(1), stall_retry(2), answer("fine"), stall_retry(1), stall_retry(2)]).await;
        assert!(recovered.reader.stalled_out.is_none(), "an answer between stalls resets the count");
        assert_eq!(super::turn_result(recovered, None, "").unwrap().output, "fine");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn omp_large_context_stall_aborts_retry_compacts_and_resumes_cleanly() {
        let big_turn = serde_json::json!({
            "type": "message_end",
            "message": {
                "role": "assistant",
                "content": [{"type": "text", "text": "working"}],
                "stopReason": "toolUse",
                "usage": { "input": 260_000, "output": 400, "cacheRead": 0, "cacheWrite": 0 }
            }
        })
        .to_string();
        let abort_ok = r#"{"type":"response","id":"abort-retry-1","command":"abort_retry","success":true}"#.to_string();
        let aborted_prompt = r#"{"type":"prompt_result","id":"prompt-0","status":"error","error":{"message":"aborted"}}"#.to_string();
        let compact_ok = r#"{"type":"response","id":"compact-stall-2","command":"compact","success":true,"data":{"tokensBefore":260000,"summary":"short"}}"#.to_string();
        let final_done = r#"{"type":"prompt_result","id":"prompt-3","status":"ok"}"#.to_string();
        let mut child = fake_omp(&[big_turn, stall_retry(1), abort_ok, aborted_prompt, compact_ok, answer("finished after compact"), final_done]);
        let mut out = BufReader::new(child.stdout.take().unwrap()).lines();
        let dir = std::env::temp_dir();
        let opts = super::tests::options(&dir, "go", "google-vertex/gemini-4-neon", None, false);
        let mut stdin = Vec::new();
        let sink = crate::cli::CompactionSink::default();
        let turn = crate::cli::collect_compaction(
            sink.clone(),
            super::drive(&mut stdin, &mut out, &opts, &mut None, &mut 1, std::time::Instant::now(), None),
        )
        .await
        .unwrap();
        let stats = sink.lock().unwrap().expect("measured");
        assert_eq!((stats.pre_tokens, stats.summary_tokens, stats.failed), (Some(260_000), Some(1), false));
        let sent_frames = String::from_utf8(stdin).unwrap();
        assert!(sent_frames.contains(crate::cli::COMPACT_INSTRUCTIONS), "{sent_frames}");
        assert!(sent_frames.contains(r#""type":"abort_retry""#), "{sent_frames}");
        assert!(sent_frames.contains(r#""type":"compact""#), "{sent_frames}");
        assert!(sent_frames.contains("Context was compacted after a provider stream stall"), "{sent_frames}");
        assert!(turn.reader.stalled_out.is_none());
        let result = super::turn_result(turn, None, "").unwrap();
        assert!(result.output.contains("finished after compact"), "{}", result.output);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn omp_stall_compaction_failure_hands_off_as_overflow_without_looping() {
        let big_turn = serde_json::json!({
            "type": "message_end",
            "message": {
                "role": "assistant",
                "content": [{"type": "text", "text": "working"}],
                "stopReason": "toolUse",
                "usage": { "input": 300_000, "output": 400, "cacheRead": 0, "cacheWrite": 0 }
            }
        })
        .to_string();
        let abort_ok = r#"{"type":"response","id":"abort-retry-1","command":"abort_retry","success":true}"#.to_string();
        let compact_err = r#"{"type":"response","id":"compact-stall-2","command":"compact","success":false,"error":"Nothing to compact"}"#.to_string();
        let mut child = fake_omp(&[big_turn, stall_retry(1), abort_ok, compact_err]);
        let mut out = BufReader::new(child.stdout.take().unwrap()).lines();
        let dir = std::env::temp_dir();
        let opts = super::tests::options(&dir, "go", "google-vertex/gemini-4-neon", None, false);
        let mut stdin = Vec::new();
        let turn = super::drive(&mut stdin, &mut out, &opts, &mut None, &mut 1, std::time::Instant::now(), None)
            .await
            .unwrap();
        let error = super::turn_result(turn, None, "").err().unwrap().to_string();
        assert!(error.contains("Nothing to compact"), "{error}");
        assert!(loka_shared::cli_errors::is_context_overflow(&error), "{error}");
    }

    #[tokio::test]
    async fn omp_build_command_clamps_minimal_effort_for_vertex_gemini_models() {
        let dir = std::env::temp_dir().join(format!("loka-omp-clamp-{}", uuid::Uuid::new_v4()));
        let sessions = dir.join("sessions");
        std::fs::create_dir_all(&dir).unwrap();
        let mut opts = super::tests::options(&dir, "hi", "google-vertex/gemini-4-neon", None, false);
        opts.effort = Some("minimal");
        let (cmd, _run_dir, _) = super::build_command_in(&opts, true, sessions.clone()).await.unwrap();
        let args: Vec<String> = cmd.as_std().get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        let pos = args.iter().position(|a| a == "--thinking").expect("clamped effort sets --thinking");
        assert_eq!(args.get(pos + 1).map(String::as_str), Some("low"));

        let mut xhigh_opts = super::tests::options(&dir, "hi", "google-vertex/gemini-4-neon", None, false);
        xhigh_opts.effort = Some("xhigh");
        let (cmd2, _run_dir2, _) = super::build_command_in(&xhigh_opts, true, sessions).await.unwrap();
        let args2: Vec<String> = cmd2.as_std().get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        let pos2 = args2.iter().position(|a| a == "--thinking").expect("clamped effort sets --thinking");
        assert_eq!(args2.get(pos2 + 1).map(String::as_str), Some("high"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn omp_that_dies_before_answering_leaves_no_session_to_resume() {
        assert_eq!(print_mode(&[header()]).await, (None, vec![]), "omp saves nothing before the first answer");
        let user = r#"{"type":"message_end","message":{"role":"user","content":[{"type":"text","text":"hi"}]}}"#.to_string();
        assert_eq!(print_mode(&[header(), user]).await, (None, vec![]));
        let state = format!(r#"{{"type":"response","id":"state","command":"get_state","success":true,"data":{{"sessionId":"{ID}"}}}}"#);
        let crashed = r#"{"type":"prompt_result","id":"prompt-0","status":"error","error":{"message":"No API key found for openrouter."}}"#.to_string();
        assert_eq!(rpc_mode(&[state, crashed]).await, (None, vec![]), "a warm start names a session it has not saved yet");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn omp_announces_its_session_once_it_has_saved_an_answer() {
        let saved = (Some(ID.to_string()), vec![ID.to_string()]);
        assert_eq!(print_mode(&[header(), failed_answer()]).await, saved, "even a failed answer is saved to the session file");
        let state = format!(r#"{{"type":"response","id":"state","command":"get_state","success":true,"data":{{"sessionId":"{ID}"}}}}"#);
        let answer = r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"done"}],"stopReason":"stop"}}"#.to_string();
        let done = r#"{"type":"prompt_result","id":"prompt-0","status":"ok"}"#.to_string();
        assert_eq!(rpc_mode(&[state, answer, done]).await, saved);
    }

    #[test]
    fn omp_reader_emits_message_update_deltas_and_fallback_thinking() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut reader = super::Reader::default();
        let lines = [
            serde_json::json!({"type": "message_update", "assistantMessageEvent": {"type": "thinking_delta", "delta": "Weighing "}}),
            serde_json::json!({"type": "message_update", "assistantMessageEvent": {"type": "thinking_delta", "delta": "options"}}),
            serde_json::json!({"type": "message_update", "assistantMessageEvent": {"type": "thinking_end"}}),
            serde_json::json!({"type": "message_update", "assistantMessageEvent": {"type": "text_delta", "delta": "Ready."}}),
            serde_json::json!({"type": "message_update", "assistantMessageEvent": {"type": "text_end"}}),
            serde_json::json!({"type": "message_end", "message": {"role": "assistant", "content": [
                {"type": "thinking", "thinking": "Weighing options", "thoughtSignature": "sig-secret"},
                {"type": "text", "text": "Ready."}
            ], "stopReason": "stop"}}),
            serde_json::json!({"type": "message_end", "message": {"role": "assistant", "content": [
                {"type": "thinking", "thinking": "Second step", "thoughtSignature": "sig-2"},
                {"type": "text", "text": "Running check."},
                {"type": "toolCall", "id": "c1", "name": "bash", "arguments": {}}
            ], "stopReason": "toolUse"}}),
        ];
        for line in &lines {
            reader.feed(line, Some(&tx));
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
                "think:Weighing :false",
                "think:options:false",
                "think::true",
                "delta:Ready.:false",
                "delta::true",
                "think:Second step:true",
                "sub:Running check.:true",
            ]
        );
    }

    #[test]
    fn vertex_gemini_models_default_to_text_and_image_input() {
        let raw = r#"
providers:
  google-vertex:
    api: google-vertex
    models:
      - id: gemini-4-neon
        contextWindow: 1000000
      - id: gemini-text-only
        input:
          - text
      - id: claude-opus-4-6
        contextWindow: 200000
  openai:
    api: openai-responses
    models:
      - id: gemini-lookalike
"#;
        let normalized = super::normalize_models_yml(raw);
        let parsed: serde_yaml::Value = serde_yaml::from_str(&normalized).unwrap();
        let vertex_models = parsed["providers"]["google-vertex"]["models"].as_sequence().unwrap();
        assert_eq!(
            vertex_models[0]["input"],
            serde_yaml::Value::Sequence(vec![serde_yaml::Value::from("text"), serde_yaml::Value::from("image")]),
        );
        assert_eq!(vertex_models[0]["reasoning"], serde_yaml::Value::Bool(true));
        assert_eq!(vertex_models[0]["thinking"]["mode"], serde_yaml::Value::from("google-level"));
        assert_eq!(
            vertex_models[0]["thinking"]["efforts"],
            serde_yaml::Value::Sequence(vec![
                serde_yaml::Value::from("low"),
                serde_yaml::Value::from("medium"),
                serde_yaml::Value::from("high"),
            ]),
        );
        assert_eq!(
            vertex_models[1]["input"],
            serde_yaml::Value::Sequence(vec![serde_yaml::Value::from("text")]),
        );
        assert!(vertex_models[2].get("input").is_none());
        assert!(vertex_models[2].get("reasoning").is_none());
        assert!(parsed["providers"]["openai"]["models"][0].get("input").is_none());
        assert!(parsed["providers"]["openai"]["models"][0].get("reasoning").is_none());
    }
    #[tokio::test]
    async fn omp_interrupt_aborts_before_prompting_with_steer_and_recovers_from_already_processing() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

        let (mut stdin_writer, stdin_reader) = tokio::io::duplex(8192);
        let (mut stdout_writer, stdout_reader) = tokio::io::duplex(8192);
        let (steer_tx, steer_rx) = tokio::sync::mpsc::unbounded_channel();

        let fake_omp = tokio::spawn(async move {
            let mut frames = tokio::io::BufReader::new(stdin_reader).lines();
            stdout_writer
                .write_all(b"{\"type\":\"agent_start\"}\n")
                .await
                .unwrap();
            stdout_writer.flush().await.unwrap();

            let first: serde_json::Value = serde_json::from_str(&frames.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(first["type"], "steer");
            assert_eq!(first["message"], "check tests too");

            let second: serde_json::Value = serde_json::from_str(&frames.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(second["type"], "abort");
            let abort_id = second["id"].as_str().unwrap().to_string();

            stdout_writer
                .write_all(b"{\"type\":\"prompt_result\",\"id\":\"prompt-0\",\"status\":\"aborted\",\"sessionSettled\":true}\n")
                .await
                .unwrap();
            stdout_writer
                .write_all(
                    format!(
                        "{{\"type\":\"response\",\"id\":\"{abort_id}\",\"command\":\"abort\",\"success\":true}}\n"
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            stdout_writer.flush().await.unwrap();

            let third: serde_json::Value = serde_json::from_str(&frames.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(third["type"], "prompt");
            assert_eq!(third["streamingBehavior"], "steer");
            assert!(third["message"].as_str().unwrap().contains("switch plan now"));
            let prompt_id = third["id"].as_str().unwrap().to_string();

            stdout_writer
                .write_all(
                    format!(
                        "{{\"type\":\"response\",\"id\":\"{prompt_id}\",\"command\":\"prompt\",\"success\":false,\"error\":\"Agent is already processing. Use steer() or followUp() to queue messages, or wait for completion.\"}}\n"
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            stdout_writer.flush().await.unwrap();

            let fourth: serde_json::Value = serde_json::from_str(&frames.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(fourth["type"], "steer");
            assert!(fourth["message"].as_str().unwrap().contains("switch plan now"));

            stdout_writer
                .write_all(
                    b"{\"type\":\"message_end\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"Switched cleanly.\"}],\"stopReason\":\"stop\"}}\n",
                )
                .await
                .unwrap();
            stdout_writer
                .write_all(b"{\"type\":\"agent_end\",\"yielded\":true}\n")
                .await
                .unwrap();
            stdout_writer
                .write_all(b"{\"type\":\"prompt_result\",\"id\":\"prompt-recovered\",\"status\":\"completed\",\"sessionSettled\":true}\n")
                .await
                .unwrap();
            stdout_writer.flush().await.unwrap();
        });

        let (ack1_tx, ack1_rx) = tokio::sync::oneshot::channel();
        let (ack2_tx, ack2_rx) = tokio::sync::oneshot::channel();
        let sender = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            steer_tx
                .send(crate::cli::Steer { text: "check tests too".into(), interrupt: false, ack: ack1_tx })
                .unwrap();
            assert!(ack1_rx.await.unwrap());
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            steer_tx
                .send(crate::cli::Steer { text: "switch plan now".into(), interrupt: true, ack: ack2_tx })
                .unwrap();
            assert!(ack2_rx.await.unwrap());
        });

        let dir = std::env::temp_dir();
        let opts = crate::cli::CliOptions {
            working_dir: &dir,
            prompt: "initial task",
            system_prompt: None,
            allowed_tools: None,
            max_turns: 0,
            model: "google-vertex/gemini-4-neon",
            mcp_config_json: None,
            session_id: None,
            resume: false,
            event_tx: None,
            image_paths: Vec::new(),
            fork: false,
            lean: false,
            effort: None,
            fast: false,
            environment: Default::default(),
            mcp_has_secrets: false,
            sensitive: false,
            rewind_to: None,
            approval: crate::cli::Approval::Full,
            steer: Default::default(),
            omp_models: None,
            provider_keys: Default::default(),
            readable_files: Vec::new(),
        };
        let mut lines = tokio::io::BufReader::new(stdout_reader).lines();
        let mut steer = Some(steer_rx);
        let mut sent = 1usize;
        let turn = super::drive(&mut stdin_writer, &mut lines, &opts, &mut steer, &mut sent, std::time::Instant::now(), None)
            .await
            .unwrap();
        sender.await.unwrap();
        fake_omp.await.unwrap();
        let result = super::turn_result(turn, None, "").unwrap();
        assert_eq!(result.output, "Switched cleanly.");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn omp_keeps_turn_open_for_background_bash_jobs_until_session_settled() {
        let bg_tool_end = serde_json::json!({
            "type": "tool_execution_end",
            "toolCallId": "call_1",
            "toolName": "bash",
            "result": {
                "content": [{"type": "text", "text": "Backgrounded as job bg_1"}],
                "details": {"async": {"state": "running", "jobId": "bg_1", "type": "bash"}}
            }
        })
        .to_string();
        let waiting_msg = answer("Waiting for bg_1 to finish.");
        let unsettled = r#"{"type":"prompt_result","id":"prompt-0","status":"completed","sessionSettled":false}"#.to_string();
        let async_done = serde_json::json!({
            "type": "message_end",
            "message": {
                "role": "custom",
                "customType": "async-result",
                "details": {"jobs": [{"jobId": "bg_1", "status": "completed"}]}
            }
        })
        .to_string();
        let woke = r#"{"type":"agent_start"}"#.to_string();
        let final_report = answer("All green.\n<!-- report {\"status\":\"done\",\"summary\":\"tests passed\"} report -->");
        let ended = r#"{"type":"agent_end","yielded":true}"#.to_string();
        let settled = r#"{"type":"session_settled"}"#.to_string();

        let turn = rpc_turn(&[
            bg_tool_end.clone(),
            waiting_msg.clone(),
            unsettled,
            async_done.clone(),
            woke.clone(),
            final_report.clone(),
            ended.clone(),
            settled,
        ])
        .await;
        let result = super::turn_result(turn, None, "").unwrap();
        assert!(result.output.contains("tests passed"), "{}", result.output);

        let legacy_prompt_result = r#"{"type":"prompt_result","id":"prompt-0","status":"completed"}"#.to_string();
        let legacy_turn = rpc_turn(&[
            bg_tool_end,
            waiting_msg,
            legacy_prompt_result,
            async_done,
            woke,
            final_report,
            ended,
        ])
        .await;
        let legacy_result = super::turn_result(legacy_turn, None, "").unwrap();
        assert!(legacy_result.output.contains("tests passed"), "{}", legacy_result.output);
    }

    #[tokio::test]
    async fn vertex_broker_projects_models_yml_strips_adc_env_and_hides_adc_from_sandbox() {
        let root = std::env::temp_dir().join(format!("loka-omp-vtx-{}", uuid::Uuid::new_v4().simple()));
        let work = root.join("work");
        let sessions = root.join("sessions");
        let adc_dir = root.join(".config").join("loka-gcloud-test");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::create_dir_all(&adc_dir).unwrap();
        let adc_path = adc_dir.join("application_default_credentials.json");
        std::fs::write(
            &adc_path,
            r#"{"type":"authorized_user","client_id":"cid","client_secret":"super-secret-adc","refresh_token":"1//0gSuperRefreshSecret"}"#,
        )
        .unwrap();

        let broker = crate::vertex_broker::VertexBroker::start(crate::vertex_broker::VertexBrokerConfig {
            credentials_path: adc_path.clone(),
            project: "approved-proj".into(),
            location: "global".into(),
            allowed_models: std::collections::BTreeSet::from(["gemini-4-neon".to_string()]),
            upstream_base: Some("http://127.0.0.1:9".into()),
            oauth_token_url: Some("http://127.0.0.1:9/token".into()),
        })
        .await
        .unwrap();
        let addr = broker.addr();
        let expected_base = broker.base_url();
        let expected_token = broker.proxy_token().to_string();

        let models_yml = "\
providers:
  google-vertex:
    api: google-vertex
    auth: none
    headers:
      x-goog-user-project: approved-proj
    models:
      - id: gemini-4-neon
        reasoning: true
        contextWindow: 1048576
        maxTokens: 65536
      - id: gemini-2.5-pro
        contextWindow: 1048576
";
        let mut env = std::collections::BTreeMap::new();
        env.insert("GOOGLE_APPLICATION_CREDENTIALS".into(), adc_path.display().to_string());
        env.insert("CLOUDSDK_CONFIG".into(), adc_dir.display().to_string());
        env.insert("GOOGLE_CLOUD_PROJECT".into(), "approved-proj".into());
        env.insert("GOOGLE_CLOUD_LOCATION".into(), "global".into());

        let opts = crate::cli::CliOptions {
            working_dir: &work,
            prompt: "hello",
            system_prompt: None,
            allowed_tools: None,
            max_turns: 4,
            model: "google-vertex/gemini-4-neon",
            mcp_config_json: None,
            session_id: None,
            resume: false,
            event_tx: None,
            image_paths: Vec::new(),
            fork: false,
            lean: false,
            effort: None,
            fast: false,
            environment: env,
            mcp_has_secrets: false,
            sensitive: false,
            rewind_to: None,
            approval: Default::default(),
            steer: Default::default(),
            omp_models: Some(models_yml.into()),
            provider_keys: Default::default(),
            readable_files: Vec::new(),
        };

        let (cmd, run_dir, resolved_model) = crate::vertex_broker::scope(
            broker,
            super::build_command_in(&opts, false, sessions.clone()),
        )
        .await
        .unwrap();
        assert_eq!(resolved_model, "google-vertex/gemini-4-neon");

        let std_cmd = cmd.as_std();
        let env_map: std::collections::BTreeMap<_, _> = std_cmd.get_envs().collect();
        assert!(!env_map.get(std::ffi::OsStr::new("GOOGLE_APPLICATION_CREDENTIALS")).is_some_and(Option::is_some));
        assert!(!env_map.get(std::ffi::OsStr::new("CLOUDSDK_CONFIG")).is_some_and(Option::is_some));

        let written = std::fs::read_to_string(run_dir.0.join("models.yml")).unwrap();
        assert!(!written.contains("super-secret-adc"));
        assert!(!written.contains("1//0gSuperRefreshSecret"));
        assert!(!written.contains("gemini-2.5-pro"));
        let parsed: serde_yaml::Value = serde_yaml::from_str(&written).unwrap();
        let gv = &parsed["providers"]["google-vertex"];
        assert_eq!(gv["api"].as_str(), Some("google-generative-ai"));
        assert_eq!(gv["apiKey"].as_str(), Some(expected_token.as_str()));
        assert_eq!(gv["baseUrl"].as_str(), Some(expected_base.as_str()));
        assert_eq!(gv["headers"]["x-goog-user-project"].as_str(), Some("approved-proj"));

        let hidden = run_dir.2.as_ref().unwrap().hidden_paths();
        let canonical_adc = std::fs::canonicalize(&adc_path).unwrap();
        assert!(hidden.contains(&canonical_adc));
        assert!(hidden.contains(&canonical_adc.parent().unwrap().to_path_buf()));
        let spec = super::sandbox_spec(&opts, &run_dir.0, &sessions, hidden);
        assert!(spec.hidden.contains(&canonical_adc));
        assert!(!spec.readable.contains(&canonical_adc));

        assert!(tokio::net::TcpStream::connect(addr).await.is_ok());
        drop(run_dir);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(tokio::net::TcpStream::connect(addr).await.is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn real_omp_streams_through_vertex_broker_with_synthetic_adc() {
        let omp_ok = std::process::Command::new("omp")
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !omp_ok {
            return;
        }

        use axum::http::{HeaderMap, StatusCode};
        use axum::Router;
        use std::sync::{Arc, Mutex};

        let oauth_app = Router::new().route(
            "/token",
            axum::routing::post(|| async {
                axum::Json(serde_json::json!({
                    "access_token": "ya29.synthetic-omp-e2e-access",
                    "expires_in": 3600
                }))
            }),
        );
        let oauth_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let oauth_addr = oauth_listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(oauth_listener, oauth_app).await;
        });

        let seen = Arc::new(Mutex::new(Vec::<(String, String, String, String)>::new()));
        let seen_srv = Arc::clone(&seen);
        let vertex_app = Router::new().fallback(move |uri: axum::http::Uri, headers: HeaderMap, body: axum::body::Bytes| {
            let seen = Arc::clone(&seen_srv);
            async move {
                let auth = headers
                    .get(axum::http::header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                let user_project = headers
                    .get("x-goog-user-project")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                seen.lock().unwrap().push((
                    uri.to_string(),
                    auth,
                    user_project,
                    String::from_utf8_lossy(&body).to_string(),
                ));
                let sse = concat!(
                    "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"broker-e2e-ok\"}]}}]}\n\n",
                    "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"!\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":12,\"candidatesTokenCount\":4,\"totalTokenCount\":16}}\n\n"
                );
                (
                    StatusCode::OK,
                    [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                    sse,
                )
            }
        });
        let vertex_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let vertex_addr = vertex_listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(vertex_listener, vertex_app).await;
        });

        let root = std::env::temp_dir().join(format!("loka-omp-e2e-{}", uuid::Uuid::new_v4().simple()));
        let work = root.join("work");
        let sessions = root.join("sessions");
        let adc_dir = root.join(".config").join("loka-e2e");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::create_dir_all(&adc_dir).unwrap();
        let adc_path = adc_dir.join("application_default_credentials.json");
        std::fs::write(
            &adc_path,
            r#"{"type":"authorized_user","client_id":"cid-e2e","client_secret":"secret-e2e-never-leak","refresh_token":"1//0gRefreshE2eNeverLeak"}"#,
        )
        .unwrap();

        let broker = crate::vertex_broker::VertexBroker::start(crate::vertex_broker::VertexBrokerConfig {
            credentials_path: adc_path.clone(),
            project: "approved-e2e-proj".into(),
            location: "global".into(),
            allowed_models: std::collections::BTreeSet::from(["gemini-4-neon".to_string()]),
            upstream_base: Some(format!("http://{vertex_addr}")),
            oauth_token_url: Some(format!("http://{oauth_addr}/token")),
        })
        .await
        .unwrap();

        let models_yml = "\
providers:
  google-vertex:
    api: google-vertex
    auth: none
    headers:
      x-goog-user-project: approved-e2e-proj
    models:
      - id: gemini-4-neon
        reasoning: true
        thinking:
          mode: google-level
          efforts: [low, medium, high]
        contextWindow: 1048576
        maxTokens: 65536
";
        let mut env = std::collections::BTreeMap::new();
        env.insert("GOOGLE_APPLICATION_CREDENTIALS".into(), adc_path.display().to_string());
        env.insert("GOOGLE_CLOUD_PROJECT".into(), "approved-e2e-proj".into());
        env.insert("GOOGLE_CLOUD_LOCATION".into(), "global".into());

        let opts = crate::cli::CliOptions {
            working_dir: &work,
            prompt: "reply with ok",
            system_prompt: None,
            allowed_tools: None,
            max_turns: 2,
            model: "google-vertex/gemini-4-neon",
            mcp_config_json: None,
            session_id: None,
            resume: false,
            event_tx: None,
            image_paths: Vec::new(),
            fork: false,
            lean: true,
            effort: Some("low"),
            fast: false,
            environment: env,
            mcp_has_secrets: false,
            sensitive: false,
            rewind_to: None,
            approval: Default::default(),
            steer: Default::default(),
            omp_models: Some(models_yml.into()),
            provider_keys: Default::default(),
            readable_files: Vec::new(),
        };

        let (mut cmd, run_dir, _) = crate::vertex_broker::scope(
            broker,
            super::build_command_in(&opts, false, sessions.clone()),
        )
        .await
        .unwrap();
        let mut child = cmd.spawn().unwrap();
        {
            let mut stdin = child.stdin.take().unwrap();
            tokio::io::AsyncWriteExt::write_all(&mut stdin, b"reply with ok\n").await.unwrap();
        }
        let output = child.wait_with_output().await.unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        assert!(output.status.success(), "omp failed: status={:?}\nstdout={stdout}\nstderr={stderr}", output.status);
        assert!(stdout.contains("broker-e2e-ok!"), "expected streamed reply in omp output: {stdout}");
        assert!(!stdout.contains("ya29.synthetic-omp-e2e-access"));
        assert!(!stdout.contains("secret-e2e-never-leak"));
        assert!(!stderr.contains("ya29.synthetic-omp-e2e-access"));

        let recorded = seen.lock().unwrap().clone();
        assert_eq!(recorded.len(), 1, "expected 1 upstream Vertex call: {recorded:?}");
        assert_eq!(
            recorded[0].0,
            "/v1/projects/approved-e2e-proj/locations/global/publishers/google/models/gemini-4-neon:streamGenerateContent?alt=sse"
        );
        assert_eq!(recorded[0].1, "Bearer ya29.synthetic-omp-e2e-access");
        assert_eq!(recorded[0].2, "approved-e2e-proj");
        assert!(recorded[0].3.contains("safetySettings"), "expected injected Vertex safetySettings: {}", recorded[0].3);
        drop(run_dir);

        let sid = stdout
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find(|json| json.get("type").and_then(serde_json::Value::as_str) == Some("session"))
            .and_then(|json| json.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .expect("omp printed its session id");
        let resumed_broker = crate::vertex_broker::VertexBroker::start(crate::vertex_broker::VertexBrokerConfig {
            credentials_path: adc_path.clone(),
            project: "approved-e2e-proj".into(),
            location: "global".into(),
            allowed_models: std::collections::BTreeSet::from(["gemini-4-neon".to_string()]),
            upstream_base: Some(format!("http://{vertex_addr}")),
            oauth_token_url: Some(format!("http://{oauth_addr}/token")),
        })
        .await
        .unwrap();
        let resumed = crate::cli::CliOptions { prompt: "reply with ok again", session_id: Some(&sid), resume: true, ..opts };
        let (mut cmd, run_dir, _) = crate::vertex_broker::scope(
            resumed_broker,
            super::build_command_in(&resumed, false, sessions.clone()),
        )
        .await
        .unwrap();
        let mut child = cmd.spawn().unwrap();
        {
            let mut stdin = child.stdin.take().unwrap();
            tokio::io::AsyncWriteExt::write_all(&mut stdin, b"reply with ok again\n").await.unwrap();
        }
        let output = child.wait_with_output().await.unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        assert!(output.status.success(), "resumed omp failed: status={:?}\nstdout={stdout}\nstderr={stderr}", output.status);
        assert!(stdout.contains("broker-e2e-ok!"), "expected streamed reply in resumed omp output: {stdout}");

        let recorded = seen.lock().unwrap().clone();
        assert_eq!(recorded.len(), 2, "expected 2 upstream Vertex calls: {recorded:?}");
        assert_eq!(recorded[1].0, recorded[0].0);
        assert_eq!(recorded[1].1, "Bearer ya29.synthetic-omp-e2e-access");
        assert!(recorded[1].3.contains("broker-e2e-ok!"), "expected the resumed call to carry the first reply: {}", recorded[1].3);

        drop(run_dir);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn prepare_run_dir_merges_existing_config_yml_and_verifies_world_mcp_in_rpc_state() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("loka-omp-mcp-{}", uuid::Uuid::new_v4().simple()));
        let work = base.join("work");
        let sessions = base.join("sessions");
        let source = base.join("host-omp-config");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("config.yml"), "defaultThinkingLevel: high\nmcp:\n  renderMarkdownResults: false\n").unwrap();

        let mcp_json = serde_json::json!({
            "mcpServers": {
                "world": { "command": "/bin/loka-agent", "args": ["mcp", "runner"] },
                "cosign": { "command": "/bin/loka-agent", "args": ["mcp-shim", "cosign"] },
                "slack": { "command": "/bin/loka-agent", "args": ["mcp-shim", "slack"] }
            }
        })
        .to_string();
        let make_opts = |sid: Option<&'static str>, resume: bool, lean: bool, sys: Option<&'static str>| crate::cli::CliOptions {
            working_dir: &work,
            prompt: "[instructions updated]\nhello",
            system_prompt: sys,
            allowed_tools: None,
            max_turns: 0,
            model: "google-vertex/gemini-4-neon",
            mcp_config_json: Some(mcp_json.clone()),
            mcp_has_secrets: false,
            session_id: sid,
            resume,
            fork: false,
            rewind_to: None,
            lean,
            approval: crate::cli::Approval::Auto,
            effort: None,
            fast: false,
            environment: std::collections::BTreeMap::new(),
            provider_keys: std::collections::BTreeMap::new(),
            omp_models: None,
            image_paths: Vec::new(),
            readable_files: Vec::new(),
            sensitive: false,
            event_tx: None,
            steer: crate::cli::SteerSlot::default(),
        };

        let dir = super::prepare_run_dir_from(&make_opts(Some("sess-1"), true, true, Some("Updated")), &source)
            .await
            .expect("existing host config.yml must merge cleanly instead of failing with EEXIST");
        let merged_cfg: serde_yaml::Value = serde_yaml::from_str(&std::fs::read_to_string(dir.path().join("config.yml")).unwrap()).unwrap();
        assert_eq!(merged_cfg["defaultThinkingLevel"].as_str(), Some("high"));
        assert_eq!(merged_cfg["mcp"]["renderMarkdownResults"].as_bool(), Some(false));
        assert_eq!(merged_cfg["mcp"]["enableProjectConfig"].as_bool(), Some(false));
        let timeout_ms = merged_cfg["mcp"]["startupTimeoutMs"].as_u64().unwrap();
        assert_eq!(timeout_ms, super::DEFAULT_MCP_STARTUP_TIMEOUT_MS);
        assert!(timeout_ms >= 30_000);
        assert!(super::state_world_mcp_check(&serde_json::json!({
            "dumpTools": [{"name": "mcp__slack_search"}, {"name": "mcp__world_list_agents"}]
        }))
        .is_ok());
        assert!(super::state_world_mcp_check(&serde_json::json!({
            "dumpTools": [{"name": "bash"}, {"name": "read"}],
            "systemPrompt": ["## MCP Tool Routes\n- \"my_quest\" -> `xd://mcp__world_my_quest`"]
        }))
        .is_ok());
        let missing_lean = super::state_world_mcp_check(&serde_json::json!({
            "dumpTools": [{"name": "mcp__cosign_sign"}, {"name": "mcp__slack_search"}]
        }))
        .unwrap_err();
        assert!(missing_lean.contains("world") && missing_lean.contains("cosign") && missing_lean.contains("slack"), "{missing_lean}");
        let missing_quick = super::state_world_mcp_check(&serde_json::json!({
            "dumpTools": [{"name": "bash"}],
            "systemPrompt": ["## MCP Tool Routes\n- \"search\" -> `xd://mcp__slack_search`"]
        }))
        .unwrap_err();
        assert!(missing_quick.contains("world") && missing_quick.contains("slack"), "{missing_quick}");

        let counter = base.join("attempts");
        let fake_omp = base.join("fake-omp");
        std::fs::write(
            &fake_omp,
            format!(
                "#!/bin/sh\nCOUNT=$(cat {0} 2>/dev/null || echo 0)\nCOUNT=$((COUNT + 1))\necho $COUNT > {0}\nread line\nif [ \"$COUNT\" -lt \"$FAKE_WORLD_ON_ATTEMPT\" ]; then\n  printf '%s\\n' '{{\"type\":\"response\",\"id\":\"state\",\"command\":\"get_state\",\"success\":true,\"data\":{{\"sessionId\":\"s-1\",\"dumpTools\":[{{\"name\":\"mcp__cosign_sign\"}},{{\"name\":\"mcp__slack_search\"}}]}}}}'\nelse\n  printf '%s\\n' '{{\"type\":\"response\",\"id\":\"state\",\"command\":\"get_state\",\"success\":true,\"data\":{{\"sessionId\":\"s-1\",\"dumpTools\":[{{\"name\":\"mcp__cosign_sign\"}},{{\"name\":\"mcp__slack_search\"}},{{\"name\":\"mcp__world_start_task\"}}]}}}}'\nfi\nsleep 30\n",
                counter.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake_omp, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut fail_opts = make_opts(Some("s-1"), true, true, Some("Updated rules"));
        fail_opts.environment.insert("FAKE_WORLD_ON_ATTEMPT".into(), "99".into());
        let err = super::spawn_rpc_checked_with_program(&fake_omp.to_string_lossy(), &fail_opts, sessions.clone(), "test-fail-closed")
            .await
            .err()
            .expect("omp launching with only cosign and slack must fail closed instead of caching a world-less session");
        let msg = format!("{err:#}");
        assert!(msg.contains("world") && msg.contains("cosign") && msg.contains("slack"), "{msg}");
        assert_eq!(std::fs::read_to_string(&counter).unwrap().trim(), "2", "should retry once before failing closed");

        let _ = std::fs::remove_file(&counter);
        let mut recover_opts = make_opts(Some("s-1"), true, true, Some("Updated rules"));
        recover_opts.environment.insert("FAKE_WORLD_ON_ATTEMPT".into(), "2".into());
        let recovered = super::spawn_rpc_checked_with_program(&fake_omp.to_string_lossy(), &recover_opts, sessions.clone(), "test-retry-recovers")
            .await
            .expect("second attempt with world MCP mounted must succeed");
        assert_eq!(recovered.session_id.as_deref(), Some("s-1"));
        assert_eq!(std::fs::read_to_string(&counter).unwrap().trim(), "2");
        recovered.shutdown().await;

        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
pub(crate) fn parse_contract_stream(lines: &[String]) -> (Vec<StreamEvent>, Option<String>, crate::cli::Usage) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut reader = Reader::default();
    for line in lines {
        if let Ok(json) = serde_json::from_str::<Value>(line) {
            reader.feed(&json, Some(&tx));
        }
    }
    drop(tx);
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    (events, reader.session_id, reader.totals.usage)
}

#[cfg(all(test, unix))]
pub(crate) fn contract_mount_world_mcp(mcp_json: &str) -> Result<String> {
    let built = run_mcp_json(Some(mcp_json), &std::collections::BTreeSet::new())?;
    validate_run_mcp(Some(mcp_json), built.as_deref())?;
    Ok(built.unwrap_or_default())
}
