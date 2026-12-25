use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::Result;
use futures_util::future::BoxFuture;
use serde_json::Value;

use super::{Approval, CliOptions, CliResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterruptStrategy {
    NativeControl,
    AbortThenSteer,
    StopAndResume,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpStrategy {
    TempConfigFile,
    InlineCliOverrides,
    PluginDirectory,
    PerRunConfigDir,
    RunConfigFile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptKind {
    Jsonl,
    CursorSqlite,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreflightProbe {
    pub bin: &'static str,
    pub args: &'static [&'static str],
    pub is_login_probe: bool,
    pub hint: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CliCapabilities {
    pub supports_resume: bool,
    pub supports_fork: bool,
    pub steerable: bool,
    pub native_steer: bool,
    pub interrupt_strategy: InterruptStrategy,
    pub summarized_thinking: bool,
    pub mcp_strategy: McpStrategy,
    pub transcript_kind: TranscriptKind,
    pub honours_read_only: bool,
    pub warm_sessions: bool,
    pub warm_reports_usage: bool,
    pub warm_uses_acp: bool,
    pub warm_direct_sessions: bool,
    pub explicit_compaction_run: bool,
    pub preassigns_session_id: bool,
    pub uses_key_proxy: bool,
    pub cmd_hub_hook: Option<crate::cmd_hub::Hook>,
    pub supports_host_exec_broker: bool,
    pub supports_checkpointed_storage: bool,
    pub needs_skill_readable_files: bool,
    pub supports_vertex_adc_file: bool,
    pub always_report_in_tools_check: bool,
    pub effort_levels: &'static [&'static str],
    pub supports_native_persistent_reasoning: bool,
}

#[derive(Default)]
pub struct WarmPrepared {
    pub uses_plan: bool,
    pub(crate) claude_launch: Option<crate::claude::detect::Launch>,
}

pub struct StoredTranscriptRoots<'a> {
    pub root: &'a Path,
    pub claude_dir: &'a Path,
    pub codex_dir: Option<&'a Path>,
    pub cursor_dir: Option<&'a Path>,
}

#[derive(Debug, Clone)]
pub enum SetupActivitySource {
    TranscriptsDir(PathBuf),
    CursorChats,
}

#[derive(Debug, Clone)]
pub enum SetupMcpSource {
    ClaudeJson {
        global_paths: Vec<PathBuf>,
        repo_relative: &'static str,
    },
    CodexToml {
        config_path: PathBuf,
    },
    JsonFiles {
        global_path: PathBuf,
        repo_relative: Option<&'static str>,
    },
}

#[derive(Debug, Clone)]
pub struct SetupScanSpec {
    pub display_name: &'static str,
    pub activity_source: SetupActivitySource,
    pub mcp_source: SetupMcpSource,
    pub global_instruction_file: Option<PathBuf>,
    pub repo_instruction_file: Option<&'static str>,
}

pub trait CliRuntimeAdapter: Send + Sync {
    fn name(&self) -> &'static str;

    fn binary_name(&self) -> &'static str;

    fn capabilities(&self) -> &'static CliCapabilities;

    fn preflight(&self) -> PreflightProbe;

    fn is_enabled(&self) -> bool {
        loka_shared::backends::enabled_here(self.name())
    }

    fn is_installed(&self) -> bool {
        crate::model_catalog::command_exists(self.binary_name())
    }

    fn is_available_on_runner(&self) -> bool {
        self.is_enabled() && self.is_installed()
    }

    fn locate_binary(&self) -> Option<(PathBuf, Option<OsString>)> {
        None
    }

    fn run<'a>(&'a self, opts: CliOptions<'a>) -> BoxFuture<'a, Result<CliResult>>;

    fn discover_models(&self) -> BoxFuture<'_, Result<Vec<crate::model_catalog::ModelOption>>>;

    fn check_tool_status(&self) -> BoxFuture<'_, Option<Value>>;

    fn session_id_from_init<'a>(&self, _event: &'a Value) -> Option<&'a str> {
        None
    }

    fn brokers_github(&self, _approval: Approval) -> bool {
        true
    }

    fn validate_runner_environment(&self) -> Result<()> {
        Ok(())
    }

    fn tool_delivery<'a>(
        &'a self,
        model: &'a str,
        _granted: &'a BTreeMap<String, String>,
    ) -> BoxFuture<'a, crate::world::tool_catalog::Delivery> {
        let name = self.name();
        Box::pin(async move {
            crate::world::tool_catalog::delivery_for(name, model, &Default::default())
        })
    }

    fn supports_warm_model(&self, model: &str) -> bool {
        let caps = self.capabilities();
        caps.warm_sessions && (!caps.warm_uses_acp || crate::acp::offers(model))
    }

    fn prepare_warm<'a>(&'a self, _opts: &'a CliOptions<'a>) -> BoxFuture<'a, Result<WarmPrepared>> {
        Box::pin(async { Ok(WarmPrepared::default()) })
    }

    fn spawn_warm<'a>(
        &'a self,
        opts: &'a CliOptions<'a>,
        prepared: WarmPrepared,
    ) -> BoxFuture<'a, Result<crate::world::warm::WarmProc>>;

    fn locate_transcript_file<'a>(
        &self,
        _roots: &'a crate::transcripts::confinement::TranscriptRoots,
        _session_id: &str,
    ) -> Option<(&'a Path, PathBuf)> {
        None
    }

    fn transcript_parser(&self) -> Option<crate::transcripts::Parser> {
        None
    }

    fn transcript_start_from_span(
        &self,
        span: Option<&loka_shared::transcripts::TranscriptSpan>,
    ) -> Option<crate::transcripts::TranscriptStart> {
        match self.capabilities().transcript_kind {
            TranscriptKind::Jsonl => span
                .and_then(|s| s.start_byte)
                .map(crate::transcripts::TranscriptStart::Byte),
            TranscriptKind::CursorSqlite => Some(crate::transcripts::TranscriptStart::CursorRoot(
                span.and_then(|s| s.start_root.clone()),
            )),
            TranscriptKind::None => None,
        }
    }

    fn has_stored_transcript(&self, storage: &StoredTranscriptRoots<'_>, session_id: &str) -> bool;

    fn keeps_stored_sessions(&self, storage: &StoredTranscriptRoots<'_>) -> bool;

    fn setup_scan(&self) -> Option<SetupScanSpec> {
        None
    }

    #[cfg(test)]
    fn parse_contract_stream(
        &self,
        lines: &[String],
    ) -> (Vec<super::StreamEvent>, Option<String>, super::Usage);
}
pub struct BackendRegistry {
    adapters: [&'static dyn CliRuntimeAdapter; 5],
}

static REGISTRY: BackendRegistry = BackendRegistry {
    adapters: [
        &super::claude::ADAPTER,
        &super::codex::ADAPTER,
        &super::cursor::ADAPTER,
        &super::opencode::ADAPTER,
        &super::omp::ADAPTER,
    ],
};

impl BackendRegistry {
    pub fn all(&self) -> &[&'static dyn CliRuntimeAdapter] {
        &self.adapters
    }

    pub fn for_cli(&self, name: &str) -> Option<&'static dyn CliRuntimeAdapter> {
        self.adapters.iter().copied().find(|adapter| adapter.name() == name)
    }

    pub fn default_adapter(&self) -> &'static dyn CliRuntimeAdapter {
        &super::claude::ADAPTER
    }

    pub fn for_cli_or_default(&self, name: &str) -> &'static dyn CliRuntimeAdapter {
        self.for_cli(name).unwrap_or_else(|| self.default_adapter())
    }
}

pub fn registry() -> &'static BackendRegistry {
    &REGISTRY
}

pub(super) fn home_dir() -> PathBuf {
    loka_shared::platform::home_dir()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub(super) fn env_dir(name: &str, fallback: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(fallback))
}
