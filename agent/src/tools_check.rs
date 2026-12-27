use std::collections::{BTreeMap, BTreeSet};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::{json, Map, Value};
use tokio::process::Command;
use tracing::warn;

const SETTLED_EVERY: Duration = Duration::from_secs(15 * 60);
const MISSING_EVERY: Duration = Duration::from_secs(30);
const CHECK_TIMEOUT: Duration = Duration::from_secs(20);

fn cache() -> &'static Mutex<Map<String, Value>> {
    static CACHE: OnceLock<Mutex<Map<String, Value>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Map::new()))
}

pub fn snapshot() -> Value {
    Value::Object(cache().lock().unwrap().clone())
}

pub fn spawn_refresh() {
    tokio::spawn(async {
        loop {
            let tools = check_all().await;
            let settled = settled(&tools);
            *cache().lock().unwrap() = tools;
            tokio::time::sleep(if settled { SETTLED_EVERY } else { MISSING_EVERY }).await;
        }
    });
}

fn settled(tools: &Map<String, Value>) -> bool {
    tools.values().all(|tool| tool.get("installed").and_then(Value::as_bool) == Some(true) && tool.get("signed_in").and_then(Value::as_bool) != Some(false))
}

async fn check_all() -> Map<String, Value> {
    let mut tools = Map::new();
    for adapter in crate::cli::registry().all() {
        if let Some(entry) = adapter.check_tool_status().await {
            tools.insert(adapter.name().into(), entry);
        }
    }
    tools.insert("gh".into(), gh().await);
    tools
}

pub(crate) fn missing(bin: &'static str) -> Value {
    static TOLD: Mutex<BTreeSet<&str>> = Mutex::new(BTreeSet::new());
    let npm_only = std::env::var_os("PATH").is_some_and(|paths| crate::model_catalog::only_npm_script(bin, &paths));
    if npm_only && TOLD.lock().unwrap().insert(bin) {
        warn!("{bin} was found only as an npm install ({bin}.cmd). Loka on Windows needs the native install ({bin}.exe).");
    }
    json!({ "installed": false, "signed_in": false })
}

pub(crate) fn status(signed_in: Option<bool>) -> Value {
    json!({ "installed": true, "signed_in": signed_in })
}

pub(crate) fn command(program: impl AsRef<std::ffi::OsStr>) -> Option<Command> {
    let mut cmd = crate::cli::job_command(program);
    crate::cli::configure_child_environment(&mut cmd, &BTreeMap::new()).ok()?;
    cmd.kill_on_drop(true).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    Some(cmd)
}

pub(crate) async fn run(mut cmd: Command) -> Option<(bool, String)> {
    let out = tokio::time::timeout(CHECK_TIMEOUT, cmd.output()).await.ok()?.ok()?;
    let mut text = String::from_utf8_lossy(&out.stdout).to_string();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Some((out.status.success(), text))
}

pub(crate) async fn by_exit(bin: &'static str, args: &[&str]) -> Value {
    if !crate::model_catalog::command_exists(bin) {
        return missing(bin);
    }
    let Some(mut cmd) = command(bin) else {
        return status(None);
    };
    cmd.args(args);
    status(run(cmd).await.map(|(ok, _)| ok))
}

async fn gh() -> Value {
    if !crate::model_catalog::command_exists("gh") {
        return missing("gh");
    }
    if ["GH_TOKEN", "GITHUB_TOKEN"].iter().any(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty())) {
        return status(Some(true));
    }
    by_exit("gh", &["auth", "status", "--hostname", "github.com"]).await
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_status_text_is_read_both_ways() {
        assert!(crate::cli::cursor::cursor_signed_in("✓ Logged in as someone@example.com"));
        assert!(!crate::cli::cursor::cursor_signed_in("Not logged in. Run cursor-agent login"));
    }

    #[tokio::test]
    #[ignore]
    async fn live_tools_check() {
        let tools = check_all().await;
        println!("{}", serde_json::to_string_pretty(&tools).unwrap());
        assert!(tools.contains_key("gh"));
    }

    #[test]
    fn settled_only_when_everything_is_ready() {
        let mut tools = Map::new();
        tools.insert("claude".into(), status(Some(true)));
        tools.insert("gh".into(), status(None));
        assert!(settled(&tools));
        tools.insert("codex".into(), missing("codex"));
        assert!(!settled(&tools));
        tools.insert("codex".into(), status(Some(false)));
        assert!(!settled(&tools));
    }
}
