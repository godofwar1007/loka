use super::{normal_path, windows_system_dir};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const GIT_BASH_HOLD_ENV: &[&str] = &["SystemRoot", "TEMP", "TMP", "USERPROFILE"];
const GIT_BASH_HOLD_SCRIPT: &str = "printf 'ok\\n'; read _";
const GIT_BASH_READY_TIMEOUT: Duration = Duration::from_secs(10);

fn git_bash_under(root: &Path, windows_dir: Option<&Path>) -> Option<PathBuf> {
    if root.parent().is_none() || windows_dir.is_some_and(|win| path_is_under_folder(root, win)) {
        return None;
    }
    let usr_bin = root.join("usr").join("bin");
    let usr_bash = usr_bin.join("bash.exe");
    if !usr_bash.is_file() || !usr_bin.join("cygpath.exe").is_file() {
        return None;
    }
    let bin_bash = root.join("bin").join("bash.exe");
    if bin_bash.is_file() {
        Some(bin_bash)
    } else {
        Some(usr_bash)
    }
}

fn git_install_root_for(dir: &Path) -> Option<&Path> {
    let name = dir.file_name()?.to_str()?;
    if name.eq_ignore_ascii_case("cmd") {
        return dir.parent();
    }
    if name.eq_ignore_ascii_case("bin") {
        let parent = dir.parent()?;
        let parent_name = parent.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if parent_name.eq_ignore_ascii_case("mingw64")
            || parent_name.eq_ignore_ascii_case("mingw32")
            || parent_name.eq_ignore_ascii_case("usr")
        {
            return parent.parent();
        }
        return Some(parent);
    }
    None
}

fn normalized_lower(path: &Path) -> Option<String> {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = normal_path(resolved).to_str()?.replace('/', "\\");
    Some(text.trim_end_matches('\\').to_ascii_lowercase())
}

fn path_is_under_folder(path: &Path, folder: &Path) -> bool {
    let (Some(child), Some(root)) = (normalized_lower(path), normalized_lower(folder)) else {
        return false;
    };
    child == root || child.starts_with(&format!("{root}\\"))
}

fn is_valid_configured_git_bash(path: &Path, windows_dir: Option<&Path>) -> bool {
    let is_bash_exe = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("bash.exe"));
    path.is_absolute()
        && path.is_file()
        && is_bash_exe
        && !windows_dir.is_some_and(|win| path_is_under_folder(path, win))
}

pub(crate) fn resolve_git_bash(
    claude_bash: Option<&OsStr>,
    path_env: Option<&OsStr>,
    program_files: Option<&OsStr>,
    windows_dir: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(configured) = claude_bash.filter(|v| !v.is_empty()).map(PathBuf::from) {
        if is_valid_configured_git_bash(&configured, windows_dir) {
            return Some(configured);
        }
        tracing::warn!(
            path = %configured.display(),
            "Ignoring CLAUDE_CODE_GIT_BASH_PATH because it must point to a Git Bash bash.exe outside the Windows folder"
        );
    }
    if let Some(path_env) = path_env {
        for dir in std::env::split_paths(path_env) {
            if !dir.is_absolute() || !dir.join("git.exe").is_file() {
                continue;
            }
            if let Some(root) = git_install_root_for(&dir) {
                if let Some(found) = git_bash_under(root, windows_dir) {
                    return Some(found);
                }
            }
        }
    }
    let default_root = program_files
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"))
        .join("Git");
    git_bash_under(&default_root, windows_dir)
}

fn find_git_bash() -> Option<PathBuf> {
    let win_dir = git_bash_work_dir();
    resolve_git_bash(
        std::env::var_os("CLAUDE_CODE_GIT_BASH_PATH").as_deref(),
        std::env::var_os("PATH").as_deref(),
        std::env::var_os("ProgramFiles").as_deref(),
        Some(&win_dir),
    )
}

const GIT_BASH_RUN_SCRIPT: &str = "eval \"unset LOKA_SCRIPT\n$LOKA_SCRIPT\"";

