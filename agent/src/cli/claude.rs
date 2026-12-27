use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::Result;
use futures_util::future::BoxFuture;
use serde_json::{json, Value};

use super::adapter::{
    env_dir, home_dir, CliCapabilities, CliRuntimeAdapter, InterruptStrategy, McpStrategy,
    PreflightProbe, SetupActivitySource, SetupMcpSource, SetupScanSpec, StoredTranscriptRoots,
    TranscriptKind, WarmPrepared,
};
use super::{CliOptions, CliResult};

pub struct ClaudeAdapter;

pub static ADAPTER: ClaudeAdapter = ClaudeAdapter;

const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

const CAPABILITIES: CliCapabilities = CliCapabilities {
    supports_resume: true,
    supports_fork: true,
    steerable: true,
    native_steer: true,
    interrupt_strategy: InterruptStrategy::NativeControl,
    summarized_thinking: true,
    mcp_strategy: McpStrategy::TempConfigFile,
    transcript_kind: TranscriptKind::Jsonl,
    honours_read_only: true,
    warm_sessions: true,
    warm_reports_usage: true,
    warm_uses_acp: false,
    warm_direct_sessions: true,
    explicit_compaction_run: false,
    preassigns_session_id: true,
    uses_key_proxy: true,
    cmd_hub_hook: Some(crate::cmd_hub::Hook::ClaudeShell),
    supports_host_exec_broker: true,
    supports_checkpointed_storage: true,
    needs_skill_readable_files: false,
    supports_vertex_adc_file: false,
    always_report_in_tools_check: true,
    effort_levels: EFFORTS,
    supports_native_persistent_reasoning: false,
};

