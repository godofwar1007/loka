use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;

use crate::cli::{ProcessRoot, job_command};

const STANDARD_SHELL_DIRS: [&str; 4] = ["/opt/homebrew/bin", "/usr/local/bin", "/bin", "/usr/bin"];

#[cfg(target_os = "macos")]
const FALLBACK_SHELLS: [&str; 3] = ["/bin/zsh", "/bin/bash", "/bin/sh"];

#[cfg(not(target_os = "macos"))]
const FALLBACK_SHELLS: [&str; 2] = ["/bin/bash", "/bin/sh"];

pub struct RunningShell {
    pub root: Option<ProcessRoot>,
    receiver: mpsc::Receiver<Vec<u8>>,
    waiter: tokio::task::JoinHandle<Result<Option<i32>>>,
}

impl RunningShell {
    pub async fn recv(&mut self) -> Option<Vec<u8>> {
        self.receiver.recv().await
    }

    pub async fn wait(self) -> Option<i32> {
        match tokio::time::timeout(std::time::Duration::from_secs(5), self.waiter).await {
            Ok(Ok(Ok(code))) => code,
            _ => None,
        }
    }
}

#[cfg(not(unix))]
pub(crate) fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

#[cfg(unix)]
pub(crate) fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    meta.permissions().mode() & 0o111 != 0
}

fn usable_login_shell(shell: &str) -> bool {
    let path = Path::new(shell);
    path.is_absolute()
        && is_executable_file(path)
        && !matches!(
            path.file_name().and_then(|name| name.to_str()),
            Some("nologin" | "false" | "true")
        )
}

pub(crate) fn resolve_shell_with(
    requested: Option<&str>,
    path_env: Option<&OsStr>,
    extra_dirs: &[&Path],
    login_candidates: &[Option<String>],
    fallback_shells: &[&Path],
) -> Result<PathBuf> {
    let explicit = match requested {
        Some(raw) => loka_shared::shell::validate_shell(raw).map_err(|err| anyhow::anyhow!("{err}"))?,
        None => None,
    };
    if let Some(name) = explicit {
        if let Some(paths) = path_env {
            for dir in std::env::split_paths(paths) {
                let candidate = dir.join(name);
                if is_executable_file(&candidate) {
                    return Ok(candidate);
                }
            }
        }
        for dir in extra_dirs {
            let candidate = dir.join(name);
            if is_executable_file(&candidate) {
                return Ok(candidate);
            }
        }
        bail!("{name} is not installed on this device.");
    }
    if let Some(login) = login_candidates.iter().flatten().find(|shell| usable_login_shell(shell)) {
        return Ok(PathBuf::from(login));
    }
    if let Some(fallback) = fallback_shells.iter().find(|path| is_executable_file(path)) {
        return Ok((*fallback).to_path_buf());
    }
    bail!("no usable shell found on this device.");
}

pub fn resolve_shell(requested: Option<&str>) -> Result<PathBuf> {
    let from_env = std::env::var("SHELL").ok();
    let from_account = loka_shared::terminal::account_shell();
    let login_candidates = if cfg!(target_os = "macos") {
        [from_account, from_env]
    } else {
        [from_env, from_account]
    };
    let extra_dirs: Vec<&Path> = STANDARD_SHELL_DIRS.iter().map(Path::new).collect();
    let fallbacks: Vec<&Path> = FALLBACK_SHELLS.iter().map(Path::new).collect();
    resolve_shell_with(
        requested,
        std::env::var_os("PATH").as_deref(),
        &extra_dirs,
        &login_candidates,
        &fallbacks,
    )
}

fn path_with_shell_dir(current_path: Option<&OsStr>, shell: &Path) -> Option<OsString> {
    let parent = shell.parent()?;
    let mut entries: Vec<PathBuf> = current_path
        .map(std::env::split_paths)
        .into_iter()
        .flatten()
        .filter(|dir| !dir.as_os_str().is_empty())
        .collect();
    if entries.iter().any(|dir| dir == parent) {
        return None;
    }
    entries.push(parent.to_path_buf());
    std::env::join_paths(entries).ok()
}

pub fn spawn(cwd: &Path, command: &str, requested_shell: Option<&str>) -> Result<RunningShell> {
    if !loka_shared::platform::SUPPORTS_CHAT_SHELL {
        bail!("Chat shell commands are not supported on Windows yet.");
    }
    let shell = resolve_shell(requested_shell)?;
    let mut cmd = job_command(&shell);
    if let Some(path) = path_with_shell_dir(std::env::var_os("PATH").as_deref(), &shell) {
        cmd.env("PATH", path);
    }
    let mut child = cmd
        .arg("-c")
        .arg(command)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .with_context(|| format!("failed to start {}", shell.display()))?;
    let root = ProcessRoot::of(&child);
    let (tx, receiver) = mpsc::channel::<Vec<u8>>(128);
    let mut pipes: Vec<Box<dyn tokio::io::AsyncRead + Unpin + Send>> = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        pipes.push(Box::new(stdout));
    }
    if let Some(stderr) = child.stderr.take() {
        pipes.push(Box::new(stderr));
    }
    for pipe in pipes {
        let mut pipe = pipe;
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut buffer = vec![0u8; 8192];
            loop {
                match pipe.read(&mut buffer).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(buffer[..n].to_vec()).await.is_err() {
                            break;
                        }
                    }
                }
            }
        });
    }
    let waiter = tokio::spawn(async move { Ok(child.wait().await?.code()) });
    Ok(RunningShell { root, receiver, waiter })
}

