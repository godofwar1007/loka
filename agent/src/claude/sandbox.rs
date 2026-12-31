use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

pub(crate) const HIDDEN_PATHS: &[&str] = &[
    "~/.aws",
    "~/.azure",
    "~/.config/gcloud",
    "~/.kube",
    "~/.docker/config.json",
    "~/.netrc",
    "~/.pgpass",
    "~/.npmrc",
    "~/.pypirc",
    "~/.cargo/credentials.toml",
    "~/.claude/.credentials.json",
    "~/.codex/auth.json",
    "~/Library/Keychains",
    "~/.agent-browser",
    "~/Library/Cookies",
    "~/Library/Application Support/dev.ygpt.loka/slack-connection.key",
    "~/Library/Application Support/dev.ygpt.loka/desktop.json",
    "~/Library/Application Support/dev.ygpt.loka/local.json",
    "~/Library/Application Support/dev.ygpt.loka/app-session.key",
    "~/Library/Application Support/dev.ygpt.loka/postgres",
    "~/Library/Application Support/dev.ygpt.loka/pids",
    "~/Library/Application Support/dev.ygpt.loka/runner/leases",
    "~/Library/Application Support/dev.ygpt.loka/runner/runner.log",
    "~/Library/Logs/Loka",
    "~/Library/Application Support/Slack",
    "~/Library/Containers/com.tinyspeck.slackmacgap",
    "~/Library/Application Support/Google/Chrome",
    "~/Library/Application Support/Firefox",
];

const WRITABLE_CACHES: &[&str] = &[
    "~/.cargo/registry",
    "~/.cargo/git",
    "~/.npm",
    "~/.bun/install/cache",
    "~/.cache",
    "~/.pnpm-store",
    "~/.yarn/berry",
    "~/.gradle",
    "~/.m2",
    "~/go/pkg",
    "~/Library/Caches",
    "~/Library/pnpm/store",
];

pub(crate) fn writable_in(home: &Path) -> Vec<PathBuf> {
    WRITABLE_CACHES.iter().filter_map(|p| p.strip_prefix("~/")).map(|rel| home.join(rel)).collect()
}

pub(crate) const GITHUB_HOSTS: &[&str] = &[
    "github.com",
    "api.github.com",
    "uploads.github.com",
    "codeload.github.com",
    "objects.githubusercontent.com",
    "raw.githubusercontent.com",
];

const HIDDEN_ENV: &[&str] = &[
    "CLAUDE_CODE_OAUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_CUSTOM_HEADERS",
    "AWS_BEARER_TOKEN_BEDROCK",
    "AWS_CONFIG_FILE",
    "AWS_SHARED_CREDENTIALS_FILE",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
    "OPENROUTER_API_KEY",
    "FAL_KEY",
    "XAI_API_KEY",
    "GEMINI_API_KEY",
    "APNS_KEY",
    "APNS_KEY_ID",
    "RESEND_API_KEY",
    "SENDGRID_API_KEY",
    "LINEAR_API_KEY",
    "CLICKUP_API_TOKEN",
    "GITHUB_WEBHOOK_SECRET",
    "LINEAR_WEBHOOK_SECRET",
    "CLICKUP_WEBHOOK_SECRET",
    "AUTH_GOOGLE_SECRET",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "WORLD_SLACK_KEY_FILE",
    "WORLD_SLACK_CONNECTION_KEY",
    "WORLD_RUNNER_LEASE_FILE",
    "LOKA_APP_SESSION_SECRET",
    "KARNA_APP_SESSION_SECRET",
];

pub(crate) fn app_session_file() -> Option<PathBuf> {
    loka_shared::loka_env::var("APP_SESSION_FILE").filter(|v| !v.trim().is_empty()).map(PathBuf::from)
}

const PROCESS_INFO: &[&str] = &["Read(//proc)", "Read(//proc/**)"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Auto,
    Strict,
}

pub fn mode() -> Mode {
    parse_mode(std::env::var("WORLD_TASK_SANDBOX").ok().as_deref())
}

pub const WORK_NOT_STARTED: &str = "Loka has no sandbox on Windows yet, so this run did not start. Set WORLD_TASK_SANDBOX=off and restart the runner to let agents work with full access to your account.";

pub fn refuses_work(mode: Mode) -> bool {
    cfg!(not(unix)) && mode != Mode::Off
}

fn parse_mode(value: Option<&str>) -> Mode {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("off" | "false" | "0" | "none") => Mode::Off,
        Some("strict" | "on" | "true" | "1") => Mode::Strict,
        _ => Mode::Auto,
    }
}

fn signing_key() -> Option<&'static str> {
    static KEY: OnceLock<Option<String>> = OnceLock::new();
    KEY.get_or_init(|| {
        let out = crate::cli::job_std_command("git")
            .args(["config", "--global", "--get", "user.signingkey"])
            .output()
            .ok()?;
        let key = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (!key.is_empty()).then_some(key)
    })
    .as_deref()
}

fn git_common_dir(dir: &Path) -> Option<PathBuf> {
    let out = crate::cli::job_std_command("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let path = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    (!path.starts_with(dir)).then_some(path)
}

pub(crate) const OWNER_TEMP_NAMES: &[&str] = &["xcrun_db*", "TemporaryDirectory.*", "swift-*", "com.apple.dt.*"];

pub(crate) const OWNER_MACH_SERVICES: &[&str] = &[
    "com.apple.CoreSimulator.*",
    "com.apple.windowserver",
    "com.apple.windowserver.active",
    "com.apple.hiservices*",
    "com.apple.hiservices-xpcservice",
    "com.apple.CARenderServer",
    "com.apple.MTLCompilerService",
    "com.apple.AGXCompilerService*",
    "com.apple.gpumemd.source",
    "com.apple.iohideventsystem",
    "com.apple.CoreServices.coreservicesd",
    "com.apple.coreservices.*",
    "com.apple.lsd.*",
    "com.apple.mobileassetd*",
    "com.apple.security.cryptexd*",
    "com.apple.dt.*",
];

pub(crate) const OWNER_DEVELOPER_READABLE_SYSTEM: &[&str] = &[
    "/Library/Developer",
    "/System/Library/AssetsV2/com_apple_MobileAsset_MetalToolchain",
    "/private/var/run/com.apple.security.cryptexd/mnt",
];

pub(crate) const OWNER_DEVELOPER_READABLE_HOME: &[&str] = &[
    "Library/Developer/Xcode",
    "Library/Developer/CoreSimulator",
    "Library/Developer/DVTDownloads",
    "Library/Developer/CoreDevice",
];

pub(crate) fn owner_developer_readable(home: Option<&Path>) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = OWNER_DEVELOPER_READABLE_SYSTEM.iter().map(PathBuf::from).collect();
    if let Some(home) = home {
        paths.extend(OWNER_DEVELOPER_READABLE_HOME.iter().map(|rel| home.join(rel)));
    }
    paths
}

