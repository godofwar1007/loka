use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use loka_shared::script_schedules::{output_hash, ScriptJob, ScriptResult, MAX_OUTPUT_BYTES};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use crate::sandbox_wrap;

async fn read_capped<R: AsyncReadExt + Unpin>(mut reader: R, cap: usize) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut buf = [0u8; 2048];
    let mut truncated = false;
    loop {
        match reader.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                if out.len() < cap {
                    let take = (cap - out.len()).min(n);
                    out.extend_from_slice(&buf[..take]);
                    if take < n {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }
    (out, truncated)
}

async fn join_capped(handle: tokio::task::JoinHandle<(Vec<u8>, bool)>) -> (Vec<u8>, bool) {
    let abort = handle.abort_handle();
    match tokio::time::timeout(Duration::from_secs(2), handle).await {
        Ok(Ok(data)) => data,
        Ok(Err(_)) => (Vec::new(), false),
        Err(_) => {
            abort.abort();
            (Vec::new(), true)
        }
    }
}

const DEFAULT_SCRIPT_PATH: &str = "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";

fn resolve_working_dir(cwd: Option<&str>, workspaces_root: Option<&Path>) -> Result<PathBuf, String> {
    let cwd = cwd.map(str::trim).filter(|s| !s.is_empty());
    let Some(root) = workspaces_root else {
        return match cwd {
            Some(raw) => Err(format!("working directory {raw} requires a workspace root")),
            None => Err("workspace root is unavailable for script execution".to_string()),
        };
    };
    if !root.exists() {
        std::fs::create_dir_all(root)
            .map_err(|err| format!("could not create workspace root {}: {err}", root.display()))?;
    }
    if !root.is_dir() {
        return Err(format!("workspace root {} is not a directory", root.display()));
    }
    let canonical_root = root
        .canonicalize()
        .map_err(|err| format!("could not resolve workspace root {}: {err}", root.display()))?;
    let Some(raw) = cwd else {
        return Ok(loka_shared::platform::normal_path(canonical_root));
    };
    let path = Path::new(raw);
    if path.components().any(|c| matches!(c, Component::ParentDir | Component::Prefix(_))) {
        return Err(format!("working directory {raw} must stay inside the workspace"));
    }
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        canonical_root.join(path)
    };
    if !candidate.is_dir() {
        return Err(format!("working directory {} does not exist", candidate.display()));
    }
    let canonical = candidate
        .canonicalize()
        .map_err(|err| format!("could not resolve working directory {}: {err}", candidate.display()))?;
    if !canonical.starts_with(&canonical_root) {
        return Err(format!("working directory {raw} must stay inside the workspace"));
    }
    Ok(loka_shared::platform::normal_path(canonical))
}