pub fn shell_command(script: &str) -> Option<tokio::process::Command> {
    let mut command = tokio::process::Command::new(find_git_bash()?);
    command.args(["-c", GIT_BASH_RUN_SCRIPT]).env("LOKA_SCRIPT", script);
    Some(command)
}

fn git_bash_work_dir() -> PathBuf {
    windows_system_dir()
        .and_then(|dir| dir.parent().map(Path::to_path_buf))
        .filter(|dir| dir.is_dir())
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

fn git_bash_command(bash: &Path, work_dir: &Path, script: &str) -> std::process::Command {
    let mut cmd = std::process::Command::new(bash);
    cmd.args(["--noprofile", "--norc", "-c", script])
        .current_dir(work_dir)
        .env_clear()
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    for name in GIT_BASH_HOLD_ENV {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
    if std::env::var_os("SystemRoot").is_none() {
        cmd.env("SystemRoot", work_dir);
    }
    cmd
}

fn wait_for_ready_line(stdout: std::process::ChildStdout, timeout: Duration, cancel: &AtomicBool) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::{BufRead, BufReader};
        let mut line = String::new();
        let ok = BufReader::new(stdout).read_line(&mut line).is_ok() && line.trim() == "ok";
        let _ = tx.send(ok);
    });
    let deadline = Instant::now() + timeout;
    loop {
        if cancel.load(Ordering::Acquire) {
            return false;
        }
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return false;
        };
        match rx.recv_timeout(left.min(Duration::from_millis(50))) {
            Ok(ok) => return ok,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return false,
        }
    }
}

struct RunningGitBash {
    child: std::process::Child,
    guard: crate::platform::process::ProcessTreeGuard,
}