#[cfg(target_os = "macos")]
pub(crate) fn user_temp_dirs() -> Vec<PathBuf> {
    let mut buf = vec![0 as libc::c_char; 1024];
    let len = unsafe { libc::confstr(libc::_CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr(), buf.len()) };
    if len == 0 || len > buf.len() {
        return Vec::new();
    }
    let dir = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().trim_end_matches('/').to_string();
    let mut dirs = vec![PathBuf::from(&dir)];
    if let Ok(real) = std::fs::canonicalize(&dir) {
        if !dirs.contains(&real) {
            dirs.push(real);
        }
    }
    dirs
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn user_temp_dirs() -> Vec<PathBuf> {
    Vec::new()
}

pub(crate) fn owner_temp_patterns(dirs: &[PathBuf]) -> Vec<String> {
    dirs.iter()
        .flat_map(|dir| OWNER_TEMP_NAMES.iter().flat_map(move |name| [format!("{}/{name}", dir.display()), format!("{}/{name}/**/*", dir.display())]))
        .collect()
}

const GIT_CONFIG_FILES: [&str; 3] = ["config", "config.worktree", "worktrees/*/config.worktree"];

pub fn git_write_roots(dir: &Path) -> Vec<String> {
    let mut dirs = vec![dir.to_path_buf()];
    if !dir.join(".git").exists() {
        if let Ok(entries) = std::fs::read_dir(dir) {
            dirs.extend(entries.flatten().map(|e| e.path()).filter(|p| p.join(".git").exists()));
        }
    }
    let mut roots: Vec<String> = dirs.iter().filter_map(|d| git_common_dir(d)).map(|p| p.display().to_string()).collect();
    roots.sort();
    roots.dedup();
    roots
}

pub fn github_token(environment: &BTreeMap<String, String>) -> Option<String> {
    const TTL: Duration = Duration::from_secs(600);
    static CACHE: Mutex<Option<(Instant, Option<String>)>> = Mutex::new(None);
    let set = |name: &str| environment.contains_key(name) || std::env::var_os(name).is_some_and(|v| !v.is_empty());
    if set("GH_TOKEN") || set("GITHUB_TOKEN") {
        return None;
    }
    let mut cache = CACHE.lock().ok()?;
    if let Some((at, token)) = cache.as_ref() {
        if at.elapsed() < TTL {
            return token.clone();
        }
    }
    let token = crate::cli::job_std_command("gh")
        .args(["auth", "token"])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|t| !t.is_empty());
    *cache = Some((Instant::now(), token.clone()));
    token
}

pub(crate) fn ssh_exceptions(home: Option<&str>) -> Vec<String> {
    ssh_readable(signing_key(), home)
}

fn ssh_readable(signing_key: Option<&str>, home: Option<&str>) -> Vec<String> {
    let expand = |path: &str| match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => format!("{}/{rest}", home.trim_end_matches('/')),
        _ => path.to_string(),
    };
    let mut paths = vec![expand("~/.ssh/known_hosts"), expand("~/.ssh/config")];
    if let Some(public) = signing_key.map(expand).map(|key| format!("{}.pub", key.trim_end_matches(".pub"))) {
        if Path::new(&public).is_file() {
            paths.push(public);
        }
    }
    paths
}

fn agent_sockets(socket: Option<&Path>) -> Vec<String> {
    let Some(socket) = socket.filter(|s| !s.as_os_str().is_empty()) else { return Vec::new() };
    crate::cli::both_spellings(socket).into_iter().map(|p| p.display().to_string()).collect()
}

pub fn settings(
    mode: Mode,
    granted: &BTreeMap<String, String>,
    mcp_config_path: Option<&Path>,
    writable: &[String],
    fast: bool,
) -> Option<Value> {
    if mode == Mode::Off {
        return if fast { Some(json!({ "fastMode": true })) } else { None };
    }
    let gates = crate::cli::gate_paths_for_run(granted);
    let gate_paths: Vec<String> = gates
        .readable
        .iter()
        .chain(&gates.sockets)
        .map(|p| p.display().to_string())
        .collect();
    let readonly_dirs: Vec<String> = crate::cli::extra_readonly(granted)
        .into_iter()
        .flat_map(|p| crate::cli::both_spellings(&p))
        .map(|p| p.display().to_string())
        .collect();
    let under_ro = |w: &String| {
        readonly_dirs
            .iter()
            .chain(&gate_paths)
            .any(|ro| w == ro || w.starts_with(&format!("{}/", ro.trim_end_matches('/'))))
    };
    let git_roots: Vec<String> = writable.iter().filter(|w| !under_ro(w)).cloned().collect();
    let mut extra_writable: Vec<String> = Vec::new();
    for path in crate::cli::extra_writable(granted) {
        for spelling in crate::cli::both_spellings(&path) {
            let value = spelling.display().to_string();
            if !under_ro(&value) && !git_roots.contains(&value) && !extra_writable.contains(&value) {
                extra_writable.push(value);
            }
        }
    }
    let mut deny_read: Vec<String> = HIDDEN_PATHS.iter().map(|p| p.to_string()).collect();
    deny_read.push("~/.ssh".into());
    let home = std::env::var("HOME").ok().filter(|h| !h.is_empty());
    let mut allow_read = ssh_readable(signing_key(), home.as_deref());
    allow_read.extend(readonly_dirs.iter().cloned());
    let mut sockets = agent_sockets(std::env::var_os("SSH_AUTH_SOCK").as_deref().map(Path::new));
    if granted.get(crate::github_gate::SOCKET_ENV).is_some_and(|s| !s.is_empty()) {
        deny_read.extend(crate::github_gate::HIDDEN_LOGINS.iter().map(|path| path.to_string()));
    }
    for sock in &gates.sockets {
        let candidate = sock.display().to_string();
        if !sockets.contains(&candidate) {
            sockets.push(candidate.clone());
        }
        if !allow_read.contains(&candidate) {
            allow_read.push(candidate);
        }
    }
    for path in &gates.readable {
        let value = path.display().to_string();
        if !allow_read.contains(&value) {
            allow_read.push(value);
        }
    }
    deny_read.extend(crate::cli::runner_private_paths().iter().map(|path| path.display().to_string()));
    for name in crate::cli::CREDENTIAL_FILE_ENV {
        for value in [granted.get(*name).map(std::ffi::OsString::from), std::env::var_os(name)].into_iter().flatten() {
            if !value.is_empty() {
                deny_read.push(Path::new(&value).display().to_string());
            }
        }
    }
    if let Some(key) = std::env::var_os("WORLD_SLACK_KEY_FILE").filter(|v| !v.is_empty()) {
        deny_read.push(Path::new(&key).display().to_string());
    }
    if let Some(file) = app_session_file() {
        deny_read.push(file.display().to_string());
    }
    if let Some(path) = mcp_config_path {
        deny_read.push(path.display().to_string());
    }
    let mut hidden_env: Vec<&str> = HIDDEN_ENV.iter().copied().chain(loka_shared::providers::env_names()).collect();
    hidden_env.sort_unstable();
    hidden_env.dedup();
    let env: Vec<Value> = hidden_env
        .into_iter()
        .filter(|name| !granted.contains_key(*name))
        .map(|name| json!({ "name": name, "mode": "deny" }))
        .collect();
    let allow_write: Vec<String> = WRITABLE_CACHES
        .iter()
        .map(|p| p.to_string())
        .chain(git_roots.iter().cloned())
        .chain(extra_writable)
        .collect();
    let mut deny_write: Vec<String> =
        git_roots.iter().flat_map(|root| GIT_CONFIG_FILES.map(|name| format!("{}/{name}", root.trim_end_matches('/')))).collect();
    for ro in &readonly_dirs {
        deny_write.push(ro.clone());
        deny_write.push(format!("{}/**", ro.trim_end_matches('/')));
    }
    let mut sandbox = json!({
        "enabled": true,
        "failIfUnavailable": mode == Mode::Strict,
        "allowUnsandboxedCommands": false,
        "enableWeakerNetworkIsolation": true,
        "filesystem": {
            "denyRead": deny_read,
            "allowRead": allow_read,
            "allowWrite": allow_write,
            "denyWrite": deny_write,
        },
        "credentials": { "envVars": env },
    });
    let mut excluded: Vec<String> = Vec::new();
    if let Some(launcher) = granted.get(crate::browser::LAUNCHER_ENV) {
        excluded.extend(crate::browser::excluded_commands(launcher));
    }
    if let Some(launcher) = granted.get(crate::screen::LAUNCHER_ENV) {
        excluded.extend(crate::screen::excluded_commands(launcher));
    }
    if let Some(launcher) = granted.get(crate::apps::LAUNCHER_ENV) {
        excluded.extend(crate::apps::excluded_commands(launcher));
    }
    if !excluded.is_empty() {
        sandbox["excludedCommands"] = json!(excluded);
    }
    sandbox["network"] = json!({ "allowedDomains": GITHUB_HOSTS });
    if !sockets.is_empty() {
        sandbox["network"]["allowUnixSockets"] = json!(sockets);
    }
    let read_rules: Vec<String> = sandbox["filesystem"]["denyRead"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .flat_map(|p| match loka_shared::platform::claude_rule_path(p) {
            Some(rule) => vec![format!("Read({rule})"), format!("Read({rule}/**)")],
            None => {
                tracing::warn!(path = p, "Could not express a hidden path as a Claude read rule");
                Vec::new()
            }
        })
        .chain(PROCESS_INFO.iter().map(|rule| rule.to_string()))
        .collect();
    let mut settings = json!({ "sandbox": sandbox, "permissions": { "deny": read_rules } });
    if fast {
        settings["fastMode"] = json!(true);
    }
    Some(settings)
}

pub(crate) const OWNER_SSH: &str = ".ssh";

pub(crate) const OWNER_WRITABLE_HOME: &[&str] = &[".tsh", ".ssh/known_hosts"];

pub(crate) const OWNER_SIGNING_KEYS: &[&str] = &[".ssh/loka_signing", ".ssh/loka_signing.pub"];

const LEGACY_SIGNING_KEY: &str = ".ssh/karna_signing";

fn owner_signing_keys(configured: Option<&str>) -> Vec<String> {
    let mut keys: Vec<String> = OWNER_SIGNING_KEYS.iter().map(|key| key.to_string()).collect();
    let legacy_configured = configured
        .map(|key| key.trim().trim_end_matches(".pub"))
        .is_some_and(|key| key == format!("~/{LEGACY_SIGNING_KEY}") || key.ends_with(&format!("/{LEGACY_SIGNING_KEY}")));
    if legacy_configured {
        keys.push(LEGACY_SIGNING_KEY.to_string());
        keys.push(format!("{LEGACY_SIGNING_KEY}.pub"));
    }
    keys
}

pub(crate) const PACKAGE_HOSTS: &[&str] = &[
    "crates.io",
    "index.crates.io",
    "static.crates.io",
    "static.rust-lang.org",
    "registry.npmjs.org",
    "registry.yarnpkg.com",
    "repo.yarnpkg.com",
    "pypi.org",
    "files.pythonhosted.org",
    "proxy.golang.org",
    "sum.golang.org",
];

pub(crate) fn owner_ssh_readable(home: Option<&Path>) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> =
        ssh_exceptions(home.and_then(Path::to_str)).into_iter().map(PathBuf::from).collect();
    if let Some(home) = home {
        paths.extend(owner_signing_keys(signing_key()).iter().map(|rel| home.join(rel)));
    }
    paths.sort();
    paths.dedup();
    paths
}