fn filter_script_env(granted_env: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let provider_names: Vec<&str> = loka_shared::providers::env_names().collect();
    granted_env
        .iter()
        .filter(|(name, _)| {
            loka_shared::environment::valid_name(name)
                && !loka_shared::environment::runner_reserved_name(name)
                && !provider_names.contains(&name.as_str())
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

fn prepare_command(
    job: &ScriptJob,
    workspaces_root: Option<&Path>,
    granted_env: &BTreeMap<String, String>,
) -> Result<(Command, PathBuf, BTreeMap<String, String>), String> {
    let working_dir = resolve_working_dir(job.spec.cwd.as_deref(), workspaces_root)?;
    if !working_dir.is_dir() {
        return Err(format!("working directory {} does not exist", working_dir.display()));
    }
    let env = filter_script_env(granted_env);
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c")
        .arg(&job.spec.command)
        .current_dir(&working_dir)
        .kill_on_drop(true);
    crate::cli::configure_child_environment(&mut cmd, &env)
        .map_err(|err| format!("could not prepare script environment: {err}"))?;
    if !cmd.as_std().get_envs().any(|(name, value)| name == "PATH" && value.is_some_and(|v| !v.is_empty())) {
        cmd.env("PATH", DEFAULT_SCRIPT_PATH);
    }
    for name in loka_shared::providers::env_names() {
        cmd.env_remove(name);
    }
    Ok((cmd, working_dir, env))
}

fn redact_result(mut result: ScriptResult, env: &BTreeMap<String, String>) -> ScriptResult {
    if !env.is_empty() {
        let redactor = loka_shared::redaction::Redactor::new(env.values().cloned());
        let redacted = redactor.redact(&result.output);
        if redacted != result.output {
            result.output_hash = output_hash(&redacted);
            result.output = redacted;
        }
        result.error = result.error.map(|err| redactor.redact(&err));
    }
    result
}

pub async fn run_with(
    job: &ScriptJob,
    workspaces_root: Option<&Path>,
    granted_env: &BTreeMap<String, String>,
) -> ScriptResult {
    let (cmd, working_dir, env) = match prepare_command(job, workspaces_root, granted_env) {
        Ok(prepared) => prepared,
        Err(err) => return ScriptResult::terminal_failure(err),
    };
    let spec = sandbox_wrap::Spec {
        working_dir,
        read_only: true,
        hide_github_logins: true,
        ..Default::default()
    };
    let (cmd, _temp) = match sandbox_wrap::wrap("script", cmd, &spec, &env) {
        Ok(wrapped) => wrapped,
        Err(err) => return ScriptResult::terminal_failure(format!("sandbox unavailable for script schedule: {}", loka_shared::cli_errors::chain(&err))),
    };
    let result = run_command(cmd, Duration::from_secs(job.spec.timeout_secs), job.spec.timeout_secs).await;
    redact_result(result, &env)
}

async fn run_command(mut cmd: Command, timeout: Duration, reported_timeout_secs: u64) -> ScriptResult {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let (mut child, tree_guard) = match loka_shared::platform::process::ProcessTreeGuard::spawn_tokio(&mut cmd) {
        Ok(spawned) => spawned,
        Err(err) => return ScriptResult::failed(format!("could not start script: {err}")),
    };
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_task = tokio::spawn(async move {
        match stdout {
            Some(r) => read_capped(r, MAX_OUTPUT_BYTES).await,
            None => (Vec::new(), false),
        }
    });
    let err_task = tokio::spawn(async move {
        match stderr {
            Some(r) => read_capped(r, MAX_OUTPUT_BYTES).await,
            None => (Vec::new(), false),
        }
    });
    let wait_result = tokio::time::timeout(timeout, child.wait()).await;
    let (exit_code, timed_out, error) = match wait_result {
        Ok(Ok(status)) => (status.code().unwrap_or(-1), false, None),
        Ok(Err(err)) => (-1, false, Some(format!("script wait failed: {err}"))),
        Err(_) => {
            tree_guard.terminate_force();
            let _ = child.kill().await;
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            (-1, true, Some(format!("script timed out after {reported_timeout_secs}s")))
        }
    };
    let (stdout_bytes, out_trunc) = join_capped(out_task).await;
    let (stderr_bytes, err_trunc) = join_capped(err_task).await;
    let mut combined = String::from_utf8_lossy(&stdout_bytes).into_owned();
    let stderr_text = String::from_utf8_lossy(&stderr_bytes);
    if !stderr_text.is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&stderr_text);
    }
    let mut truncated = out_trunc || err_trunc;
    if combined.len() > MAX_OUTPUT_BYTES {
        let mut cut = MAX_OUTPUT_BYTES;
        while cut > 0 && !combined.is_char_boundary(cut) {
            cut -= 1;
        }
        combined.truncate(cut);
        truncated = true;
    }
    let hash = output_hash(&combined);
    ScriptResult {
        exit_code,
        output: combined,
        output_hash: hash,
        timed_out,
        truncated,
        error,
        terminal: false,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Instant;

    #[tokio::test]
    async fn timed_out_script_with_backgrounded_grandchild_returns_promptly() {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c")
            .arg("sleep 30 & wait")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let started = Instant::now();
        let result = run_command(cmd, Duration::from_millis(250), 5).await;
        assert!(started.elapsed() < Duration::from_secs(3), "took {:?}", started.elapsed());
        assert!(result.timed_out, "{result:?}");
        assert_eq!(result.exit_code, -1);
    }

    #[tokio::test]
    async fn script_run_with_captures_output_env_and_relative_cwd_under_sandbox() {
        let base = std::env::temp_dir().join(format!("loka-script-test-{}", uuid::Uuid::new_v4().simple()));
        let quest_id = uuid::Uuid::new_v4();
        let workspaces = base.join("workspaces");
        let repo_rel = format!("tasks/{quest_id}/repo");
        let repo_dir = workspaces.join(&repo_rel);
        std::fs::create_dir_all(&repo_dir).unwrap();
        std::fs::write(repo_dir.join("marker.txt"), "found-in-quest").unwrap();

        let mut granted = BTreeMap::new();
        granted.insert("CHECK_TOKEN".to_string(), "super-secret-value-999".to_string());
        granted.insert("OPENAI_API_KEY".to_string(), "sk-should-not-leak".to_string());

        let job = ScriptJob {
            schedule_id: uuid::Uuid::new_v4(),
            spec: loka_shared::script_schedules::ScriptSpec::validated(
                "cat marker.txt; echo \"err-detail\" >&2; echo \"path=$PATH\"; echo \"tmp=$TMPDIR\"; echo \"tok=$CHECK_TOKEN\"; echo \"prov=$OPENAI_API_KEY\"; exit 2",
                Some(&repo_rel),
                Some(10),
                Some("parity check"),
            )
            .unwrap(),
            previous_hash: None,
        };
        let (cmd, _, env) = prepare_command(&job, Some(&workspaces), &granted).unwrap();
        let res = redact_result(run_command(cmd, Duration::from_secs(10), 10).await, &env);
        assert_eq!(res.exit_code, 2, "{res:?}");
        assert!(res.error.is_none(), "{res:?}");
        assert!(res.output.contains("found-in-quest"), "missing stdout from relative cwd: {}", res.output);
        assert!(res.output.contains("err-detail"), "missing stderr: {}", res.output);
        assert!(res.output.contains("path=/"), "missing PATH: {}", res.output);
        let expected_tmp = crate::cli::quest_temp_name(quest_id);
        assert!(res.output.contains(&expected_tmp), "expected quest TMPDIR {expected_tmp}, got: {}", res.output);
        assert!(!res.output.contains("super-secret-value-999"), "granted secret leaked: {}", res.output);
        assert!(res.output.contains("prov=\n") || res.output.ends_with("prov="), "provider key leaked: {}", res.output);

        let wrapped = run_with(&job, Some(&workspaces), &granted).await;
        assert_ne!(wrapped.exit_code, 0, "{wrapped:?}");
        assert!(
            !wrapped.output.trim().is_empty(),
            "wrapped script must never drop stdout/stderr diagnostics: {wrapped:?}"
        );

        let escape = ScriptJob {
            schedule_id: uuid::Uuid::new_v4(),
            spec: loka_shared::script_schedules::ScriptSpec::validated("pwd", Some("../etc"), Some(10), None).unwrap(),
            previous_hash: None,
        };
        let bad = run_with(&escape, Some(&workspaces), &BTreeMap::new()).await;
        assert_eq!(bad.exit_code, -1);
        assert!(bad.error.as_deref().unwrap_or("").contains("workspace"));

        let outside = base.join("outside-secret");
        std::fs::create_dir_all(&outside).unwrap();
        let abs_escape = ScriptJob {
            schedule_id: uuid::Uuid::new_v4(),
            spec: loka_shared::script_schedules::ScriptSpec::validated("pwd", Some(&outside.display().to_string()), Some(10), None).unwrap(),
            previous_hash: None,
        };
        let bad_abs = run_with(&abs_escape, Some(&workspaces), &BTreeMap::new()).await;
        assert_eq!(bad_abs.exit_code, -1);
        assert!(bad_abs.error.as_deref().unwrap_or("").contains("workspace"));

        let link_escape_dir = workspaces.join("linked-secret");
        std::os::unix::fs::symlink(&outside, &link_escape_dir).unwrap();
        let link_escape = ScriptJob {
            schedule_id: uuid::Uuid::new_v4(),
            spec: loka_shared::script_schedules::ScriptSpec::validated("pwd", Some("linked-secret"), Some(10), None).unwrap(),
            previous_hash: None,
        };
        let bad_link = run_with(&link_escape, Some(&workspaces), &BTreeMap::new()).await;
        assert_eq!(bad_link.exit_code, -1);
        assert!(bad_link.error.as_deref().unwrap_or("").contains("workspace"));

        let abs_inside = ScriptJob {
            schedule_id: uuid::Uuid::new_v4(),
            spec: loka_shared::script_schedules::ScriptSpec::validated("cat marker.txt", Some(&repo_dir.display().to_string()), Some(10), None).unwrap(),
            previous_hash: None,
        };
        let (inside_cmd, _, inside_env) = prepare_command(&abs_inside, Some(&workspaces), &BTreeMap::new()).unwrap();
        let ok_abs = redact_result(run_command(inside_cmd, Duration::from_secs(10), 10).await, &inside_env);
        assert_eq!(ok_abs.exit_code, 0, "{ok_abs:?}");
        assert!(ok_abs.output.contains("found-in-quest"), "{ok_abs:?}");

        let missing_id = uuid::Uuid::new_v4();
        let missing_repo_rel = format!("tasks/{missing_id}/infra");
        let missing_repo_dir = workspaces.join(&missing_repo_rel);
        assert!(!missing_repo_dir.exists());
        let missing_repo_job = ScriptJob {
            schedule_id: uuid::Uuid::new_v4(),
            spec: loka_shared::script_schedules::ScriptSpec::validated(
                "pwd",
                Some(&missing_repo_rel),
                Some(10),
                Some("missing repo wait"),
            )
            .unwrap(),
            previous_hash: None,
        };
        let missing_res = run_with(&missing_repo_job, Some(&workspaces), &BTreeMap::new()).await;
        assert_eq!(missing_res.exit_code, -1, "{missing_res:?}");
        assert!(missing_res.terminal, "missing repo dir must fail terminally so waits wake immediately: {missing_res:?}");
        assert!(missing_res.error.as_deref().unwrap_or("").contains("does not exist"), "{missing_res:?}");
        assert!(!missing_repo_dir.exists(), "must never fabricate an empty repo directory on disk");

        let fresh_root = base.join("fresh-workspaces");
        assert!(!fresh_root.exists());
        let omitted_cwd_job = ScriptJob {
            schedule_id: uuid::Uuid::new_v4(),
            spec: loka_shared::script_schedules::ScriptSpec::validated("pwd", Some("   "), Some(10), None).unwrap(),
            previous_hash: None,
        };
        let (_, resolved_fresh, _) = prepare_command(&omitted_cwd_job, Some(&fresh_root), &BTreeMap::new()).unwrap();
        assert_eq!(resolved_fresh, loka_shared::platform::normal_path(fresh_root.canonicalize().unwrap()));
        let _ = std::fs::remove_dir_all(&base);
        if let Some(temp) = crate::cli::private_temp_dir(&repo_dir) {
            let _ = std::fs::remove_dir_all(temp);
        }
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn a_script_works_in_the_normal_form_of_a_folder_inside_the_workspaces() {
        let base = std::env::temp_dir().join(format!("loka-script-dir-{}", uuid::Uuid::new_v4().simple()));
        let root = base.join("workspaces");
        std::fs::create_dir_all(root.join("tasks")).unwrap();
        let normal = |path: &Path| loka_shared::platform::normal_path(path.canonicalize().unwrap());
        let resolve = |cwd: Option<&str>| resolve_working_dir(cwd, Some(&root));
        assert_eq!(resolve(None).unwrap().as_os_str(), normal(&root).as_os_str());
        assert_eq!(resolve(Some("tasks")).unwrap().as_os_str(), normal(&root.join("tasks")).as_os_str());
        assert!(!normal(&root).to_string_lossy().starts_with(r"\\?\"));
        assert!(resolve(Some("..")).is_err());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