impl CliRuntimeAdapter for ClaudeAdapter {
    fn name(&self) -> &'static str {
        "claude"
    }

    fn binary_name(&self) -> &'static str {
        "claude"
    }

    fn capabilities(&self) -> &'static CliCapabilities {
        &CAPABILITIES
    }

    fn preflight(&self) -> PreflightProbe {
        PreflightProbe {
            bin: "claude",
            args: &["--version"],
            is_login_probe: false,
            hint: loka_shared::platform::CLAUDE_PREFLIGHT_HINT,
        }
    }

    fn is_installed(&self) -> bool {
        crate::claude::detect::installed()
    }

    fn locate_binary(&self) -> Option<(PathBuf, Option<OsString>)> {
        crate::claude::detect::locate()
    }

    fn run<'a>(&'a self, opts: CliOptions<'a>) -> BoxFuture<'a, Result<CliResult>> {
        Box::pin(crate::claude::run(opts))
    }

    fn discover_models(&self) -> BoxFuture<'_, Result<Vec<crate::model_catalog::ModelOption>>> {
        Box::pin(async {
            let launch = crate::claude::detect::detected().await?;
            let mut cmd = crate::model_catalog::command(&launch.program)?;
            launch.configure(&mut cmd);
            if let Some(auth) = crate::claude::user_auth_settings() {
                cmd.arg("--settings").arg(Value::Object(auth).to_string());
            }
            cmd.args([
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--setting-sources",
                "",
                "--tools",
                "",
            ]);
            let request = json!({
                "type": "control_request",
                "request_id": "models",
                "request": { "subtype": "initialize" }
            });
            let response = crate::model_catalog::converse(cmd, &[request], |v| {
                v.get("type").and_then(Value::as_str) == Some("control_response")
            })
            .await?;
            anyhow::ensure!(
                response.pointer("/response/response/models").is_some_and(Value::is_array),
                "Claude returned no model list"
            );
            let mut models = crate::model_catalog::parse_claude(&response);
            for model in &mut models {
                if let Some(levels) = &mut model.efforts {
                    levels.retain(|effort| launch.caps.effort(effort.as_str()) == Some(effort.as_str()));
                }
            }
            Ok(models)
        })
    }

    fn check_tool_status(&self) -> BoxFuture<'_, Option<Value>> {
        Box::pin(async {
            if !crate::claude::detect::installed() {
                return Some(crate::tools_check::missing("claude"));
            }
            if ["CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY"]
                .iter()
                .any(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()))
            {
                return Some(crate::tools_check::status(Some(true)));
            }
            let Ok(launch) = crate::claude::detect::detected().await else {
                return Some(crate::tools_check::status(None));
            };
            let Some(mut cmd) = crate::tools_check::command(&launch.program) else {
                return Some(crate::tools_check::status(None));
            };
            launch.configure(&mut cmd);
            cmd.args(["auth", "status", "--json"]);
            let Some((_, text)) = crate::tools_check::run(cmd).await else {
                return Some(crate::tools_check::status(None));
            };
            let signed_in = serde_json::from_str::<Value>(text.trim())
                .ok()
                .and_then(|v| v.get("loggedIn").and_then(Value::as_bool));
            Some(crate::tools_check::status(signed_in))
        })
    }

    fn session_id_from_init<'a>(&self, event: &'a Value) -> Option<&'a str> {
        if event.get("type").and_then(Value::as_str) == Some("system")
            && event.get("subtype").and_then(Value::as_str) == Some("init")
        {
            event.get("session_id").and_then(Value::as_str)
        } else {
            None
        }
    }

    fn tool_delivery<'a>(
        &'a self,
        model: &'a str,
        granted: &'a BTreeMap<String, String>,
    ) -> BoxFuture<'a, crate::world::tool_catalog::Delivery> {
        Box::pin(async move {
            let facts = crate::world::tool_catalog::ClaudeFacts {
                version: crate::claude::detect::detected()
                    .await
                    .ok()
                    .and_then(|launch| launch.caps.version.clone()),
                first_party: crate::claude::detect::route_is_first_party(
                    &crate::claude::detect::host_route_lookup(granted),
                ),
            };
            crate::world::tool_catalog::delivery_for("claude", model, &facts)
        })
    }

    fn prepare_warm<'a>(&'a self, opts: &'a CliOptions<'a>) -> BoxFuture<'a, Result<WarmPrepared>> {
        Box::pin(async move {
            let launch = crate::claude::detect::prepare(opts).await?;
            Ok(WarmPrepared {
                uses_plan: launch.uses_plan,
                claude_launch: Some(launch),
            })
        })
    }

    fn spawn_warm<'a>(
        &'a self,
        opts: &'a CliOptions<'a>,
        prepared: WarmPrepared,
    ) -> BoxFuture<'a, Result<crate::world::warm::WarmProc>> {
        Box::pin(async move {
            Ok(crate::world::warm::WarmProc::Claude(
                crate::world::warm::ClaudeProc::spawn(opts, prepared.claude_launch).await?,
            ))
        })
    }

    fn locate_transcript_file<'a>(
        &self,
        roots: &'a crate::transcripts::confinement::TranscriptRoots,
        session_id: &str,
    ) -> Option<(&'a Path, PathBuf)> {
        let root = roots.claude_projects.as_deref()?;
        let found = crate::transcripts::confinement::find_claude_file(root, session_id)?;
        Some((root, found))
    }

    fn transcript_parser(&self) -> Option<crate::transcripts::Parser> {
        Some(crate::transcripts::Parser::claude())
    }

    fn has_stored_transcript(&self, storage: &StoredTranscriptRoots<'_>, session_id: &str) -> bool {
        crate::remote_runner::storage::claude_transcript_in(storage.claude_dir, session_id)
    }

    fn keeps_stored_sessions(&self, _storage: &StoredTranscriptRoots<'_>) -> bool {
        true
    }

    fn setup_scan(&self) -> Option<SetupScanSpec> {
        let claude_dir = env_dir("CLAUDE_CONFIG_DIR", ".claude");
        Some(SetupScanSpec {
            display_name: "Claude Code",
            activity_source: SetupActivitySource::TranscriptsDir(claude_dir.join("projects")),
            mcp_source: SetupMcpSource::ClaudeJson {
                global_paths: vec![home_dir().join(".claude.json"), claude_dir.join(".claude.json")],
                repo_relative: ".mcp.json",
            },
            global_instruction_file: Some(claude_dir.join("CLAUDE.md")),
            repo_instruction_file: Some("CLAUDE.md"),
        })
    }

    #[cfg(test)]
    fn parse_contract_stream(
        &self,
        lines: &[String],
    ) -> (Vec<super::StreamEvent>, Option<String>, super::Usage) {
        crate::claude::parse_contract_stream(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preflight_hint_names_the_install_command_for_this_platform() {
        let hint = ADAPTER.preflight().hint;
        if cfg!(windows) {
            assert!(hint.contains("irm https://claude.ai/install.ps1 | iex"), "{hint}");
            assert!(hint.contains("PowerShell"), "{hint}");
            assert!(!hint.contains("install.sh"), "{hint}");
        } else {
            assert!(hint.contains("curl -fsSL https://claude.ai/install.sh | bash"), "{hint}");
            assert!(!hint.contains("install.ps1"), "{hint}");
        }
    }
}