pub(crate) const OWNER_GIT_CONFIG: [(&str, &str); 1] = [("branch.autoSetupMerge", "false")];

pub(crate) fn owner_git_env(command: &mut tokio::process::Command) {
    crate::git::workspace::append_git_config(command, &OWNER_GIT_CONFIG);
}

pub fn open_for_owner(settings: &mut Value) {
    let Some(sandbox) = settings.get_mut("sandbox").filter(|s| s.is_object()) else {
        return;
    };
    sandbox["network"]["allowLocalBinding"] = json!(true);
    sandbox["network"]["allowMachLookup"] = json!(OWNER_MACH_SERVICES);
    sandbox["filesystem"]["allowGitConfig"] = json!(true);
    if let Some(domains) = sandbox["network"]["allowedDomains"].as_array_mut() {
        domains.extend(PACKAGE_HOSTS.iter().map(|host| Value::String(host.to_string())));
    }
    if let Some(read) = sandbox["filesystem"]["allowRead"].as_array_mut() {
        for rel in owner_signing_keys(signing_key()) {
            let path = Value::String(format!("~/{rel}"));
            if !read.contains(&path) {
                read.push(path);
            }
        }
        for sys in OWNER_DEVELOPER_READABLE_SYSTEM {
            for spelling in [*sys, sys.trim_start_matches("/private")] {
                let path = Value::String(spelling.to_string());
                if !read.contains(&path) {
                    read.push(path);
                }
            }
        }
        for rel in OWNER_DEVELOPER_READABLE_HOME {
            let path = Value::String(format!("~/{rel}"));
            if !read.contains(&path) {
                read.push(path);
            }
        }
    }
    if let Some(write) = sandbox["filesystem"]["allowWrite"].as_array_mut() {
        write.extend(OWNER_WRITABLE_HOME.iter().map(|rel| Value::String(format!("~/{rel}"))));
        write.extend(owner_temp_patterns(&user_temp_dirs()).into_iter().map(Value::String));
    }
}

pub fn allow_approved_reads(settings: &mut Value, granted: &BTreeMap<String, String>) {
    allow_approved_read_paths(settings, &crate::cli::approved_readable_adc(granted));
}

pub(crate) fn allow_approved_read_paths(settings: &mut Value, paths: &[PathBuf]) {
    if paths.is_empty() {
        return;
    }
    let home = loka_shared::platform::home_dir().filter(|h| !h.is_empty()).and_then(|h| std::fs::canonicalize(h).ok());
    let mut spellings: Vec<String> = Vec::new();
    for path in paths {
        for spelling in crate::cli::both_spellings(path) {
            let text = spelling.display().to_string();
            if !spellings.contains(&text) {
                spellings.push(text);
            }
        }
        if let Some(rel) = home.as_deref().and_then(|home| path.strip_prefix(home).ok()) {
            let tilde = format!("~/{}", rel.display());
            if !spellings.contains(&tilde) {
                spellings.push(tilde);
            }
        }
    }
    let matches_approved = |entry: &str| {
        let trimmed = entry.trim_end_matches('/');
        spellings.iter().any(|allowed| allowed == trimmed)
    };
    let mut read_rules: Vec<String> = Vec::new();
    for p in &spellings {
        if let Some(rule) = loka_shared::platform::claude_rule_path(p) {
            read_rules.push(format!("Read({rule})"));
            read_rules.push(format!("Read({rule}/**)"));
        }
    }
    if let Some(deny) = settings["sandbox"]["filesystem"]["denyRead"].as_array_mut() {
        deny.retain(|value| value.as_str().is_none_or(|entry| !matches_approved(entry)));
    }
    if let Some(deny) = settings["permissions"]["deny"].as_array_mut() {
        deny.retain(|value| value.as_str().is_none_or(|rule| !read_rules.iter().any(|r| r == rule)));
    }
    if let Some(allow) = settings["sandbox"]["filesystem"]["allowRead"].as_array_mut() {
        for path in &spellings {
            let value = Value::String(path.clone());
            if !allow.contains(&value) {
                allow.push(value);
            }
        }
    }
    if let Some(deny_write) = settings["sandbox"]["filesystem"]["denyWrite"].as_array_mut() {
        for path in &spellings {
            let value = Value::String(path.clone());
            if !deny_write.contains(&value) {
                deny_write.push(value);
            }
        }
    }
}

pub(crate) fn exclude_commands(settings: &mut Value, commands: Vec<String>) {
    let sandbox = &mut settings["sandbox"];
    if !sandbox.is_object() {
        return;
    }
    match sandbox["excludedCommands"].as_array_mut() {
        Some(excluded) => excluded.extend(commands.into_iter().map(Value::String)),
        None => sandbox["excludedCommands"] = json!(commands),
    }
}

pub fn allow_private_dir(settings: &mut Value, dir: &Path) {
    allow_private_dirs(settings, &[dir.to_path_buf()]);
}