pub struct Tail {
    buffer: VecDeque<u8>,
    cap: usize,
    pub total: u64,
}

impl Tail {
    pub fn new(cap: usize) -> Self {
        Self {
            buffer: VecDeque::new(),
            cap,
            total: 0,
        }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.total += bytes.len() as u64;
        if bytes.len() >= self.cap {
            self.buffer.clear();
            self.buffer.extend(&bytes[bytes.len() - self.cap..]);
            return;
        }
        self.buffer.extend(bytes);
        while self.buffer.len() > self.cap {
            self.buffer.pop_front();
        }
    }

    pub fn truncated(&self) -> bool {
        self.total > self.cap as u64
    }

    pub fn text(&self) -> String {
        let raw: Vec<u8> = self.buffer.iter().copied().collect();
        String::from_utf8_lossy(&raw).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use uuid::Uuid;

    fn scratch_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("loka-shell-test-{label}-{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fake_bin(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    #[test]
    fn explicit_shell_selection_resolves_from_path_and_homebrew_fallback() {
        let root = scratch_dir("resolve");
        let path_dir = root.join("path-bin");
        let brew_dir = root.join("homebrew-bin");
        fs::create_dir_all(&path_dir).unwrap();
        fs::create_dir_all(&brew_dir).unwrap();
        let bash = fake_bin(&path_dir, "bash");
        let zsh = fake_bin(&path_dir, "zsh");
        let sh = fake_bin(&path_dir, "sh");
        let fish = fake_bin(&brew_dir, "fish");

        let path_env = std::env::join_paths([&path_dir]).unwrap();
        let extras = [brew_dir.as_path()];
        let login = [Some(zsh.to_string_lossy().into_owned())];
        let fallbacks = [sh.as_path()];

        assert_eq!(resolve_shell_with(Some("bash"), Some(&path_env), &extras, &login, &fallbacks).unwrap(), bash);
        assert_eq!(resolve_shell_with(Some("zsh"), Some(&path_env), &extras, &login, &fallbacks).unwrap(), zsh);
        assert_eq!(resolve_shell_with(Some("sh"), Some(&path_env), &extras, &login, &fallbacks).unwrap(), sh);
        assert_eq!(resolve_shell_with(Some("fish"), Some(&path_env), &extras, &login, &fallbacks).unwrap(), fish);

        let missing = resolve_shell_with(Some("fish"), Some(&path_env), &[], &login, &fallbacks)
            .expect_err("missing fish must fail clearly");
        assert!(missing.to_string().contains("fish is not installed"), "{missing}");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn invalid_shell_names_paths_and_flags_are_rejected() {
        let root = scratch_dir("reject");
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let fish = fake_bin(&bin, "fish");
        let path_env = std::env::join_paths([&bin]).unwrap();
        let fish_path = fish.to_string_lossy().into_owned();

        for bad in [fish_path.as_str(), "/bin/sh", "bash -x", "fish -c", "python3", "../sh"] {
            assert!(
                resolve_shell_with(Some(bad), Some(&path_env), &[], &[], &[]).is_err(),
                "{bad} must be rejected"
            );
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn unspecified_and_generic_shells_fall_back_to_login_shell_or_system_default() {
        let root = scratch_dir("fallback");
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let fish = fake_bin(&bin, "fish");
        let zsh = fake_bin(&bin, "zsh");
        let nologin = fake_bin(&bin, "nologin");

        let login = [
            Some(nologin.to_string_lossy().into_owned()),
            Some(fish.to_string_lossy().into_owned()),
        ];
        let fallbacks = [zsh.as_path()];

        assert_eq!(resolve_shell_with(None, None, &[], &login, &fallbacks).unwrap(), fish);
        assert_eq!(resolve_shell_with(Some("shell"), None, &[], &login, &fallbacks).unwrap(), fish);
        assert_eq!(resolve_shell_with(Some("console"), None, &[], &login, &fallbacks).unwrap(), fish);
        assert_eq!(resolve_shell_with(Some(""), None, &[], &login, &fallbacks).unwrap(), fish);
        assert_eq!(
            resolve_shell_with(None, None, &[], &[Some(nologin.to_string_lossy().into_owned())], &fallbacks).unwrap(),
            zsh
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn spawn_runs_commands_in_requested_shell() {
        let root = scratch_dir("spawn");
        let mut sh = spawn(&root, "printf '%s' sh-ok", Some("sh")).unwrap();
        let mut out = Vec::new();
        while let Some(chunk) = sh.recv().await {
            out.extend_from_slice(&chunk);
        }
        assert_eq!(sh.wait().await, Some(0));
        assert_eq!(String::from_utf8_lossy(&out), "sh-ok");

        if resolve_shell(Some("fish")).is_ok() {
            let mut fish = spawn(&root, "set -l v (printf '%s' fish-ok); and echo $v", Some("fish")).unwrap();
            let mut fish_out = Vec::new();
            while let Some(chunk) = fish.recv().await {
                fish_out.extend_from_slice(&chunk);
            }
            assert_eq!(fish.wait().await, Some(0));
            assert_eq!(String::from_utf8_lossy(&fish_out).trim(), "fish-ok");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn chat_shell_commands_fail_clearly_on_windows() {
        let root = scratch_dir("win-off");
        let err = match spawn(&root, "echo hi", None) {
            Ok(_) => panic!("chat shell commands must fail on Windows"),
            Err(err) => err,
        };
        assert!(err.to_string().contains("not supported on Windows"), "{err:#}");
        let _ = fs::remove_dir_all(&root);
    }
}
