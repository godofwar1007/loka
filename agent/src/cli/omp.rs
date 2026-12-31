use std::path::{Path, PathBuf};

use anyhow::Result;
use futures_util::future::BoxFuture;
use serde_json::{json, Value};

use super::adapter::{
    CliCapabilities, CliRuntimeAdapter, InterruptStrategy, McpStrategy, PreflightProbe,
    SetupActivitySource, SetupMcpSource, SetupScanSpec, StoredTranscriptRoots, TranscriptKind,
    WarmPrepared,
};
use super::{Approval, CliOptions, CliResult};

pub struct OmpAdapter;

pub static ADAPTER: OmpAdapter = OmpAdapter;

const CAPABILITIES: CliCapabilities = CliCapabilities {
    supports_resume: true,
    supports_fork: true,
    steerable: true,
    native_steer: true,
    interrupt_strategy: InterruptStrategy::AbortThenSteer,
    summarized_thinking: true,
    mcp_strategy: McpStrategy::PerRunConfigDir,
    transcript_kind: TranscriptKind::Jsonl,
    honours_read_only: true,
    warm_sessions: true,
    warm_reports_usage: true,
    warm_uses_acp: false,
    warm_direct_sessions: false,
    explicit_compaction_run: true,
    preassigns_session_id: false,
    uses_key_proxy: true,
    cmd_hub_hook: None,
    supports_host_exec_broker: false,
    supports_checkpointed_storage: true,
    needs_skill_readable_files: false,
    supports_vertex_adc_file: true,
    always_report_in_tools_check: false,
    effort_levels: loka_shared::backends::OMP_THINKING_LEVELS,
    supports_native_persistent_reasoning: false,
};

fn omp_configured() -> bool {
    let dir = std::env::var_os("OMP_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| loka_shared::platform::home_dir().map(|home| Path::new(&home).join(".omp").join("agent")));
    dir.is_some_and(|dir| dir.join("models.yml").is_file() || dir.join("models.yaml").is_file())
}

impl CliRuntimeAdapter for OmpAdapter {
    fn name(&self) -> &'static str {
        "omp"
    }

    fn binary_name(&self) -> &'static str {
        "omp"
    }

    fn capabilities(&self) -> &'static CliCapabilities {
        &CAPABILITIES
    }

    fn preflight(&self) -> PreflightProbe {
        PreflightProbe {
            bin: "omp",
            args: &["--version"],
            is_login_probe: false,
            hint: "install @oh-my-pi/pi-coding-agent with bun, put models.yml in ~/.omp/agent (or OMP_CONFIG_DIR) and set FAL_KEY",
        }
    }

    fn run<'a>(&'a self, opts: CliOptions<'a>) -> BoxFuture<'a, Result<CliResult>> {
        Box::pin(crate::omp::run(opts))
    }

    fn discover_models(&self) -> BoxFuture<'_, Result<Vec<crate::model_catalog::ModelOption>>> {
        Box::pin(async {
            let config = crate::omp::config_source();
            let run_dir = crate::omp::config_dir(None).await?;
            super::give_to_job_user(run_dir.path())?;
            let mut cmd = crate::model_catalog::command("omp")?;
            cmd.env_remove("OMP_PROFILE").env_remove("PI_PROFILE");
            cmd.env("PI_CODING_AGENT_DIR", run_dir.path());
            let stencil = crate::omp::share_stencil(&mut cmd, false).await;
            cmd.args(["models", "--json"]);
            let listing: Value = serde_json::from_str(&crate::model_catalog::output(cmd).await?)?;
            let models_yml = tokio::fs::read_to_string(config.join("models.yml")).await.ok();
            anyhow::ensure!(
                listing.get("models").is_some_and(Value::is_array),
                "omp returned no model list"
            );
            Ok(crate::model_catalog::parse_omp(&listing, models_yml.as_deref(), stencil.then_some(crate::key_proxy::STENCIL)))
        })
    }

    fn check_tool_status(&self) -> BoxFuture<'_, Option<Value>> {
        Box::pin(async {
            if !self.is_available_on_runner() {
                return None;
            }
            Some(json!({ "installed": true, "signed_in": omp_configured() }))
        })
    }

    fn brokers_github(&self, approval: Approval) -> bool {
        approval != Approval::ReadOnly
    }

    fn spawn_warm<'a>(
        &'a self,
        opts: &'a CliOptions<'a>,
        _prepared: WarmPrepared,
    ) -> BoxFuture<'a, Result<crate::world::warm::WarmProc>> {
        Box::pin(async move {
            Ok(crate::world::warm::WarmProc::Omp(
                crate::omp::WarmOmp::spawn(opts).await?,
            ))
        })
    }

    fn locate_transcript_file<'a>(
        &self,
        roots: &'a crate::transcripts::confinement::TranscriptRoots,
        session_id: &str,
    ) -> Option<(&'a Path, PathBuf)> {
        let root = roots.omp_sessions.as_deref()?;
        let found = crate::transcripts::confinement::find_omp_file(root, session_id)?;
        Some((root, found))
    }

    fn transcript_parser(&self) -> Option<crate::transcripts::Parser> {
        Some(crate::transcripts::Parser::omp())
    }

    fn has_stored_transcript(&self, storage: &StoredTranscriptRoots<'_>, session_id: &str) -> bool {
        crate::remote_runner::storage::has_omp_transcript(storage.root, session_id)
    }

    fn keeps_stored_sessions(&self, _storage: &StoredTranscriptRoots<'_>) -> bool {
        true
    }

    fn setup_scan(&self) -> Option<SetupScanSpec> {
        let omp_dir = crate::omp::config_source();
        Some(SetupScanSpec {
            display_name: "omp",
            activity_source: SetupActivitySource::TranscriptsDir(omp_dir.join("sessions")),
            mcp_source: SetupMcpSource::JsonFiles {
                global_path: omp_dir.join("mcp.json"),
                repo_relative: None,
            },
            global_instruction_file: Some(omp_dir.join("AGENTS.md")),
            repo_instruction_file: None,
        })
    }

    #[cfg(test)]
    fn parse_contract_stream(
        &self,
        lines: &[String],
    ) -> (Vec<super::StreamEvent>, Option<String>, super::Usage) {
        crate::omp::parse_contract_stream(lines)
    }
}