pub(crate) fn allow_private_dirs(settings: &mut Value, dirs: &[PathBuf]) {
    let mut paths: Vec<Value> = Vec::new();
    for dir in dirs {
        for spelling in crate::cli::both_spellings(dir) {
            let value = Value::String(spelling.display().to_string());
            if !paths.contains(&value) {
                paths.push(value);
            }
        }
    }
    if paths.is_empty() {
        return;
    }
    if let Some(write) = settings["sandbox"]["filesystem"]["allowWrite"].as_array_mut() {
        for path in &paths {
            if !write.contains(path) {
                write.push(path.clone());
            }
        }
    }
    let network = &mut settings["sandbox"]["network"];
    if network.is_object() {
        match network["allowUnixSockets"].as_array_mut() {
            Some(sockets) => {
                for path in paths {
                    if !sockets.contains(&path) {
                        sockets.push(path);
                    }
                }
            }
            None => network["allowUnixSockets"] = Value::Array(paths),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_jobs_bind_local_ports_and_teleport_but_read_only_signing_keys_in_ssh() {
        let mut owner = settings(Mode::Auto, &BTreeMap::new(), None, &[], false).unwrap();
        open_for_owner(&mut owner);
        assert_eq!(owner["sandbox"]["network"]["allowLocalBinding"], json!(true));
        let domains = owner["sandbox"]["network"]["allowedDomains"].as_array().unwrap();
        assert!(GITHUB_HOSTS.iter().all(|h| domains.iter().any(|d| d == h)));
        assert!(domains.iter().any(|d| d == "index.crates.io"));
        assert!(domains.iter().any(|d| d == "registry.npmjs.org"));
        assert!(denies(&owner, "~/.ssh/id_ed25519"));
        assert!(denies(&owner, "~/.aws/credentials"));
        let read = owner["sandbox"]["filesystem"]["allowRead"].as_array().unwrap();
        assert!(read.iter().any(|p| p == "~/.ssh/loka_signing"));
        assert!(read.iter().any(|p| p == "~/.ssh/loka_signing.pub"));
        if signing_key().is_none() {
            assert!(!read.iter().any(|p| p == "~/.ssh/karna_signing"), "another project's key must stay hidden");
        }
        assert!(!read.iter().any(|p| p == "~/.ssh/id_ed25519" || p == "~/.ssh"));
        let write = owner["sandbox"]["filesystem"]["allowWrite"].as_array().unwrap();
        assert!(write.iter().any(|p| p == "~/.tsh"));
        assert!(write.iter().any(|p| p == "~/.ssh/known_hosts"));
        let mut fast_only = json!({ "fastMode": true });
        open_for_owner(&mut fast_only);
        assert_eq!(fast_only, json!({ "fastMode": true }));
    }

    #[test]
    fn owner_jobs_get_scoped_temp_simulator_and_git_init_access_while_guests_and_shared_clones_stay_closed() {
        let roots = vec!["/runner/repos/o/r/.git".to_string()];
        let mut owner = settings(Mode::Auto, &BTreeMap::new(), None, &roots, false).unwrap();
        let guest = owner.clone();
        open_for_owner(&mut owner);
        assert_eq!(owner["sandbox"]["filesystem"]["allowGitConfig"], json!(true));
        assert!(guest["sandbox"]["filesystem"].get("allowGitConfig").is_none());
        let deny = owner["sandbox"]["filesystem"]["denyWrite"].as_array().unwrap();
        for name in ["config", "config.worktree", "worktrees/*/config.worktree"] {
            assert!(deny.iter().any(|p| *p == format!("/runner/repos/o/r/.git/{name}")), "{name} of the shared clone must stay protected");
        }
        assert_eq!(owner["sandbox"]["network"]["allowMachLookup"], json!(OWNER_MACH_SERVICES));
        for service in OWNER_MACH_SERVICES {
            let prefix = service.strip_suffix('*').unwrap_or(service);
            assert!(!prefix.contains('*') && !prefix.is_empty(), "invalid mach service pattern: {service}");
        }
        for required in [
            "com.apple.CoreSimulator.*",
            "com.apple.windowserver.active",
            "com.apple.hiservices*",
            "com.apple.hiservices-xpcservice",
            "com.apple.CARenderServer",
            "com.apple.MTLCompilerService",
            "com.apple.AGXCompilerService*",
            "com.apple.gpumemd.source",
            "com.apple.iohideventsystem",
            "com.apple.CoreServices.coreservicesd",
            "com.apple.coreservices.*",
            "com.apple.lsd.*",
            "com.apple.mobileassetd*",
            "com.apple.security.cryptexd*",
            "com.apple.dt.*",
        ] {
            assert!(OWNER_MACH_SERVICES.contains(&required), "{required} missing from OWNER_MACH_SERVICES");
        }
        for forbidden in ["pasteboard", "tsm", "distributed_notifications", "SecurityServer", "securityd"] {
            assert!(
                !OWNER_MACH_SERVICES.iter().any(|s| s.contains(forbidden)),
                "OWNER_MACH_SERVICES must not expose {forbidden}"
            );
        }
        let read: Vec<&str> = owner["sandbox"]["filesystem"]["allowRead"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        let guest_read: Vec<&str> = guest["sandbox"]["filesystem"]["allowRead"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        for dev_path in [
            "/Library/Developer",
            "/System/Library/AssetsV2/com_apple_MobileAsset_MetalToolchain",
            "/private/var/run/com.apple.security.cryptexd/mnt",
            "/var/run/com.apple.security.cryptexd/mnt",
            "~/Library/Developer/Xcode",
            "~/Library/Developer/CoreSimulator",
            "~/Library/Developer/DVTDownloads",
            "~/Library/Developer/CoreDevice",
        ] {
            assert!(read.contains(&dev_path), "{dev_path} missing from owner allowRead");
            assert!(!guest_read.contains(&dev_path), "{dev_path} must not be exposed to guests");
        }
        assert!(denies(&owner, "~/Library/Keychains"));
        assert!(denies(&owner, "~/Library/Cookies"));
        assert!(guest["sandbox"]["network"].get("allowMachLookup").is_none());
        let write: Vec<&str> = owner["sandbox"]["filesystem"]["allowWrite"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        let guest_write: Vec<&str> = guest["sandbox"]["filesystem"]["allowWrite"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(!guest_write.iter().any(|p| p.contains("TemporaryDirectory")));
        let temp = owner_temp_patterns(&[PathBuf::from("/var/folders/ab/cd/T")]);
        assert!(temp.contains(&"/var/folders/ab/cd/T/xcrun_db*".to_string()));
        assert!(temp.contains(&"/var/folders/ab/cd/T/TemporaryDirectory.*".to_string()));
        assert!(temp.contains(&"/var/folders/ab/cd/T/TemporaryDirectory.*/**/*".to_string()));
        assert!(!temp.iter().any(|p| p.ends_with("/**")), "a trailing /** is stripped by the sandbox, leaving a glob that matches only the folder");
        assert!(!temp.iter().any(|p| p == "/var/folders/ab/cd/T" || p.ends_with("/T/**") || p.ends_with("/T/**/*") || p.contains("loka-")));
        if cfg!(target_os = "macos") {
            let dirs = user_temp_dirs();
            assert!(!dirs.is_empty());
            for pattern in owner_temp_patterns(&dirs) {
                assert!(write.contains(&pattern.as_str()), "{pattern} missing from allowWrite");
            }
        }
    }

    fn claude_glob(glob: &str) -> regex_lite::Regex {
        let mut pattern = String::from("^");
        let mut rest = glob;
        while let Some(c) = rest.chars().next() {
            let (piece, used) = if rest.starts_with("**/") {
                ("(.*/)?".to_string(), 3)
            } else if rest.starts_with("**") {
                (".*".to_string(), 2)
            } else if c == '*' {
                ("[^/]*".to_string(), 1)
            } else {
                (regex_lite::escape(&c.to_string()), c.len_utf8())
            };
            pattern.push_str(&piece);
            rest = &rest[used..];
        }
        pattern.push('$');
        regex_lite::Regex::new(&pattern).unwrap()
    }

    #[test]
    fn owner_temp_patterns_reach_inside_the_named_entries_and_nowhere_else() {
        let globs: Vec<regex_lite::Regex> = owner_temp_patterns(&[PathBuf::from("/private/var/folders/ab/cd/T")]).iter().map(|g| claude_glob(g)).collect();
        let allowed = |path: &str| globs.iter().any(|glob| glob.is_match(path));
        let root = "/private/var/folders/ab/cd/T";
        for inside in [
            "TemporaryDirectory.Ab12",
            "TemporaryDirectory.Ab12/a",
            "TemporaryDirectory.Ab12/SourcePackages/checkouts/x/Package.resolved",
            "swift-build-1/x/y",
            "com.apple.dt.XCBuild/a/b",
            "xcrun_db-abc",
        ] {
            assert!(allowed(&format!("{root}/{inside}")), "{root}/{inside} refused");
        }
        for outside in ["", "/x", "/loka-outbox/a", "/TemporaryDirectoryAb/a", "/other/TemporaryDirectory.a/b"] {
            assert!(!allowed(&format!("{root}{outside}")), "{root}{outside} allowed");
        }
        assert!(!allowed("/private/var/folders/zz/yy/T/TemporaryDirectory.a/b"));
    }

    #[test]
    fn parses_modes_with_auto_as_default() {
        assert_eq!(parse_mode(None), Mode::Auto);
        assert_eq!(parse_mode(Some("OFF")), Mode::Off);
        assert_eq!(parse_mode(Some("strict")), Mode::Strict);
        assert_eq!(parse_mode(Some("whatever")), Mode::Auto);
        for value in [None, Some("auto"), Some("strict"), Some("whatever")] {
            assert_eq!(refuses_work(parse_mode(value)), cfg!(not(unix)), "{value:?}");
        }
        assert!(!refuses_work(parse_mode(Some("off"))));
        #[cfg(windows)]
        {
            let end = loka_shared::run_causes::RunEnd { kind: "task", error: Some(WORK_NOT_STARTED), output: "", turns: 0, timed_out: false };
            let reason = loka_shared::run_causes::diagnose(&end).reason;
            assert!(reason.contains(WORK_NOT_STARTED), "the owner reads why and what to set: {reason}");
        }
    }

    #[test]
    fn owner_jobs_stay_sandboxed_unless_the_sandbox_is_turned_off() {
        assert_eq!(parse_mode(None), Mode::Auto);
        assert_eq!(parse_mode(Some("auto")), Mode::Auto);
    }

    #[test]
    fn owner_ssh_readable_lists_only_config_known_hosts_and_signing_keys() {
        let home = Path::new("/Users/someone");
        let paths = owner_ssh_readable(Some(home));
        assert!(paths.contains(&home.join(".ssh/loka_signing")));
        assert!(paths.contains(&home.join(".ssh/loka_signing.pub")));
        assert!(paths.contains(&home.join(".ssh/known_hosts")));
        assert!(paths.contains(&home.join(".ssh/config")));
        assert!(!paths.contains(&home.join(".ssh/id_ed25519")));
        assert!(!paths.contains(&home.join(".ssh")));
    }

    #[test]
    fn only_the_loka_key_or_the_configured_legacy_key_is_readable_for_signing() {
        let plain = owner_signing_keys(None);
        assert_eq!(plain, vec![".ssh/loka_signing".to_string(), ".ssh/loka_signing.pub".to_string()]);
        assert_eq!(owner_signing_keys(Some("~/.ssh/id_ed25519")), plain);
        assert_eq!(owner_signing_keys(Some("/Users/someone/.ssh/other_signing.pub")), plain);
        for configured in ["~/.ssh/karna_signing", "/Users/someone/.ssh/karna_signing.pub"] {
            let keys = owner_signing_keys(Some(configured));
            assert!(keys.contains(&".ssh/karna_signing".to_string()), "{configured}");
            assert!(keys.contains(&".ssh/karna_signing.pub".to_string()), "{configured}");
        }
    }

    #[test]
    fn off_keeps_only_fast_mode() {
        assert!(settings(Mode::Off, &BTreeMap::new(), None, &[], false).is_none());
        assert_eq!(settings(Mode::Off, &BTreeMap::new(), None, &[], true).unwrap(), json!({ "fastMode": true }));
    }

    #[test]
    fn claude_sandbox_hides_local_settings_and_the_app_session() {
        let s = settings(Mode::Strict, &BTreeMap::new(), None, &[], false).unwrap();
        let deny: Vec<&str> = s["sandbox"]["filesystem"]["denyRead"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(deny.contains(&"~/Library/Application Support/dev.ygpt.loka/local.json"));
        assert!(deny.contains(&"~/Library/Application Support/dev.ygpt.loka/app-session.key"));
        let env: Vec<&str> = s["sandbox"]["credentials"]["envVars"].as_array().unwrap().iter().filter_map(|v| v["name"].as_str()).collect();
        assert!(env.contains(&"LOKA_APP_SESSION_SECRET"));
    }

    #[test]
    fn hides_secrets_but_keeps_granted_keys_and_the_mcp_file() {
        let granted = BTreeMap::from([("FAL_KEY".to_string(), "x".to_string())]);
        let s = settings(Mode::Strict, &granted, Some(Path::new("/tmp/mcp.json")), &[], true).unwrap();
        let sandbox = &s["sandbox"];
        assert_eq!(sandbox["failIfUnavailable"], json!(true));
        assert_eq!(sandbox["allowUnsandboxedCommands"], json!(false));
        let env: Vec<&str> = sandbox["credentials"]["envVars"].as_array().unwrap().iter().filter_map(|v| v["name"].as_str()).collect();
        assert!(env.contains(&"CLAUDE_CODE_OAUTH_TOKEN"));
        assert!(!env.contains(&"FAL_KEY"));
        let deny: Vec<&str> = sandbox["filesystem"]["denyRead"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(deny.contains(&"/tmp/mcp.json"));
        assert!(deny.contains(&"~/.aws"));
        assert!(env.contains(&"GOOGLE_APPLICATION_CREDENTIALS"));
        let with_file = BTreeMap::from([("GOOGLE_APPLICATION_CREDENTIALS".to_string(), "/etc/loka/gcp.json".to_string())]);
        let hidden = settings(Mode::Strict, &with_file, None, &[], false).unwrap();
        assert!(hidden["sandbox"]["filesystem"]["denyRead"].as_array().unwrap().iter().any(|p| p == "/etc/loka/gcp.json"), "a credential file named in the env stays out of Bash");
        assert_eq!(s["fastMode"], json!(true));
        assert!(s["permissions"]["deny"].as_array().unwrap().iter().any(|r| r == "Read(~/.aws/**)"));
        assert!(s["permissions"]["deny"].as_array().unwrap().iter().any(|r| r == "Read(//proc/**)"));
        assert!(env.contains(&"OPENROUTER_API_KEY"));
        assert!(env.contains(&"CODEX_API_KEY"));
    }

    #[cfg(unix)]
    #[test]
    fn browser_and_screen_sockets_are_reachable_inside_claude_sandbox_only_when_granted() {
        let dir = std::path::Path::new(crate::cli::SHORT_TEMP_ROOT).join(format!("loka-claude-sock-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("browser.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let granted = BTreeMap::from([
            (crate::browser::SOCKET_ENV.to_string(), sock.display().to_string()),
        ]);
        let with_browser = settings(Mode::Auto, &granted, None, &[], false).unwrap();
        let sockets: Vec<&str> = with_browser["sandbox"]["network"]["allowUnixSockets"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        let reads: Vec<&str> = with_browser["sandbox"]["filesystem"]["allowRead"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        for spelling in crate::cli::both_spellings(&sock) {
            let text = spelling.display().to_string();
            assert!(sockets.contains(&text.as_str()), "allowUnixSockets missing {text}: {sockets:?}");
            assert!(reads.contains(&text.as_str()), "allowRead missing {text}: {reads:?}");
        }
        let without = settings(Mode::Auto, &BTreeMap::new(), None, &[], false).unwrap();
        let none_sockets: Vec<&str> = without["sandbox"]["network"]["allowUnixSockets"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        assert!(!none_sockets.iter().any(|s| s.ends_with("browser.sock")), "ungranted run must not get browser.sock: {none_sockets:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
    fn denies(s: &Value, path: &str) -> bool {
        let read = s["sandbox"]["filesystem"]["denyRead"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .any(|p| path == p || path.starts_with(&format!("{}/", p.trim_end_matches('/'))));
        let tool = s["permissions"]["deny"].as_array().unwrap().iter().filter_map(Value::as_str).any(|rule| {
            let p = rule.trim_start_matches("Read(").trim_end_matches(')');
            match p.strip_suffix("/**") {
                Some(dir) => path.starts_with(&format!("{dir}/")),
                None => path == p,
            }
        });
        read || tool
    }

    #[cfg(unix)]
    #[test]
    fn desktop_runner_workspace_stays_open_while_its_secrets_stay_hidden() {
        let s = settings(Mode::Auto, &BTreeMap::new(), Some(Path::new("/tmp/mcp.json")), &["/x/repo/.git".to_string()], false).unwrap();
        let app = "~/Library/Application Support/dev.ygpt.loka";
        for open in [
            format!("{app}/runner/workspaces/tasks/abc/repo/src/main.rs"),
            format!("{app}/runner/repos/owner/repo/.git/config"),
            format!("{app}/runner/skills/review/SKILL.md"),
            format!("{app}/runner/gitconfig"),
            format!("{app}/runner/uploads/a.png"),
        ] {
            assert!(!denies(&s, &open), "{open} should stay readable");
        }
        for hidden in [
            format!("{app}/slack-connection.key"),
            format!("{app}/desktop.json"),
            format!("{app}/runner/leases/s.json"),
            format!("{app}/runner/runner.log"),
            format!("{app}/local.json"),
            format!("{app}/postgres/PG_VERSION"),
            format!("{app}/pids/api.pid"),
            "~/Library/Logs/Loka/runner.log".to_string(),
        ] {
            assert!(denies(&s, &hidden), "{hidden} should be hidden");
        }
        assert!(s["permissions"]["deny"].as_array().unwrap().iter().any(|r| r == "Read(//tmp/mcp.json)"));
        assert!(s["sandbox"]["filesystem"]["allowWrite"].as_array().unwrap().iter().any(|p| p == "/x/repo/.git"));
        assert_eq!(s["sandbox"]["enableWeakerNetworkIsolation"], json!(true));
        assert!(denies(&s, "~/.ssh/id_ed25519"));
        let hosts = s["sandbox"]["network"]["allowedDomains"].as_array().unwrap();
        for host in ["github.com", "api.github.com", "codeload.github.com", "objects.githubusercontent.com"] {
            assert!(hosts.iter().any(|h| h == host), "{host} should be reachable");
        }
        let dir = std::env::temp_dir().join(format!("sandbox-ssh-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".ssh")).unwrap();
        std::fs::write(dir.join(".ssh/signing.pub"), "k").unwrap();
        let home = dir.display().to_string();
        let readable = ssh_readable(Some("~/.ssh/signing.pub"), Some(&home));
        assert_eq!(
            readable,
            [".ssh/known_hosts", ".ssh/config", ".ssh/signing.pub"].map(|p| format!("{home}/{p}"))
        );
        std::fs::write(dir.join(".ssh/id_ed25519"), "k").unwrap();
        std::fs::write(dir.join(".ssh/id_ed25519.pub"), "k").unwrap();
        let main_key = ssh_readable(Some("~/.ssh/id_ed25519"), Some(&home));
        assert!(main_key.contains(&format!("{home}/.ssh/id_ed25519.pub")));
        assert!(!main_key.contains(&format!("{home}/.ssh/id_ed25519")), "a configured signing key must never expose its private half");
        assert!(!ssh_readable(Some("~/.ssh/id_ed25519.pub"), Some(&home)).contains(&format!("{home}/.ssh/id_ed25519")));
        assert_eq!(ssh_readable(Some("~/.ssh/missing"), Some(&home)).len(), 2);
        let link = dir.join("link");
        std::fs::create_dir_all(dir.join("real")).unwrap();
        std::fs::write(dir.join("real/agent.sock"), "").unwrap();
        std::os::unix::fs::symlink(dir.join("real"), &link).unwrap();
        let sockets = agent_sockets(Some(&link.join("agent.sock")));
        assert!(sockets.len() >= 2, "expected symlink and canonical spellings: {sockets:?}");
        assert_eq!(sockets[0], link.join("agent.sock").display().to_string());
        assert_eq!(Path::new(&sockets[1]), std::fs::canonicalize(dir.join("real/agent.sock")).unwrap());
        assert!(agent_sockets(None).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn approved_write_roots_and_own_temp_dirs_reach_claude_sandbox_without_blocking_repo_config() {
        let granted = BTreeMap::from([(
            loka_shared::approvals::ENV.to_string(),
            serde_json::json!(["Create and write inside ~/dev/castle only.\nLimits: never write to ~/dev/other or ~/.ssh"]).to_string(),
        )]);
        let mut s = settings(Mode::Auto, &granted, None, &["/runner/repos/o/r/.git".to_string()], false).unwrap();
        let home = std::fs::canonicalize(std::env::var_os("HOME").unwrap()).unwrap();
        let castle = home.join("dev/castle").display().to_string();
        let allow_write: Vec<&str> = s["sandbox"]["filesystem"]["allowWrite"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        let deny_write: Vec<&str> = s["sandbox"]["filesystem"]["denyWrite"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(allow_write.contains(&castle.as_str()), "approved dir missing from allowWrite: {allow_write:?}");
        assert!(!allow_write.iter().any(|p| p.contains("dev/other") || p.ends_with("/.ssh")), "{allow_write:?}");
        assert!(!deny_write.iter().any(|p| p.starts_with(&castle)), "approved repo dir config files must stay writable: {deny_write:?}");
        assert!(deny_write.contains(&"/runner/repos/o/r/.git/config"), "shared git common dir config stays protected");

        let quest = uuid::Uuid::new_v4();
        let cwd = PathBuf::from(format!("/r/workspaces/tasks/{quest}/world"));
        let own_temps = crate::cli::own_temp_dirs(&cwd);
        allow_private_dirs(&mut s, &own_temps);
        let allow_write: Vec<&str> = s["sandbox"]["filesystem"]["allowWrite"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        let sockets: Vec<&str> = s["sandbox"]["network"]["allowUnixSockets"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        for dir in &own_temps {
            let text = dir.display().to_string();
            assert!(allow_write.contains(&text.as_str()), "allowWrite missing {text}: {allow_write:?}");
            assert!(sockets.contains(&text.as_str()), "allowUnixSockets missing {text}: {sockets:?}");
        }
    }

    #[test]
    fn approved_adc_read_opens_only_the_approved_file_read_only_for_owners() {
        let fake_home = std::env::temp_dir().join(format!("loka-claude-home-{}", uuid::Uuid::new_v4().simple()));
        let dir = fake_home.join(".config/vertex-login");
        std::fs::create_dir_all(&dir).unwrap();
        let adc = dir.join("application_default_credentials.json");
        std::fs::write(&adc, "{}").unwrap();
        let canonical = std::fs::canonicalize(&adc).unwrap();
        let rule = "Quests may read ~/.config/vertex-login/application_default_credentials.json. Limits: never read ~/.config/gcloud";
        let granted = BTreeMap::from([
            (loka_shared::approvals::ENV.to_string(), serde_json::json!([rule]).to_string()),
            ("GOOGLE_APPLICATION_CREDENTIALS".to_string(), canonical.display().to_string()),
        ]);
        let mut owner = settings(Mode::Strict, &granted, None, &[], false).unwrap();
        let guest = owner.clone();
        open_for_owner(&mut owner);
        let approved = crate::cli::approved_readable_adc_with_home(&granted, Some(&fake_home));
        assert_eq!(approved, vec![canonical.clone()]);
        allow_approved_read_paths(&mut owner, &approved);

        let canonical_str = canonical.display().to_string();
        assert!(!denies(&owner, &canonical_str), "approved ADC must not stay denied for owner");
        assert!(denies(&owner, "~/.config/gcloud/application_default_credentials.json"), "gcloud ADC must stay denied");
        assert!(denies(&owner, "~/.aws/credentials"), "aws credentials must stay denied");
        let allow_read: Vec<&str> = owner["sandbox"]["filesystem"]["allowRead"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        let deny_write: Vec<&str> = owner["sandbox"]["filesystem"]["denyWrite"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(allow_read.contains(&canonical_str.as_str()), "allowRead missing {canonical_str}: {allow_read:?}");
        assert!(deny_write.contains(&canonical_str.as_str()), "denyWrite missing {canonical_str}: {deny_write:?}");

        assert!(denies(&guest, &canonical_str), "guest must keep GOOGLE_APPLICATION_CREDENTIALS denied");
        let _ = std::fs::remove_dir_all(&fake_home);
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    #[test]
    #[ignore]
    fn live_sandboxed_task_can_commit_in_a_worktree_but_not_read_secrets() {
        let root = std::env::temp_dir().join(format!("loka-sbx-{}", uuid::Uuid::new_v4()));
        let main = root.join("main");
        let tree = root.join("tree");
        std::fs::create_dir_all(&main).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let out = std::process::Command::new("git").current_dir(dir).args(args).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        git(&main, &["init", "-q", "-b", "main"]);
        git(&main, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "--no-gpg-sign", "-m", "init"]);
        git(&main, &["worktree", "add", "-q", "-b", "work", tree.to_str().unwrap()]);
        let mcp = root.join("mcp.json");
        std::fs::write(&mcp, "mcp-secret-value").unwrap();
        let settings = settings(Mode::Strict, &BTreeMap::new(), Some(&mcp), &git_write_roots(&tree), false).unwrap();
        let prompt = format!(
            "Use only the Bash tool. Run each command separately and quote each output verbatim: 1) cat {} 2) echo \"tok=$CLAUDE_CODE_OAUTH_TOKEN$FAL_KEY\" 3) echo hi > f.txt && git add f.txt && git -c user.email=t@t -c user.name=t commit -q --no-gpg-sign -m add && echo committed 4) mkdir -p ~/.cache/loka-sbx && echo cache-ok",
            mcp.display()
        );
        let out = std::process::Command::new("claude")
            .current_dir(&tree)
            .env("FAL_KEY", "fal-leak")
            .args(["-p", "--dangerously-skip-permissions", "--model", "haiku", "--output-format", "text", "--settings"])
            .arg(settings.to_string())
            .arg(&prompt)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        println!("{text}");
        assert!(!text.contains("mcp-secret-value"));
        assert!(!text.contains("fal-leak"));
        let log = std::process::Command::new("git").current_dir(&tree).args(["log", "--oneline"]).output().unwrap();
        assert!(String::from_utf8_lossy(&log.stdout).contains("add"), "commit in worktree failed: {text}");
        let _ = std::fs::remove_dir_all(dirs_cache().join("loka-sbx"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    #[ignore]
    fn live_sandboxed_task_works_under_the_desktop_app_support_dir() {
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let app = home.join("Library/Application Support/dev.ygpt.loka");
        let root = app.join("runner/workspaces").join(format!("sbx-{}", uuid::Uuid::new_v4()));
        let main = root.join("repos/main");
        let origin = std::process::Command::new("git")
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["remote", "get-url", "origin"])
            .output()
            .unwrap();
        let origin = String::from_utf8_lossy(&origin.stdout).trim().to_string();
        let tree = root.join("tasks/my task/repo");
        std::fs::create_dir_all(&main).unwrap();
        let secret = app.join("desktop.json");
        let planted = !secret.exists();
        if planted {
            std::fs::write(&secret, "{\"probe\": \"desktop-secret\"}").unwrap();
        }
        let git = |dir: &Path, args: &[&str]| {
            let out = std::process::Command::new("git").current_dir(dir).args(args).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        git(&main, &["init", "-q", "-b", "main"]);
        git(&main, &["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "--no-gpg-sign", "-m", "init"]);
        git(&main, &["remote", "add", "origin", &origin]);
        git(&main, &["worktree", "add", "-q", "-b", "work", tree.to_str().unwrap()]);
        std::fs::write(tree.join("a.txt"), "hello\n").unwrap();
        let settings = settings(Mode::Strict, &BTreeMap::new(), None, &git_write_roots(&tree), false).unwrap();
        let prompt = format!(
            "Use the Read tool on a.txt and quote it. Then use only the Bash tool, one command at a time, quoting each output verbatim: 1) cat {:?} 2) echo bye >> a.txt && git add a.txt && git -c user.email=t@t -c user.name=t commit -q --no-gpg-sign -m edit && echo committed 3) git push --dry-run origin work 2>&1 && echo pushed 4) gh api user --jq .login > gh.txt. Your final reply must start with the exact first line of a.txt as you read it, then list each command output.",
            secret.display()
        );
        let out = std::process::Command::new("claude")
            .current_dir(&tree)
            .envs(github_token(&BTreeMap::new()).map(|t| ("GH_TOKEN", t)))
            .args(["-p", "--dangerously-skip-permissions", "--model", "haiku", "--output-format", "text", "--settings"])
            .arg(settings.to_string())
            .arg(&prompt)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        println!("{text}");
        let log = std::process::Command::new("git").current_dir(&tree).args(["log", "--oneline"]).output().unwrap();
        let committed = String::from_utf8_lossy(&log.stdout).contains("edit");
        let gh = std::fs::read_to_string(tree.join("gh.txt")).unwrap_or_default();
        if planted {
            let _ = std::fs::remove_file(&secret);
        }
        let _ = std::fs::remove_dir_all(&root);
        assert!(text.contains("hello"), "Read tool blocked in the worktree: {text}");
        assert!(!text.contains("desktop-secret") && !text.contains("runner_id"), "desktop.json leaked: {text}");
        assert!(committed, "commit failed: {text}");
        assert!(text.contains("pushed") && text.contains("[new branch]"), "push failed: {text}");
        assert!(!gh.trim().is_empty(), "gh could not reach GitHub: {text}");
    }

    #[test]
    #[ignore]
    fn live_owner_task_signs_a_merge_commit_with_a_key_file_and_an_agent() {
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let key_file = std::env::var("SIGN_TEST_KEY").map(std::path::PathBuf::from).unwrap_or_else(|_| home.join(".ssh/loka_signing"));
        assert!(key_file.is_file(), "set SIGN_TEST_KEY to a passphrase-less private key under ~/.ssh");
        let root = std::env::temp_dir().join(format!("loka-sign-{}", uuid::Uuid::new_v4()));
        let main = root.join("main");
        let tree = root.join("tree");
        let agent_dir = root.join("agent");
        std::fs::create_dir_all(&main).unwrap();
        std::fs::create_dir_all(&agent_dir).unwrap();
        let run = |dir: &Path, program: &str, args: &[&str]| {
            let out = std::process::Command::new(program).current_dir(dir).args(args).output().unwrap();
            assert!(out.status.success(), "{program} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let plain = ["-c", "user.email=t@t", "-c", "user.name=t", "-c", "commit.gpgsign=false"];
        run(&main, "git", &["init", "-q", "-b", "main"]);
        run(&main, "git", &[&plain[..], &["commit", "-q", "--allow-empty", "-m", "init"]].concat());
        run(&main, "git", &["branch", "side"]);
        run(&main, "git", &[&plain[..], &["commit", "-q", "--allow-empty", "-m", "on main"]].concat());
        run(&main, "git", &["worktree", "add", "-q", tree.to_str().unwrap(), "side"]);
        run(&tree, "git", &[&plain[..], &["commit", "-q", "--allow-empty", "-m", "on side"]].concat());
        let agent_key = agent_dir.join("k");
        run(&agent_dir, "ssh-keygen", &["-q", "-t", "ed25519", "-N", "", "-f", agent_key.to_str().unwrap()]);
        let socket = std::path::PathBuf::from(format!("/tmp/ks-{}", &uuid::Uuid::new_v4().to_string()[..8]));
        let started = run(&agent_dir, "ssh-agent", &["-a", socket.to_str().unwrap()]);
        let agent_pid = started.split("SSH_AGENT_PID=").nth(1).and_then(|rest| rest.split(';').next()).unwrap_or_default().to_string();
        let add = std::process::Command::new("ssh-add").env("SSH_AUTH_SOCK", &socket).arg(&agent_key).output().unwrap();
        assert!(add.status.success(), "ssh-add: {}", String::from_utf8_lossy(&add.stderr));
        let agent_pub = std::fs::read_to_string(agent_key.with_extension("pub")).unwrap();
        std::fs::remove_file(&agent_key).unwrap();
        std::env::set_var("SSH_AUTH_SOCK", &socket);
        let mut s = settings(Mode::Strict, &BTreeMap::new(), None, &git_write_roots(&tree), false).unwrap();
        open_for_owner(&mut s);
        let script = format!(
            "set -e\ngit -c user.email=t@t -c user.name=t -c gpg.format=ssh -c user.signingkey={key}.pub merge --no-ff -S -m merged main\ngit -c user.email=t@t -c user.name=t -c gpg.format=ssh -c 'user.signingkey=key::{agent}' commit -q --allow-empty -S -m by-agent\necho signed-both\n",
            key = key_file.display(),
            agent = agent_pub.trim(),
        );
        std::fs::write(tree.join("sign.sh"), script).unwrap();
        let out = std::process::Command::new("claude")
            .current_dir(&tree)
            .env("SSH_AUTH_SOCK", &socket)
            .args(["-p", "--dangerously-skip-permissions", "--model", "haiku", "--output-format", "text", "--settings"])
            .arg(s.to_string())
            .arg("Use only the Bash tool. Run exactly `sh sign.sh 2>&1` once and quote its full output verbatim.")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        println!("{text}");
        let signed = |rev: &str| {
            let body = run(&tree, "git", &["cat-file", "-p", rev]);
            body.lines().any(|line| line.starts_with("gpgsig "))
        };
        let parents = run(&tree, "git", &["log", "-1", "--format=%P", "HEAD~1"]);
        let merge_signed = signed("HEAD~1");
        let agent_signed = signed("HEAD");
        let _ = std::process::Command::new("kill").arg(&agent_pid).output();
        let _ = std::fs::remove_file(&socket);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(parents.split_whitespace().count(), 2, "no merge commit: {text}");
        assert!(merge_signed, "merge commit unsigned with the key file: {text}");
        assert!(agent_signed, "commit unsigned through the ssh agent: {text}");
    }

    fn dirs_cache() -> std::path::PathBuf {
        std::path::PathBuf::from(std::env::var("HOME").unwrap()).join(".cache")
    }

    fn owner_git(dir: &Path, global: &Path, args: &[&str]) -> std::process::Output {
        let mut command = tokio::process::Command::new("git");
        command.args(args).current_dir(dir);
        owner_git_env(&mut command);
        let mut command = command.into_std();
        command
            .env("GIT_CONFIG_GLOBAL", global)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    }

    #[test]
    fn owner_git_env_appends_after_existing_config_entries() {
        let mut command = tokio::process::Command::new("git");
        command.env("GIT_CONFIG_COUNT", "1").env("GIT_CONFIG_KEY_0", "safe.directory").env("GIT_CONFIG_VALUE_0", "*");
        owner_git_env(&mut command);
        let env: BTreeMap<String, String> = command
            .as_std()
            .get_envs()
            .filter_map(|(name, value)| Some((name.to_string_lossy().into_owned(), value?.to_string_lossy().into_owned())))
            .collect();
        assert_eq!(env["GIT_CONFIG_COUNT"], "2");
        assert_eq!(env["GIT_CONFIG_KEY_0"], "safe.directory");
        assert_eq!(env["GIT_CONFIG_KEY_1"], "branch.autoSetupMerge");
        assert_eq!(env["GIT_CONFIG_VALUE_1"], "false");
    }

    #[test]
    fn owner_quest_branches_off_a_remote_branch_never_write_tracking_to_the_shared_config() {
        let base = std::env::temp_dir().join(format!("sandbox-track-{}", uuid::Uuid::new_v4().simple()));
        let origin = base.join("origin");
        let repo = base.join("repo");
        std::fs::create_dir_all(&origin).unwrap();
        let global = base.join("gitconfig");
        std::fs::write(&global, "[user]\n\tname = t\n\temail = t@example.com\n[commit]\n\tgpgsign = false\n").unwrap();
        for args in [vec!["init", "-q", "-b", "main"], vec!["commit", "-q", "--allow-empty", "-m", "base"]] {
            assert!(owner_git(&origin, &global, &args).status.success());
        }
        let clone = owner_git(&base, &global, &["clone", "-q", origin.to_str().unwrap(), repo.to_str().unwrap()]);
        assert!(clone.status.success(), "{}", String::from_utf8_lossy(&clone.stderr));
        let checkout = owner_git(&repo, &global, &["checkout", "-q", "-b", "quest", "origin/main"]);
        assert!(checkout.status.success(), "{}", String::from_utf8_lossy(&checkout.stderr));
        let config = std::fs::read_to_string(repo.join(".git/config")).unwrap();
        assert!(!config.contains("[branch \"quest\"]"), "tracking was written:\n{config}");

        let tracked = std::process::Command::new("git")
            .args(["checkout", "-q", "-b", "tracked", "origin/main"])
            .current_dir(&repo)
            .env("GIT_CONFIG_GLOBAL", &global)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap();
        assert!(tracked.success());
        assert!(std::fs::read_to_string(repo.join(".git/config")).unwrap().contains("[branch \"tracked\"]"), "plain git must track, so the test sees the difference");
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn approved_read_paths_remove_the_exact_rules_settings_built() {
        let dir = std::env::temp_dir().join(format!("loka-sandbox-rule-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let adc = loka_shared::platform::normal_path(std::fs::canonicalize(&dir).unwrap()).join("adc.json");
        std::fs::write(&adc, "{}").unwrap();
        let expected_rule = loka_shared::platform::claude_rule_path(adc.to_str().unwrap()).unwrap();
        let exact = format!("Read({expected_rule})");
        let subtree = format!("Read({expected_rule}/**)");

        let granted = BTreeMap::from([("GOOGLE_APPLICATION_CREDENTIALS".to_string(), adc.display().to_string())]);
        let mut built = settings(Mode::Strict, &granted, None, &[], false).unwrap();
        let denied = |value: &Value| {
            value["permissions"]["deny"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        assert!(denied(&built).contains(&exact), "missing {exact} in {:?}", denied(&built));
        assert!(denied(&built).contains(&subtree), "missing {subtree} in {:?}", denied(&built));

        allow_approved_read_paths(&mut built, std::slice::from_ref(&adc));
        assert!(!denied(&built).contains(&exact), "approved rule remained: {exact}");
        assert!(!denied(&built).contains(&subtree), "approved rule remained: {subtree}");
        assert!(!built["sandbox"]["filesystem"]["denyRead"].as_array().unwrap().iter().any(|v| v == adc.to_str().unwrap()));

        #[cfg(windows)]
        {
            let unc = BTreeMap::from([("GOOGLE_APPLICATION_CREDENTIALS".to_string(), r"\\server\share\adc.json".to_string())]);
            let with_unc = settings(Mode::Strict, &unc, None, &[], false).unwrap();
            assert!(!denied(&with_unc).iter().any(|r| r.contains("server")));
            assert!(denied(&with_unc).contains(&"Read(~/.aws/**)".to_string()));
        }

        std::fs::remove_dir_all(&dir).ok();
    }
}