impl Drop for RunningGitBash {
    fn drop(&mut self) {
        self.guard.terminate_force();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
struct GitBashHold {
    running: Option<RunningGitBash>,
    warned: bool,
    cancel: Arc<AtomicBool>,
}

impl GitBashHold {
    fn start() -> Self {
        let mut hold = Self::default();
        hold.restart_once();
        hold
    }

    fn warn_once(&mut self, message: impl std::fmt::Display) {
        if !self.warned {
            tracing::warn!(target: "loka_agent", "{message}");
            self.warned = true;
        }
    }

    fn check_running(&mut self) -> bool {
        let Some(running) = self.running.as_mut() else {
            return false;
        };
        match running.child.try_wait() {
            Ok(None) => {
                self.warned = false;
                true
            }
            Ok(Some(status)) => {
                self.warn_once(format!("Runner Git Bash exited early ({status}); restarting it"));
                self.running = None;
                false
            }
            Err(error) => {
                self.warn_once(format!("Could not check runner Git Bash ({error}); restarting it"));
                self.running = None;
                false
            }
        }
    }

    fn restart_once(&mut self) {
        if self.cancel.load(Ordering::Acquire) {
            return;
        }
        let Some(bash) = find_git_bash() else {
            self.warn_once("Git Bash was not found on this PC; quests that use /tmp may share a quest temp folder");
            return;
        };
        let work_dir = git_bash_work_dir();
        let mut cmd = git_bash_command(&bash, &work_dir, GIT_BASH_HOLD_SCRIPT);
        let (mut child, guard) = match crate::platform::process::ProcessTreeGuard::spawn_std(&mut cmd) {
            Ok(spawned) => spawned,
            Err(error) => {
                self.warn_once(format!(
                    "Could not start runner Git Bash at {} ({error}); quests that use /tmp may share a quest temp folder",
                    bash.display()
                ));
                return;
            }
        };
        let Some(stdout) = child.stdout.take() else {
            guard.terminate_force();
            let _ = child.wait();
            return;
        };
        let ready = wait_for_ready_line(stdout, GIT_BASH_READY_TIMEOUT, &self.cancel);
        let alive = ready && matches!(child.try_wait(), Ok(None));
        if !alive {
            guard.terminate_force();
            let _ = child.wait();
            if !self.cancel.load(Ordering::Acquire) {
                self.warn_once(format!("Runner Git Bash at {} ended before it became ready", bash.display()));
            }
            return;
        }
        self.running = Some(RunningGitBash { child, guard });
    }
}

#[derive(Default)]
pub struct GitBashWatcher {
    hold: Option<GitBashHold>,
    restarting: Option<tokio::task::JoinHandle<GitBashHold>>,
    cancel: Arc<AtomicBool>,
}

impl GitBashWatcher {
    fn new(hold: GitBashHold) -> Self {
        let cancel = hold.cancel.clone();
        Self { hold: Some(hold), restarting: None, cancel }
    }

    pub async fn start() -> Self {
        Self::new(tokio::task::spawn_blocking(GitBashHold::start).await.unwrap_or_default())
    }

    pub async fn collect_finished(&mut self) {
        if let Some(finished) = self.restarting.take_if(|task| task.is_finished()) {
            self.hold = finished.await.ok();
        }
    }

    pub fn ensure_running_in_background(&mut self) {
        let Some(mut hold) = self.hold.take() else {
            return;
        };
        if hold.check_running() {
            self.hold = Some(hold);
            return;
        }
        self.restarting = Some(tokio::task::spawn_blocking(move || {
            hold.restart_once();
            hold
        }));
    }
}

impl Drop for GitBashWatcher {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use uuid::Uuid;

    #[test]
    fn git_bash_is_looked_up_in_order_and_never_taken_from_the_path_or_beside_a_shim() {
        let root = std::env::temp_dir().join(format!("loka-git-bash-{}", Uuid::new_v4().simple()));
        let file = |name: &str| {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"").unwrap();
            path
        };
        let git_folder = |name: &str| {
            file(&format!("{name}/usr/bin/cygpath.exe"));
            file(&format!("{name}/usr/bin/bash.exe"))
        };
        let below = |program: PathBuf| program.parent().unwrap().to_path_buf();

        let (wsl, windows_bash) = (below(file("wsl/bash.exe")), file("Windows/System32/bash.exe"));
        let (configured, text_file) = (file("configured/bin/bash.exe"), file("not_bash.txt"));
        let (path_git, path_bash) = (below(file("path-git/cmd/git.exe")), file("path-git/bin/bash.exe"));
        let (mingw_git, mingw_bash) = (below(file("portable-git/mingw64/bin/git.exe")), file("portable-git/bin/bash.exe"));
        let (shims, beside) = (below(file("tools/shims/git.exe")), below(file("tools/bin/git.exe")));
        file("tools/bin/bash.exe");
        file("bin/bash.exe");
        for name in ["path-git", "portable-git"] {
            git_folder(name);
        }
        let installed_bash = git_folder("pf/Git");
        let (windows_dir, installed, nothing) = (root.join("Windows"), root.join("pf"), root.join("empty"));

        let found = |configured: Option<&OsStr>, path: &[&Path], program_files: &Path| {
            resolve_git_bash(configured, Some(&std::env::join_paths(path).unwrap()), Some(program_files.as_os_str()), Some(&windows_dir))
        };
        let relative = [Path::new("."), Path::new("relative")];
        assert_eq!(found(None, &[&wsl], &nothing), None);
        assert_eq!(found(Some(OsStr::new(r"relative\bash.exe")), &relative, &nothing), None);
        assert_eq!(found(None, &[&shims, &beside], &nothing), None);
        assert_eq!(found(None, &[&wsl], &installed), Some(installed_bash.clone()));
        assert_eq!(found(None, &[&shims, &beside], &installed), Some(installed_bash));
        assert_eq!(found(None, &[&shims, &mingw_git], &installed), Some(mingw_bash));
        for refused in [None, Some(&text_file), Some(&windows_bash)] {
            assert_eq!(found(refused.map(|path| path.as_os_str()), &[&wsl, &path_git], &installed), Some(path_bash.clone()), "{refused:?}");
        }
        assert_eq!(found(Some(configured.as_os_str()), &[&wsl, &path_git], &installed), Some(configured.clone()));
        let _ = std::fs::remove_dir_all(&root);
    }

    async fn a_hung_git_bash_is_restarted_once_beside_the_caller() {
        let dir = std::env::temp_dir().join(format!("loka-hung-git-bash-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let (source, bash) = (dir.join("hung.rs"), dir.join("bash.exe"));
        let code = r#"fn main() { std::fs::write(std::env::current_exe().unwrap().with_file_name(std::process::id().to_string() + ".start"), "").unwrap(); std::thread::sleep(std::time::Duration::from_secs(60)); }"#;
        std::fs::write(&source, code).unwrap();
        assert!(std::process::Command::new("rustc").args(["--edition", "2021", "-o"]).args([&bash, &source]).status().unwrap().success());
        let started = || -> Vec<u32> {
            let names = std::fs::read_dir(&dir).unwrap().flatten().map(|entry| entry.path());
            names.filter(|path| path.extension().is_some_and(|kind| kind == "start")).map(|path| path.file_stem().unwrap().to_str().unwrap().parse().unwrap()).collect()
        };
        let configured = std::env::var_os("CLAUDE_CODE_GIT_BASH_PATH");
        std::env::set_var("CLAUDE_CODE_GIT_BASH_PATH", &bash);
        let mut watcher = GitBashWatcher::new(GitBashHold::default());
        let waited = Instant::now();
        let mut slowest = Duration::ZERO;
        while waited.elapsed() < Duration::from_secs(4) {
            let asked = Instant::now();
            watcher.collect_finished().await;
            watcher.ensure_running_in_background();
            slowest = slowest.max(asked.elapsed());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        match configured {
            Some(path) => std::env::set_var("CLAUDE_CODE_GIT_BASH_PATH", path),
            None => std::env::remove_var("CLAUDE_CODE_GIT_BASH_PATH"),
        }
        let pids = started();
        drop(watcher);
        let stopping = Instant::now();
        while pids.iter().any(|pid| crate::platform::process::is_process_alive(*pid)) && stopping.elapsed() < Duration::from_secs(5) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(pids.len(), 1, "{pids:?}");
        assert!(slowest < Duration::from_secs(1), "the caller waited {slowest:?} for a hung Git Bash");
        assert!(!crate::platform::process::is_process_alive(pids[0]), "a hung Git Bash outlived its watcher");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn git_bash_hold_command_starts_with_clean_environment_and_neutral_folder() {
        let work_dir = git_bash_work_dir();
        let cmd = git_bash_command(Path::new(r"C:\Program Files\Git\bin\bash.exe"), &work_dir, GIT_BASH_HOLD_SCRIPT);
        assert_eq!(cmd.get_current_dir(), Some(work_dir.as_path()));
        let envs: Vec<(String, Option<OsString>)> = cmd
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(OsStr::to_os_string)))
            .collect();
        assert!(envs.iter().all(|(k, _)| GIT_BASH_HOLD_ENV.contains(&k.as_str())), "{envs:?}");
        assert!(!envs.iter().any(|(k, _)| k.eq_ignore_ascii_case("WORLD_RUNNER_TOKEN")));
        assert!(!envs.iter().any(|(k, _)| k.eq_ignore_ascii_case("CARGO_PKG_NAME")));

        if let Some(bash) = find_git_bash() {
            let mut probe = git_bash_command(&bash, &work_dir, "env");
            probe.stdin(std::process::Stdio::null());
            let out = probe.output().unwrap();
            assert!(out.status.success());
            let env_text = String::from_utf8_lossy(&out.stdout);
            assert!(!env_text.contains("CARGO_PKG_NAME="), "{env_text}");
            assert!(!env_text.contains("WORLD_RUNNER_TOKEN="), "{env_text}");

            let mut hold = GitBashHold::start();
            assert!(hold.check_running());
            let first_pid = hold.running.as_ref().unwrap().child.id();
            hold.running.as_mut().unwrap().guard.terminate_force();
            let _ = hold.running.as_mut().unwrap().child.wait();
            assert!(!hold.check_running());
            assert!(hold.warned);
            hold.restart_once();
            assert!(hold.check_running());
            assert!(!hold.warned);
            let second_pid = hold.running.as_ref().unwrap().child.id();
            assert_ne!(first_pid, second_pid);
            drop(hold);
            assert!(!crate::platform::process::is_process_alive(second_pid));
        }
        a_hung_git_bash_is_restarted_once_beside_the_caller().await;
    }
}
