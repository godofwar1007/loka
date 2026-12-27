use anyhow::{bail, Result};
use futures_util::future::BoxFuture;
use serde_json::Value;

use super::adapter::{
    env_dir, CliCapabilities, CliRuntimeAdapter, InterruptStrategy, McpStrategy, PreflightProbe,
    SetupActivitySource, SetupMcpSource, SetupScanSpec, StoredTranscriptRoots, TranscriptKind,
    WarmPrepared,
};
use super::{CliOptions, CliResult};

pub struct CursorAdapter;

pub static ADAPTER: CursorAdapter = CursorAdapter;

const CAPABILITIES: CliCapabilities = CliCapabilities {
    supports_resume: true,
    supports_fork: true,
    steerable: true,
    native_steer: false,
    interrupt_strategy: InterruptStrategy::StopAndResume,
    summarized_thinking: false,
    mcp_strategy: McpStrategy::PluginDirectory,
    transcript_kind: TranscriptKind::CursorSqlite,
    honours_read_only: true,
    warm_sessions: true,
    warm_reports_usage: false,
    warm_uses_acp: true,
    warm_direct_sessions: false,
    explicit_compaction_run: true,
    preassigns_session_id: false,
    uses_key_proxy: false,
    cmd_hub_hook: Some(crate::cmd_hub::Hook::Shell),
    supports_host_exec_broker: false,
    supports_checkpointed_storage: false,
    needs_skill_readable_files: true,
    supports_vertex_adc_file: false,
    always_report_in_tools_check: true,
    effort_levels: &[],
    supports_native_persistent_reasoning: false,
};

pub(crate) fn cursor_signed_in(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("logged in") && !lower.contains("not logged in")
}

impl CliRuntimeAdapter for CursorAdapter {
    fn name(&self) -> &'static str {
        "cursor"
    }

    fn binary_name(&self) -> &'static str {
        "cursor-agent"
    }

    fn capabilities(&self) -> &'static CliCapabilities {
        &CAPABILITIES
    }

    fn preflight(&self) -> PreflightProbe {
        PreflightProbe {
            bin: "cursor-agent",
            args: &["status"],
            is_login_probe: true,
            hint: "run `cursor-agent login` on the agent host",
        }
    }

    fn run<'a>(&'a self, opts: CliOptions<'a>) -> BoxFuture<'a, Result<CliResult>> {
        Box::pin(crate::cursor::run(opts))
    }

    fn discover_models(&self) -> BoxFuture<'_, Result<Vec<crate::model_catalog::ModelOption>>> {
        Box::pin(async {
            let mut cmd = crate::model_catalog::command("cursor-agent")?;
            cmd.arg("models");
            Ok(crate::model_catalog::parse_cursor(
                &crate::model_catalog::output(cmd).await?,
            ))
        })
    }

    fn check_tool_status(&self) -> BoxFuture<'_, Option<Value>> {
        Box::pin(async {
            if !crate::model_catalog::command_exists("cursor-agent") {
                return Some(crate::tools_check::missing("cursor-agent"));
            }
            let Some(mut cmd) = crate::tools_check::command("cursor-agent") else {
                return Some(crate::tools_check::status(None));
            };
            cmd.arg("status");
            Some(crate::tools_check::status(
                crate::tools_check::run(cmd)
                    .await
                    .map(|(ok, text)| ok && cursor_signed_in(&text)),
            ))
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

    fn validate_runner_environment(&self) -> Result<()> {
        if super::job_user().is_some() && !super::cursor_homes_set() {
            bail!("runners with a separate job user run Cursor jobs only when CURSOR_CONFIG_DIR and CURSOR_DATA_DIR point at folders the job group shares");
        }
        Ok(())
    }

    fn spawn_warm<'a>(
        &'a self,
        opts: &'a CliOptions<'a>,
        _prepared: WarmPrepared,
    ) -> BoxFuture<'a, Result<crate::world::warm::WarmProc>> {
        Box::pin(async move {
            let setup = crate::cursor::acp_setup(opts).await?;
            Ok(crate::world::warm::WarmProc::CursorAcp(
                crate::acp::AcpProc::spawn(setup, opts).await?,
            ))
        })
    }

    fn has_stored_transcript(&self, storage: &StoredTranscriptRoots<'_>, session_id: &str) -> bool {
        match storage.cursor_dir {
            Some(cursor) => crate::cursor::chats::find(cursor, session_id).is_some(),
            None => true,
        }
    }

    fn keeps_stored_sessions(&self, storage: &StoredTranscriptRoots<'_>) -> bool {
        storage.cursor_dir.is_some()
    }

    fn setup_scan(&self) -> Option<SetupScanSpec> {
        let cursor_dir = env_dir("CURSOR_CONFIG_DIR", ".cursor");
        Some(SetupScanSpec {
            display_name: "Cursor",
            activity_source: SetupActivitySource::CursorChats,
            mcp_source: SetupMcpSource::JsonFiles {
                global_path: cursor_dir.join("mcp.json"),
                repo_relative: Some(".cursor/mcp.json"),
            },
            global_instruction_file: None,
            repo_instruction_file: Some(".cursorrules"),
        })
    }

    #[cfg(test)]
    fn parse_contract_stream(
        &self,
        lines: &[String],
    ) -> (Vec<super::StreamEvent>, Option<String>, super::Usage) {
        crate::cursor::parse_contract_stream(lines)
    }
}
