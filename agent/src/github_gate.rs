use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result};
use futures_util::future::BoxFuture;
use loka_shared::platform::ipc::{IpcListener, IpcStream, SyncIpcStream};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing::warn;
use uuid::Uuid;

pub const SOCKET_ENV: &str = "WORLD_GITHUB_GATE";
pub const SHIMS_ENV: &str = "WORLD_GITHUB_SHIMS";
pub const ORIG_ZDOTDIR_ENV: &str = "LOKA_ORIG_ZDOTDIR";
pub const HIDDEN_LOGINS: &[&str] = &["~/.config/gh", "~/.git-credentials", "~/.config/git/credentials"];
pub const PROMPT_NOTE: &str = "GitHub in this run goes through Loka: `gh` and `git` work only for this quest's repository. Use `gh` (or `attach_repo` first on repo-less quests) for connected repos, and external GitHub MCP tools only for cross-repo reads outside the attached repo. Use `gh` for pull requests, issues, checks, workflow runs, `gh api repos/{owner}/{repo}/...` and `gh api graphql` on this repository, which also make commits, move or delete branches, change files and resolve review threads through GitHub (createCommitOnBranch and contents commits are signed by GitHub, REST git/commits ones are not). `git clone`, `git fetch`, `git ls-remote` and `git push` of your own branches work; `git pull` does not (fetch, then merge or rebase), and pushing the default branch or tags is refused. When a command is refused, the message says what is allowed: do not look for another way around it.";

pub const PROMPT_NOTE_NO_REPO: &str = "GitHub in this run goes through Loka, and no repository is attached to this quest yet, so `gh` has no repo-scoped token yet. If this work needs a connected GitHub repository, call `attach_repo` with `owner/repo` to attach it and unlock `gh` and `git` right away without restarting. Use `gh` (or `attach_repo` first on repo-less quests) for connected repos, and external GitHub MCP tools only for cross-repo reads outside the attached repo.";

const TOOLS: [&str; 2] = ["gh", "git"];
const ZDOT_FILES: [&str; 4] = [".zshenv", ".zprofile", ".zshrc", ".zlogin"];
const TEMP_PREFIX: &str = "loka-github-";
const NETWORK: [&str; 5] = ["fetch", "push", "ls-remote", "pull", "clone"];
const REQUEST_LIMIT: u64 = 2 * 1024 * 1024;
const STDIN_LIMIT: usize = 1024 * 1024;
const REPLY_LIMIT: u64 = 64 * 1024 * 1024;
const COMMAND_WAIT: Duration = Duration::from_secs(30 * 60);
const SILENT: &str = "Loka's GitHub service on this Mac is not answering, so GitHub cannot be reached in this run. Say so in your report; it comes back when Loka restarts.";
const OUTSIDE_A_RUN: &str = "GitHub here only works inside a Loka run that was given it.";
const NO_REPO: &str = "This run has no GitHub repository attached yet, so gh has no repo-scoped token. Call `attach_repo` with a connected `owner/repo` and retry.";
const ALLOWED: &str = "gh here works only on this quest's repository: pr (not checkout), issue (not delete, transfer or develop), run view/list/watch/rerun/download/cancel, workflow view/list/run, release view/list/download, repo view, label list/create/edit, api under repos/{owner}/{repo} and api graphql on this repository.";
const NO_BROWSER: &str = "Opening a browser on this Mac is not available from a run.";
const OUTSIDE_FILES: &str = "Files given to gh must be inside the quest folder or your temp folder.";
const NO_PULL: &str = "git pull is not available here: run git fetch, then git merge or git rebase.";
const STOPPED: &str = "Loka stopped this run or handed its work to another attempt, so it can no longer push or use GitHub. Stop working and end your turn.";

type Pids = Arc<Mutex<Vec<crate::cli::ProcessRoot>>>;

pub type LeaseCheck = Arc<dyn Fn(Uuid) -> BoxFuture<'static, Option<bool>> + Send + Sync>;
pub type RepoCheck = Arc<dyn Fn(Uuid) -> BoxFuture<'static, Option<(String, Option<String>)>> + Send + Sync>;

#[derive(Clone)]
struct Fence {
    lease: Uuid,
    check: Option<LeaseCheck>,
    repo_check: Option<RepoCheck>,
}

impl Fence {
    async fn stopped(&self) -> bool {
        match &self.check {
            Some(check) => check(self.lease).await == Some(false),
            None => false,
        }
    }

    async fn refresh_repo(&self) -> Option<(String, Vec<String>)> {
        let check = self.repo_check.as_ref()?;
        let (repo, base_branch) = check(self.lease).await?;
        set_repo(self.lease, &repo, base_branch.as_deref())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub repo: Option<String>,
    pub workdir: PathBuf,
    pub files: Vec<PathBuf>,
    pub protected: Vec<String>,
}

struct Run {
    grant: Grant,
    pids: Pids,
    check: Option<LeaseCheck>,
    repo_check: Option<RepoCheck>,
}

static RUNS: Mutex<BTreeMap<Uuid, Run>> = Mutex::new(BTreeMap::new());

pub struct OpenRun(Uuid);

impl OpenRun {
    pub fn new(lease_id: Uuid, grant: Grant, pids: Pids, check: Option<LeaseCheck>) -> Self {
        RUNS.lock().unwrap().insert(lease_id, Run { grant, pids, check, repo_check: None });
        Self(lease_id)
    }

    pub fn with_repo_check(self, repo_check: RepoCheck) -> Self {
        if let Some(run) = RUNS.lock().unwrap().get_mut(&self.0) {
            run.repo_check = Some(repo_check);
        }
        self
    }
}

pub fn set_repo(lease_id: Uuid, repo: &str, base_branch: Option<&str>) -> Option<(String, Vec<String>)> {
    let clean = repo_name(repo)?;
    let mut runs = RUNS.lock().unwrap();
    let run = runs.get_mut(&lease_id)?;
    let add_protected = |protected: &mut Vec<String>| {
        if let Some(branch) = base_branch.map(str::trim).filter(|b| !b.is_empty()) {
            protected.push(branch.to_string());
            protected.sort();
            protected.dedup();
        }
    };
    match &run.grant.repo {
        Some(existing) if existing.eq_ignore_ascii_case(&clean) => {
            let existing = existing.clone();
            add_protected(&mut run.grant.protected);
            Some((existing, run.grant.protected.clone()))
        }
        Some(_) => None,
        None => {
            run.grant.repo = Some(clean.clone());
            add_protected(&mut run.grant.protected);
            Some((clean, run.grant.protected.clone()))
        }
    }
}

impl Drop for OpenRun {
    fn drop(&mut self) {
        RUNS.lock().unwrap().remove(&self.0);
    }
}
pub(crate) fn spawned_by(pids: &Mutex<Vec<crate::cli::ProcessRoot>>, pid: u32) -> bool {
    pids.lock().unwrap().iter().any(|root| root.id.pid == pid && root.id.still_matches())
}

fn run_for_process(pid: u32) -> Option<(Grant, Fence)> {
    let runs = RUNS.lock().unwrap();
    let mut current = pid;
    for _ in 0..64 {
        if let Some((lease, run)) = runs.iter().find(|(_, run)| spawned_by(&run.pids, current)) {
            return Some((run.grant.clone(), Fence { lease: *lease, check: run.check.clone(), repo_check: run.repo_check.clone() }));
        }
        current = crate::cli::parent_pid(current).filter(|parent| *parent > 1)?;
    }
    None
}

struct Place {
    socket: PathBuf,
    shims: PathBuf,
}

static PLACE: OnceLock<Place> = OnceLock::new();

pub fn environment() -> Option<[(String, String); 2]> {
    let place = PLACE.get()?;
    Some([
        (SOCKET_ENV.to_string(), place.socket.display().to_string()),
        (SHIMS_ENV.to_string(), place.shims.display().to_string()),
    ])
}

pub(crate) fn shims_and_socket() -> Option<(&'static Path, &'static Path)> {
    PLACE.get().map(|place| (place.shims.as_path(), place.socket.as_path()))
}

fn is_shims_dir(dir: &Path) -> bool {
    dir.file_name().is_some_and(|name| name == "bin")
        && dir.parent().and_then(Path::file_name).and_then(|name| name.to_str()).is_some_and(|name| name.starts_with(TEMP_PREFIX))
}

pub fn path_without_stale_shims(path: Option<&std::ffi::OsStr>) -> Option<OsString> {
    let path = path?;
    let dirs: Vec<PathBuf> = std::env::split_paths(path).collect();
    if !dirs.iter().any(|dir| is_shims_dir(dir)) {
        return None;
    }
    let cleaned: Vec<PathBuf> = dirs.into_iter().filter(|dir| !is_shims_dir(dir)).collect();
    Some(std::env::join_paths(cleaned).unwrap_or_default())
}

pub fn path_with_shims(shims: &str, path: Option<&std::ffi::OsStr>) -> OsString {
    let mut dirs = vec![PathBuf::from(shims)];
    if let Some(path) = path {
        dirs.extend(std::env::split_paths(path).filter(|dir| dir.as_os_str() != shims && !is_shims_dir(dir)));
    }
    std::env::join_paths(dirs).unwrap_or_else(|_| OsString::from(shims))
}

fn zdot_script(rc: &str) -> String {
    format!(
        "if [ -n \"${{{ORIG_ZDOTDIR_ENV}:-}}\" ] && [ -r \"${{{ORIG_ZDOTDIR_ENV}}}/{rc}\" ]; then\n\
           . \"${{{ORIG_ZDOTDIR_ENV}}}/{rc}\"\n\
         elif [ -z \"${{{ORIG_ZDOTDIR_ENV}:-}}\" ] && [ -r \"${{HOME}}/{rc}\" ]; then\n\
           . \"${{HOME}}/{rc}\"\n\
         fi\n\
         if [ -n \"${{{SHIMS_ENV}:-}}\" ]; then\n\
           case \":${{PATH}}:\" in\n\
             \":${{{SHIMS_ENV}}}:\"*) ;;\n\
             *) PATH=\"${{{SHIMS_ENV}}}:${{PATH}}\"; export PATH ;;\n\
           esac\n\
         fi\n"
    )
}

fn install_zdot(shims: &Path) -> Result<()> {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    let zdot = shims.join("zdot");
    std::fs::create_dir_all(&zdot)?;
    #[cfg(unix)]
    std::fs::set_permissions(&zdot, std::fs::Permissions::from_mode(0o755))?;
    for rc in ZDOT_FILES {
        let path = zdot.join(rc);
        std::fs::write(&path, zdot_script(rc))?;
        #[cfg(unix)]
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))?;
    }
    Ok(())
}

fn strip_host_shims(cmd: &mut tokio::process::Command) {
    let existing = cmd.as_std().get_envs().find(|(name, _)| *name == "PATH").and_then(|(_, value)| value.map(std::ffi::OsStr::to_os_string));
    let host = std::env::var_os("PATH");
    if let Some(cleaned) = path_without_stale_shims(existing.as_deref().or(host.as_deref())) {
        cmd.env("PATH", cleaned);
    }
}

pub fn give_shims(cmd: &mut tokio::process::Command, environment: &BTreeMap<String, String>) -> bool {
    let existing = cmd.as_std().get_envs().find(|(name, _)| *name == "PATH").and_then(|(_, value)| value.map(std::ffi::OsStr::to_os_string));
    let host = std::env::var_os("PATH");
    let current = existing.as_deref().or(host.as_deref());
    let Some(shims) = environment.get(SHIMS_ENV).map(String::as_str).filter(|s| !s.is_empty()) else {
        if let Some(cleaned) = path_without_stale_shims(current) {
            cmd.env("PATH", cleaned);
        }
        return false;
    };
    let path = path_with_shims(shims, current);
    cmd.env("PATH", path).env_remove("GH_TOKEN").env_remove("GITHUB_TOKEN");
    let zdot = Path::new(shims).join("zdot");
    if zdot.is_dir() {
        let existing_zdot = cmd
            .as_std()
            .get_envs()
            .find(|(name, _)| *name == "ZDOTDIR")
            .and_then(|(_, value)| value.map(std::ffi::OsStr::to_os_string))
            .or_else(|| std::env::var_os("ZDOTDIR"));
        if let Some(orig) = existing_zdot.filter(|orig| !orig.is_empty() && Path::new(orig) != zdot) {
            cmd.env(ORIG_ZDOTDIR_ENV, orig);
        }
        cmd.env("ZDOTDIR", &zdot);
    }
    true
}

pub fn login_paths(home: Option<&Path>, gh_config_dir: Option<OsString>, xdg_config_home: Option<OsString>) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = HIDDEN_LOGINS.iter().filter_map(|path| path.strip_prefix("~/").and_then(|rest| home.map(|home| home.join(rest)))).collect();
    paths.extend(gh_config_dir.filter(|dir| !dir.is_empty()).map(PathBuf::from));
    if let Some(xdg) = xdg_config_home.filter(|dir| !dir.is_empty()).map(PathBuf::from) {
        paths.extend([xdg.join("gh"), xdg.join("git/credentials")]);
    }
    paths
}

pub async fn start(root: &Path) -> Result<()> {
    anyhow::ensure!(cfg!(unix), "the GitHub gate is not available on Windows yet");
    if PLACE.get().is_some() {
        return Ok(());
    }
    let spaced = |path: &Path| path.to_string_lossy().chars().any(char::is_whitespace);
    let wanted = root.join(format!("github-{}", std::process::id()));
    let dir = if spaced(&wanted) || wanted.as_os_str().len() > 80 { std::env::temp_dir().join(format!("{TEMP_PREFIX}{}", std::process::id())) } else { wanted };
    let shims = dir.join("bin");
    std::fs::create_dir_all(&shims)?;
    let socket = dir.join("gate.sock");
    let _ = std::fs::remove_file(&socket);
    let listener = IpcListener::bind(&socket).with_context(|| format!("could not open the GitHub gate socket {}", socket.display()))?;
    crate::cli::share_with_jobs(&socket, 0o666)?;
    let exe = std::env::current_exe()?;
    for tool in TOOLS {
        let shim = shims.join(tool);
        if std::fs::read_link(&shim).ok().as_deref() != Some(exe.as_path()) {
            let _ = std::fs::remove_file(&shim);
            #[cfg(unix)]
            std::os::unix::fs::symlink(&exe, &shim).with_context(|| format!("could not link the GitHub shim at {}", shim.display()))?;
        }
    }
    install_zdot(&shims)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755))?;
        std::fs::set_permissions(&shims, std::fs::Permissions::from_mode(0o755))?;
    }
    if PLACE.set(Place { socket, shims }).is_err() {
        return Ok(());
    }
    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    tokio::spawn(async move {
                        if let Err(error) = answer(stream).await {
                            warn!(error = %format!("{error:#}"), "GitHub gate request refused");
                        }
                    });
                }
                Err(error) => {
                    warn!(error = %format!("{error:#}"), "GitHub gate socket accept failed");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    });
    Ok(())
}

pub async fn grant_for(workdir: &Path, repo: Option<&str>, base_branch: Option<&str>) -> Grant {
    let workdir = workdir.canonicalize().unwrap_or_else(|_| workdir.to_path_buf());
    let repo = match repo.and_then(repo_name) {
        Some(repo) => Some(repo),
        None => {
            let output = crate::cli::workspace_command("git", &workdir)
                .await
                .args(["remote", "get-url", "origin"])
                .stdin(std::process::Stdio::null())
                .output()
                .await
                .ok()
                .filter(|output| output.status.success());
            output.and_then(|output| repo_of_url(String::from_utf8_lossy(&output.stdout).trim()))
        }
    };
    let mut files = vec![workdir.clone()];
    files.extend(crate::cli::private_temp_dir(&workdir).and_then(|dir| dir.canonicalize().ok()));
    let mut protected: Vec<String> = ["main", "master"].iter().map(|name| name.to_string()).collect();
    protected.extend(base_branch.map(str::to_string));
    protected.sort();
    protected.dedup();
    Grant { repo, workdir, files, protected }
}

#[derive(Serialize, Deserialize)]
struct Request {
    tool: String,
    args: Vec<String>,
    cwd: PathBuf,
    #[serde(default)]
    stdin: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Reply {
    Done { code: i32, stdout: String, stderr: String },
    Refused { message: String },
    Local,
}

fn refused(message: impl Into<String>) -> Reply {
    Reply::Refused { message: message.into() }
}

async fn answer(mut stream: IpcStream) -> Result<()> {
    let pid = stream.peer_cred()?.pid().context("GitHub gate peer has no pid")? as u32;
    let mut asked = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), (&mut stream).take(REQUEST_LIMIT).read_to_end(&mut asked))
        .await
        .context("GitHub gate peer asked nothing")??;
    let reply = match (run_for_process(pid), serde_json::from_slice::<Request>(&asked)) {
        (None, _) => refused(OUTSIDE_A_RUN),
        (_, Err(_)) => refused("unknown request"),
        (Some((grant, fence)), Ok(request)) => serve(&grant, &fence, request).await,
    };
    stream.write_all(&serde_json::to_vec(&reply)?).await?;
    stream.shutdown().await?;
    Ok(())
}

async fn serve(grant: &Grant, fence: &Fence, request: Request) -> Reply {
    let Ok(cwd) = request.cwd.canonicalize() else {
        return refused("the current folder could not be read");
    };
    match request.tool.as_str() {
        "gh" => serve_gh(grant, fence, &cwd, &request.args, request.stdin).await,
        "git" => serve_git(grant, fence, &cwd, &request.args).await,
        _ => refused("unknown tool"),
    }
}

fn inside(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| path.starts_with(root))
}

fn file_allowed(cwd: &Path, roots: &[PathBuf], value: &str, write: bool) -> bool {
    if value == "-" && !write {
        return true;
    }
    let path = cwd.join(value);
    let real = if write && !path.exists() { path.parent().and_then(|parent| parent.canonicalize().ok()) } else { path.canonicalize().ok() };
    real.is_some_and(|real| inside(&real, roots))
}

async fn serve_gh(grant: &Grant, fence: &Fence, cwd: &Path, args: &[String], stdin: Option<String>) -> Reply {
    let resolved_repo = match grant.repo.as_deref() {
        Some(repo) => repo.to_string(),
        None => match fence.refresh_repo().await {
            Some((repo, _)) => repo,
            None => return refused(NO_REPO),
        },
    };
    let repo = resolved_repo.as_str();
    if !inside(cwd, &grant.files) {
        return refused("Run gh from inside the quest folder.");
    }
    let vetted = async {
        let (owned, dir, name, roots) = (args.to_vec(), cwd.to_path_buf(), repo.to_string(), grant.files.clone());
        let ((args, stdin), scope) = tokio::task::spawn_blocking(move || vetted_request(&owned, &dir, stdin, &name, &roots)).await.map_err(|error| error.to_string())??;
        if let Some(scope) = scope {
            vet_graphql(cwd, repo, &scope).await?;
        }
        Ok::<_, String>((args, stdin))
    };
    let (args, stdin) = match vetted.await {
        Ok(vetted) => vetted,
        Err(message) => return refused(message),
    };
    if fence.stopped().await {
        return refused(STOPPED);
    }
    let mut cmd = gh_command(cwd, repo).await;
    cmd.args(args);
    run(cmd, stdin).await
}

async fn gh_command(cwd: &Path, repo: &str) -> tokio::process::Command {
    let mut cmd = crate::cli::workspace_command("gh", cwd).await;
    cmd.env("GH_REPO", repo)
        .env("GH_HOST", "github.com")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_SPINNER_DISABLED", "1")
        .env("GH_PAGER", "cat")
        .env("PAGER", "cat")
        .env("NO_COLOR", "1")
        .env_remove("GH_ENTERPRISE_TOKEN")
        .env_remove("GITHUB_ENTERPRISE_TOKEN");
    strip_host_shims(&mut cmd);
    cmd
}

async fn serve_git(grant: &Grant, fence: &Fence, cwd: &Path, args: &[String]) -> Reply {
    let (resolved_repo, base_protected) = match grant.repo.as_deref() {
        Some(repo) => (repo.to_string(), grant.protected.clone()),
        None => match fence.refresh_repo().await {
            Some(found) => found,
            None => return Reply::Local,
        },
    };
    let repo = resolved_repo.as_str();
    if let Some(("clone", sub_args)) = git_subcommand(args) {
        return serve_git_clone(grant, fence, repo, cwd, args, sub_args).await;
    }
    let (dirs, rest) = match git_globals(args) {
        Ok(parsed) => parsed,
        Err(message) => return refused(message),
    };
    let dir = dirs.iter().fold(cwd.to_path_buf(), |dir, next| dir.join(next));
    let Ok(dir) = dir.canonicalize() else {
        return Reply::Local;
    };
    let Some((sub, sub_args)) = rest.split_first() else {
        return Reply::Local;
    };
    if !inside(&dir, &grant.files) {
        return Reply::Local;
    }
    let top = match git_line(&dir, &["rev-parse", "--show-toplevel"]).await.and_then(|top| PathBuf::from(top).canonicalize().ok()) {
        Some(top) => Some(top),
        None if git_line(&dir, &["rev-parse", "--is-bare-repository"]).await.as_deref() == Some("true") => {
            git_line(&dir, &["rev-parse", "--git-dir"])
                .await
                .map(|git_dir| {
                    let path = PathBuf::from(git_dir);
                    if path.is_absolute() { path } else { dir.join(path) }
                })
                .and_then(|path| path.canonicalize().ok())
        }
        None => None,
    };
    let run_dir = match top {
        Some(top) => {
            if !inside(&top, &grant.files) {
                return Reply::Local;
            }
            top
        }
        None if *sub == "ls-remote" => dir.clone(),
        None => return Reply::Local,
    };
    let parsed = match parse_network(sub, sub_args) {
        Ok(parsed) => parsed,
        Err(message) => return refused(message),
    };
    let current = git_line(&run_dir, &["symbolic-ref", "--short", "-q", "HEAD"]).await;
    let remote = match parsed.remote.clone() {
        Some(remote) => remote,
        None => default_remote(&run_dir, sub, current.as_deref()).await,
    };
    let urls = remote_urls(&run_dir, &remote, sub == "push").await;
    let matching = urls
        .iter()
        .filter(|url| strict_github_clone_repo(url).is_some_and(|found| found.eq_ignore_ascii_case(repo)))
        .count();
    if matching == 0 {
        return Reply::Local;
    }
    if matching != urls.len() {
        return refused(format!("the remote {remote} points somewhere besides {repo}"));
    }
    if sub == "pull" {
        return refused(NO_PULL);
    }
    if sub == "push" {
        let mut protected = base_protected;
        if let Some(head) = git_line(&run_dir, &["symbolic-ref", "--short", "-q", &format!("refs/remotes/{remote}/HEAD")]).await {
            protected.push(head.strip_prefix(&format!("{remote}/")).unwrap_or(&head).to_string());
        }
        let targets = match push_targets(&parsed.refspecs, current.as_deref()) {
            Ok(targets) => targets,
            Err(message) => return refused(message),
        };
        if let Some(branch) = targets.iter().find(|branch| protected.contains(branch)) {
            return refused(format!("pushing {branch}, the default branch, is not allowed from a run: push your own branch and let Loka open the pull request"));
        }
        for spec in &parsed.refspecs {
            let source = spec.trim_start_matches('+').split(':').next().unwrap_or_default();
            if !source.is_empty() && !source.starts_with("refs/") && git_line(&run_dir, &["rev-parse", "--verify", "-q", &format!("refs/tags/{source}")]).await.is_some() {
                return refused("pushing tags is not allowed from a run");
            }
        }
    }
    if fence.stopped().await {
        return refused(STOPPED);
    }
    let mut cmd = crate::cli::workspace_command("git", &run_dir).await;
    strip_host_shims(&mut cmd);
    crate::git::workspace::append_git_config(
        &mut cmd,
        &[("url.https://github.com/.insteadOf", "git@github.com:"), ("url.https://github.com/.insteadOf", "ssh://git@github.com/")],
    );
    cmd.arg(sub);
    cmd.args(&parsed.flags);
    cmd.arg(&remote);
    cmd.args(explicit_refspecs(sub, &parsed.refspecs, current.as_deref()));
    run(cmd, None).await
}

async fn serve_git_clone(grant: &Grant, fence: &Fence, repo: &str, cwd: &Path, args: &[String], sub_args: &[String]) -> Reply {
    let Ok((dirs, _)) = git_globals(args) else {
        return Reply::Local;
    };
    let parsed = match parse_clone(sub_args) {
        Ok(parsed) => parsed,
        Err(message) => {
            return if sub_args.iter().any(|arg| is_attached_clone_url(arg, repo)) {
                refused(message)
            } else {
                Reply::Local
            };
        }
    };
    let Some(parsed_repo) = strict_github_clone_repo(&parsed.source) else {
        if is_github_clone_url(&parsed.source) {
            return refused("Invalid GitHub repository URL for git clone.");
        }
        return Reply::Local;
    };
    if !parsed_repo.eq_ignore_ascii_case(repo) {
        return Reply::Local;
    }
    let dir = dirs.iter().fold(cwd.to_path_buf(), |dir, next| dir.join(next));
    let Ok(dir) = dir.canonicalize() else {
        return Reply::Local;
    };
    if !inside(&dir, &grant.files) {
        return refused("Run git clone from inside the quest folder.");
    }
    if let Some(error) = parsed.flag_error {
        return refused(error);
    }
    let Some(canonical_repo) = repo_name(repo) else {
        return refused("Invalid attached repository.");
    };
    if !clone_target_allowed(&dir, parsed.target.as_deref(), &canonical_repo, &grant.files) {
        return refused("git clone must stay inside the quest folder or your temp folder.");
    }
    if fence.stopped().await {
        return refused(STOPPED);
    }
    let mut cmd = crate::cli::workspace_command("git", &dir).await;
    strip_host_shims(&mut cmd);
    cmd.env_remove("GIT_WORK_TREE").env_remove("GIT_DIR");
    for arg in clone_command_args(&parsed.flags, &canonical_repo, parsed.target.as_deref()) {
        cmd.arg(arg);
    }
    run(cmd, None).await
}

fn canonical_clone_url(repo: &str) -> String {
    format!("https://github.com/{repo}.git")
}

fn clone_command_args(flags: &[String], canonical_repo: &str, target: Option<&str>) -> Vec<String> {
    let mut args = Vec::with_capacity(flags.len() + 4);
    args.push("clone".to_string());
    args.extend(flags.iter().cloned());
    args.push("--".to_string());
    args.push(canonical_clone_url(canonical_repo));
    if let Some(target) = target {
        args.push(target.to_string());
    }
    args
}

fn is_github_clone_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    [
        "https://github.com/",
        "http://github.com/",
        "ssh://git@github.com/",
        "git@github.com:",
        "git://github.com/",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
}

fn strict_github_clone_repo(url: &str) -> Option<String> {
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    let rest = [
        "https://github.com/",
        "http://github.com/",
        "ssh://git@github.com/",
        "git@github.com:",
        "git://github.com/",
    ]
    .iter()
    .find_map(|prefix| lower.starts_with(prefix).then(|| &url[prefix.len()..]))?;
    if rest.contains(['?', '#', '%', '\\']) {
        return None;
    }
    let trimmed = rest.strip_suffix('/').unwrap_or(rest);
    let mut parts = trimmed.split('/');
    let owner = parts.next()?;
    let name = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    repo_name(&format!("{owner}/{name}"))
}

fn is_attached_clone_url(url: &str, repo: &str) -> bool {
    strict_github_clone_repo(url).is_some_and(|found| found.eq_ignore_ascii_case(repo))
}
fn clone_target_allowed(dir: &Path, target: Option<&str>, repo: &str, roots: &[PathBuf]) -> bool {
    if !inside(dir, roots) {
        return false;
    }
    let candidate = match target {
        Some(target) => dir.join(target),
        None => {
            let name = repo.split_once('/').map(|(_, name)| name).unwrap_or(repo);
            dir.join(name)
        }
    };
    if let Ok(meta) = std::fs::symlink_metadata(&candidate) {
        if meta.file_type().is_symlink() {
            return false;
        }
        return candidate.canonicalize().is_ok_and(|real| inside(&real, roots));
    }
    let mut cursor = candidate.as_path();
    while let (Some(parent), Some(name)) = (cursor.parent(), cursor.file_name()) {
        if parent == cursor {
            return false;
        }
        if name == ".." {
            return false;
        }
        if parent.exists() {
            return parent.canonicalize().is_ok_and(|real| inside(&real, roots));
        }
        cursor = parent;
    }
    false
}
async fn git_line(dir: &Path, args: &[&str]) -> Option<String> {
    let output = crate::cli::workspace_command("git", dir).await.args(args).stdin(std::process::Stdio::null()).output().await.ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (output.status.success() && !text.is_empty()).then_some(text)
}

async fn default_remote(dir: &Path, sub: &str, current: Option<&str>) -> String {
    let mut keys = Vec::new();
    if let Some(branch) = current {
        if sub == "push" {
            keys.push(format!("branch.{branch}.pushRemote"));
            keys.push("remote.pushDefault".to_string());
        }
        keys.push(format!("branch.{branch}.remote"));
    } else if sub == "push" {
        keys.push("remote.pushDefault".to_string());
    }
    for key in keys {
        if let Some(remote) = git_line(dir, &["config", "--get", &key]).await {
            return remote;
        }
    }
    "origin".to_string()
}

async fn remote_urls(dir: &Path, remote: &str, push: bool) -> Vec<String> {
    let mut args = vec!["remote", "get-url", "--all"];
    if push {
        args.push("--push");
    }
    args.push(remote);
    let output = crate::cli::workspace_command("git", dir).await.args(&args).stdin(std::process::Stdio::null()).output().await.ok();
    match output.filter(|output| output.status.success()) {
        Some(output) => String::from_utf8_lossy(&output.stdout).lines().map(str::trim).filter(|line| !line.is_empty()).map(String::from).collect(),
        None => vec![remote.to_string()],
    }
}

fn token_values() -> Vec<String> {
    let mut values: Vec<String> = ["GH_TOKEN", "GITHUB_TOKEN"].iter().filter_map(|name| std::env::var(name).ok()).filter(|value| !value.is_empty()).collect();
    values.extend(crate::claude::sandbox::github_token(&BTreeMap::new()));
    values
}

async fn run(mut cmd: tokio::process::Command, stdin: Option<String>) -> Reply {
    use std::process::Stdio;
    cmd.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(error) => return refused(format!("could not start the command: {error}")),
    };
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        tokio::spawn(async move {
            let _ = pipe.write_all(text.as_bytes()).await;
        });
    }
    let output = match tokio::time::timeout(COMMAND_WAIT, child.wait_with_output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => return refused(format!("the command failed: {error}")),
        Err(_) => return refused("the command took longer than 30 minutes and was stopped"),
    };
    let secrets = crate::cli::Redactor::new(tokio::task::spawn_blocking(token_values).await.unwrap_or_default());
    Reply::Done {
        code: output.status.code().unwrap_or(1),
        stdout: secrets.redact(&String::from_utf8_lossy(&output.stdout)),
        stderr: secrets.redact(&String::from_utf8_lossy(&output.stderr)),
    }
}

pub fn repo_name(text: &str) -> Option<String> {
    let text = text.trim().trim_end_matches('/');
    let text = text.strip_suffix(".git").unwrap_or(text);
    let (owner, name) = text.split_once('/')?;
    let valid = |part: &str| !part.is_empty() && part != "." && part != ".." && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    (valid(owner) && valid(name)).then(|| format!("{owner}/{name}"))
}

pub fn repo_of_url(url: &str) -> Option<String> {
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    let rest = ["https://github.com/", "http://github.com/", "ssh://git@github.com/", "git@github.com:", "git://github.com/", "github.com/"]
        .iter()
        .find_map(|prefix| lower.starts_with(prefix).then(|| &url[prefix.len()..]))?;
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    if rest.contains(['%', '\\']) {
        return None;
    }
    let segments: Vec<&str> = rest.trim_end_matches('/').split('/').collect();
    if segments.len() < 2 || segments.iter().any(|s| s.is_empty() || *s == "." || *s == "..") {
        return None;
    }
    repo_name(&format!("{}/{}", segments[0], segments[1]))
}

fn same_repo(value: &str, repo: &str) -> bool {
    let value = value.trim();
    let named = repo_of_url(value).or_else(|| repo_name(value.strip_prefix("github.com/").unwrap_or(value)));
    named.is_some_and(|named| named.eq_ignore_ascii_case(repo))
}

fn flag_value<'a>(args: &'a [String], index: usize, names: &[&str]) -> Option<Option<&'a str>> {
    let arg = &args[index];
    for name in names {
        if arg == name {
            return Some(args.get(index + 1).map(String::as_str));
        }
        if name.starts_with("--") {
            if let Some(value) = arg.strip_prefix(name).and_then(|rest| rest.strip_prefix('=')) {
                return Some(Some(value));
            }
        } else if let Some(value) = arg.strip_prefix(name).filter(|value| !value.is_empty()) {
            return Some(Some(value));
        }
    }
    None
}

fn field_file(value: &str) -> Option<&str> {
    value.split_once('=').and_then(|(_, rest)| rest.strip_prefix('@'))
}

fn vet_gh(args: &[String], repo: &str, file_ok: &dyn Fn(&str, bool) -> bool) -> Result<Option<ApiCall>, String> {
    let Some(group) = args.first().map(String::as_str) else {
        return Err(ALLOWED.into());
    };
    if matches!(group, "--version" | "version" | "help" | "--help" | "-h") {
        return Ok(None);
    }
    let sub = args.get(1).map(String::as_str).unwrap_or_default();
    let fields = matches!(group, "api" | "workflow");
    for index in 0..args.len() {
        let arg = args[index].as_str();
        if arg == "--web" || (arg == "-w" && !(group == "run" && sub == "list")) {
            return Err(NO_BROWSER.into());
        }
        if let Some(value) = flag_value(args, index, &["--repo", "-R"]) {
            if !value.is_some_and(|value| same_repo(value, repo)) {
                return Err(format!("This run can only use {repo}."));
            }
        }
        if let Some(value) = flag_value(args, index, &["--hostname"]) {
            if value != Some("github.com") {
                return Err("Only github.com is available here.".into());
            }
        }
        let lower = arg.to_ascii_lowercase();
        if (lower.starts_with("https://github.com/") || lower.starts_with("http://github.com/") || lower.starts_with("github.com/")) && !same_repo(arg, repo) {
            return Err(format!("This run can only use {repo}."));
        }
        if fields {
            if let Some(Some(value)) = flag_value(args, index, &["--field", "-F"]) {
                if field_file(value).is_some_and(|path| !file_ok(path, false)) {
                    return Err(OUTSIDE_FILES.into());
                }
            }
        } else if let Some(Some(value)) = flag_value(args, index, &["--body-file", "-F", "--recover"]) {
            if !file_ok(value, false) {
                return Err(OUTSIDE_FILES.into());
            }
        }
        if let Some(Some(value)) = flag_value(args, index, &["--input"]) {
            if !file_ok(value, false) {
                return Err(OUTSIDE_FILES.into());
            }
        }
        if !fields {
            if let Some(Some(value)) = flag_value(args, index, &["--dir", "-D", "--output", "-O"]) {
                if !file_ok(value, true) {
                    return Err(OUTSIDE_FILES.into());
                }
            }
        }
    }
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        return Ok(None);
    }
    let allowed = match group {
        "pr" => !sub.is_empty() && sub != "checkout",
        "issue" => !sub.is_empty() && !matches!(sub, "delete" | "transfer" | "develop"),
        "run" => matches!(sub, "view" | "list" | "watch" | "rerun" | "download" | "cancel"),
        "workflow" => matches!(sub, "view" | "list" | "run"),
        "release" => matches!(sub, "view" | "list" | "download"),
        "label" => matches!(sub, "list" | "create" | "edit"),
        "repo" => {
            if sub != "view" {
                false
            } else if let Some(named) = args.get(2).filter(|arg| !arg.starts_with('-')) {
                same_repo(named, repo)
            } else {
                true
            }
        }
        "api" => return vet_api(args, repo),
        _ => false,
    };
    if allowed {
        Ok(None)
    } else {
        Err(ALLOWED.into())
    }
}

const API_VALUE_FLAGS: &[&str] = &["-X", "--method", "-f", "--raw-field", "-F", "--field", "--input", "-H", "--header", "-q", "--jq", "-t", "--template", "--cache", "-p", "--preview", "--hostname"];

fn api_flag(arg: &str) -> (&str, Option<&str>) {
    match arg.split_once('=') {
        Some((flag, value)) if flag.starts_with("--") => (flag, Some(value)),
        _ => (arg, None),
    }
}

struct ApiCall {
    fields: Vec<(bool, String)>,
    input: Option<String>,
    field_args: Vec<usize>,
    paginate: bool,
    method: String,
    graphql: bool,
}

fn vet_api(args: &[String], repo: &str) -> Result<Option<ApiCall>, String> {
    let mut method: Option<String> = None;
    let mut body = false;
    let mut call = ApiCall { fields: Vec::new(), input: None, field_args: Vec::new(), paginate: false, method: String::new(), graphql: false };
    let mut endpoint: Option<&str> = None;
    let mut index = 1;
    while index < args.len() {
        let start = index;
        let arg = args[index].as_str();
        let (flag, attached) = api_flag(arg);
        if API_VALUE_FLAGS.contains(&flag) {
            let value = match attached {
                Some(value) => value,
                None => {
                    index += 1;
                    args.get(index).map(String::as_str).ok_or_else(|| format!("{flag} needs a value"))?
                }
            };
            match flag {
                "-X" | "--method" => method = Some(value.to_ascii_uppercase()),
                "-f" | "--raw-field" | "-F" | "--field" => {
                    body = true;
                    call.fields.push((matches!(flag, "-F" | "--field"), value.to_string()));
                    call.field_args.extend(start..=index);
                }
                "--input" => {
                    body = true;
                    call.input = Some(value.to_string());
                }
                _ => {}
            }
        } else if let Some(value) = arg.strip_prefix("-X").filter(|value| !value.is_empty() && !arg.starts_with("--")) {
            method = Some(value.to_ascii_uppercase());
        } else if arg.starts_with('-') && !matches!(flag, "--paginate" | "--slurp" | "-i" | "--include" | "--silent" | "--verbose") {
            return Err(format!("gh api {arg} is not available here."));
        } else if arg.starts_with('-') {
            call.paginate |= flag == "--paginate";
        } else if endpoint.is_none() {
            endpoint = Some(arg);
        } else {
            return Err("gh api takes one endpoint.".into());
        }
        index += 1;
    }
    let endpoint = endpoint.ok_or_else(|| "gh api needs an endpoint under repos/{owner}/{repo}.".to_string())?;
    call.method = method.unwrap_or_else(|| if body { "POST".into() } else { "GET".into() });
    match api_rest(endpoint, repo)? {
        Some(rest) => api_allowed(&call.method, &rest)?,
        None => call.graphql = true,
    }
    Ok(Some(call))
}

const MAX_GRAPHQL_DEPTH: usize = 32;
const QUERY_ROOTS: &[&str] = &["repository", "node", "nodes", "rateLimit"];
const GRAPHQL_PATHS: &[&str] = &[
    "pullRequest",
    "pullRequests",
    "issue",
    "issues",
    "issueOrPullRequest",
    "reviewThreads",
    "thread",
    "reviews",
    "latestReviews",
    "pullRequestReview",
    "reviewRequests",
    "comments",
    "comment",
    "labels",
    "milestone",
    "files",
    "commits",
    "commit",
    "originalCommit",
    "parents",
    "history",
    "tree",
    "entries",
    "object",
    "ref",
    "refs",
    "target",
    "defaultBranchRef",
    "baseRef",
    "statusCheckRollup",
    "status",
    "contexts",
    "signature",
    "nodes",
    "edges",
    "node",
    "pageInfo",
];
const PEOPLE: &[&str] = &["author", "editor", "committer", "mergedBy", "resolvedBy", "requestedReviewer", "actor", "signer"];
const ACTORS: &[&str] = &["User", "Bot", "Team", "Mannequin"];
const NODE_REPOSITORIES: &str = "query($ids:[ID!]!){nodes(ids:$ids){__typename ... on Repository{nameWithOwner} ... on RepositoryNode{repository{nameWithOwner}} ... on PullRequestReviewThread{repository{nameWithOwner}} ... on Ref{repository{nameWithOwner}} ... on GitObject{repository{nameWithOwner}} ... on Label{repository{nameWithOwner}} ... on Milestone{repository{nameWithOwner}}}}";

type GhCall = (Vec<String>, Option<String>);
const MAX_ARGV_FIELDS: usize = 64 * 1024;

fn vetted_request(args: &[String], cwd: &Path, stdin: Option<String>, repo: &str, roots: &[PathBuf]) -> Result<(GhCall, Option<GraphqlScope>), String> {
    let (args, stdin) = resolved_args(args, cwd, stdin, repo, roots)?;
    let file_ok = |value: &str, write: bool| file_allowed(cwd, roots, value, write);
    let Some(call) = vet_gh(&args, repo, &file_ok)? else {
        return Ok(((args, stdin), None));
    };
    let scope = if call.graphql {
        let (query, variables) = graphql_body(&call, stdin.as_deref())?;
        Some(graphql_scope(&query, &variables, repo)?)
    } else {
        None
    };
    let field_bytes: usize = call.fields.iter().map(|(_, field)| field.len()).sum();
    if call.input.is_some() || call.paginate || call.method == "GET" || field_bytes <= MAX_ARGV_FIELDS {
        return Ok(((args, stdin), scope));
    }
    let body = field_payload(&call.fields, call.graphql, stdin.as_deref())?;
    let args = args.into_iter().enumerate().filter(|(index, _)| !call.field_args.contains(index)).map(|(_, arg)| arg).chain(["--input".to_string(), "-".to_string()]).collect();
    Ok(((args, Some(body.to_string())), scope))
}

fn resolved_args(args: &[String], cwd: &Path, stdin: Option<String>, repo: &str, roots: &[PathBuf]) -> Result<GhCall, String> {
    let group = args.first().map(String::as_str).unwrap_or_default();
    let fields = matches!(group, "api" | "workflow");
    let names: &[&str] = if fields { &["--field", "-F", "--input"] } else { &["--body-file", "-F"] };
    let read = |path: &str| confined_read(&cwd.join(path), roots).ok_or_else(|| format!("gh could not read {path} inside the quest folder."));
    let mut stdin = stdin;
    let mut resolved = Vec::with_capacity(args.len());
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        let Some(Some(value)) = flag_value(args, index, names) else {
            resolved.push(arg.clone());
            if group == "api" && API_VALUE_FLAGS.contains(&arg.as_str()) {
                index += 1;
                resolved.extend(args.get(index).cloned());
            }
            index += 1;
            continue;
        };
        let separate = names.contains(&arg.as_str());
        index += 1 + usize::from(separate);
        if value == "-" {
            resolved.push(arg.clone());
            resolved.extend(separate.then(|| value.to_string()));
        } else if !fields {
            resolved.push(format!("--body={}", read(value)?));
        } else if arg.starts_with("--input") {
            stdin = Some(read(value)?);
            resolved.extend(["--input".to_string(), "-".to_string()]);
        } else {
            resolved.push(match value.split_once('=') {
                Some((key, raw)) => match raw.strip_prefix('@') {
                    Some(path) if path != "-" => format!("--raw-field={key}={}", read(path)?),
                    None if group == "api" => format!("--field={key}={}", placeholders_filled(raw, repo)),
                    _ => format!("--field={value}"),
                },
                None => format!("--field={value}"),
            });
        }
    }
    Ok((resolved, stdin))
}

fn placeholders_filled(value: &str, repo: &str) -> String {
    let (owner, name) = repo.split_once('/').unwrap_or_default();
    let mut filled = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find(['{', ':']) {
        filled.push_str(&rest[..at]);
        rest = &rest[at..];
        let ends_word = |tail: &str| !tail.starts_with(|c: char| c == '_' || c.is_ascii_alphanumeric());
        let found = [("{owner}", owner, false), ("{repo}", name, false), (":owner", owner, true), (":repo", name, true)]
            .into_iter()
            .find(|(placeholder, _, word)| rest.strip_prefix(placeholder).is_some_and(|tail| !word || ends_word(tail)));
        match found {
            Some((placeholder, replacement, _)) => {
                filled.push_str(replacement);
                rest = &rest[placeholder.len()..];
            }
            None => {
                filled.push_str(&rest[..1]);
                rest = &rest[1..];
            }
        }
    }
    filled.push_str(rest);
    filled
}

#[cfg(not(unix))]
fn confined_read(_path: &Path, _roots: &[PathBuf]) -> Option<String> {
    None
}

#[cfg(unix)]
fn confined_read(path: &Path, roots: &[PathBuf]) -> Option<String> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let mut file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.nlink() != 1 || !inside(&opened_path(&file)?, roots) {
        return None;
    }
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    Some(text)
}

#[cfg(target_os = "macos")]
fn opened_path(file: &std::fs::File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    let mut buffer = vec![0u8; libc::PATH_MAX as usize];
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buffer.as_mut_ptr()) } == -1 {
        return None;
    }
    let length = buffer.iter().position(|byte| *byte == 0)?;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(&buffer[..length])))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn opened_path(file: &std::fs::File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()
}

async fn vet_graphql(cwd: &Path, repo: &str, scope: &GraphqlScope) -> Result<(), String> {
    let mut ids: Vec<String> = scope.reads.iter().chain(scope.writes.iter().flat_map(|write| &write.ids)).cloned().collect();
    ids.sort();
    ids.dedup();
    let owners = if ids.is_empty() { BTreeMap::new() } else { node_owners(cwd, repo, &ids).await? };
    scope.allowed(&owners, repo)
}

fn graphql_body(call: &ApiCall, stdin: Option<&str>) -> Result<(String, Value), String> {
    let unreadable = || "gh api graphql could not read its query.".to_string();
    let body: Value = match &call.input {
        Some(_) if !call.fields.is_empty() => return Err("gh api graphql here takes either --input or fields, not both.".into()),
        Some(path) if path == "-" => serde_json::from_str(stdin.ok_or_else(unreadable)?).map_err(|_| unreadable())?,
        Some(_) => return Err(unreadable()),
        None => field_payload(&call.fields, true, stdin)?,
    };
    let query = body["query"].as_str().ok_or("gh api graphql needs a query.")?.to_string();
    Ok((query, body["variables"].clone()))
}

fn field_payload(fields: &[(bool, String)], graphql: bool, stdin: Option<&str>) -> Result<Value, String> {
    let read = |path: &str| if path == "-" { stdin.map(str::to_string).ok_or_else(|| "gh api could not read stdin.".to_string()) } else { Err(format!("gh could not read {path} inside the quest folder.")) };
    let mut body = Value::Null;
    for (typed, field) in fields {
        let (key, raw) = field.split_once('=').ok_or_else(|| format!("{field} needs key=value"))?;
        let value = match (typed, raw.strip_prefix('@'), raw) {
            (true, Some(path), _) => Value::String(read(path)?),
            (true, None, "true" | "false" | "null") => serde_json::from_str(raw).unwrap_or_default(),
            (true, None, _) => raw.parse::<i64>().map_or_else(|_| Value::String(raw.into()), Value::from),
            (false, ..) => Value::String(raw.into()),
        };
        let parts: Vec<&str> = key.split('[').map(|part| part.trim_end_matches(']')).collect();
        if parts.len() > MAX_GRAPHQL_DEPTH {
            return Err(format!("gh api: {key} nests too deep."));
        }
        let target = if !graphql || matches!(key, "query" | "operationName") { &mut body } else { &mut body["variables"] };
        let mut slot = &mut target[parts[0]];
        for part in &parts[1..] {
            if part.is_empty() {
                if !slot.is_array() {
                    *slot = Value::Array(Vec::new());
                }
                let items = slot.as_array_mut().expect("just made an array");
                items.push(Value::Null);
                slot = items.last_mut().expect("just pushed");
            } else {
                if !slot.is_object() {
                    *slot = Value::Object(serde_json::Map::new());
                }
                slot = &mut slot[*part];
            }
        }
        *slot = value;
    }
    Ok(body)
}

#[derive(Debug, Default, PartialEq)]
struct GraphqlScope {
    reads: Vec<String>,
    writes: Vec<GraphqlWrite>,
}

#[derive(Debug, Default, PartialEq)]
struct GraphqlWrite {
    ids: Vec<String>,
    names_repo: bool,
}

#[derive(Debug, PartialEq)]
enum NodeOwner {
    Repository(String),
    Inside(String),
    Actor,
    Other,
}

impl GraphqlScope {
    fn allowed(&self, owners: &BTreeMap<String, NodeOwner>, repo: &str) -> Result<(), String> {
        let ours = |name: &str| name.eq_ignore_ascii_case(repo);
        let inside = |id: &String| matches!(owners.get(id), Some(NodeOwner::Inside(name)) if ours(name));
        let readable = |id: &String| inside(id) || matches!(owners.get(id), Some(NodeOwner::Repository(name)) if ours(name));
        if !self.reads.iter().all(readable) {
            return Err(format!("gh api graphql here only reaches {repo}."));
        }
        for write in &self.writes {
            let changeable = write.ids.iter().all(|id| inside(id) || owners.get(id) == Some(&NodeOwner::Actor));
            if !changeable || !(write.names_repo || write.ids.iter().any(inside)) {
                return Err(format!("gh api graphql here only changes commits, branches, issues, pull requests, reviews, review threads, comments and labels inside {repo}."));
            }
        }
        Ok(())
    }
}

async fn node_owners(cwd: &Path, repo: &str, ids: &[String]) -> Result<BTreeMap<String, NodeOwner>, String> {
    let failed = || "gh api graphql could not check which repository its ids belong to.".to_string();
    let mut cmd = gh_command(cwd, repo).await;
    cmd.args(["api", "graphql", "--input", "-"]);
    let body = serde_json::json!({ "query": NODE_REPOSITORIES, "variables": { "ids": ids } }).to_string();
    let Reply::Done { code: 0, stdout, .. } = run(cmd, Some(body)).await else {
        return Err(failed());
    };
    let answer: Value = serde_json::from_str(&stdout).map_err(|_| failed())?;
    let nodes = answer["data"]["nodes"].as_array().filter(|nodes| nodes.len() == ids.len()).ok_or_else(failed)?;
    Ok(ids.iter().cloned().zip(nodes.iter().map(node_owner)).collect())
}

fn node_owner(node: &Value) -> NodeOwner {
    let named = |value: &Value| value.as_str().map(str::to_string);
    match node["__typename"].as_str() {
        Some("Repository") => named(&node["nameWithOwner"]).map_or(NodeOwner::Other, NodeOwner::Repository),
        Some(kind) if ACTORS.contains(&kind) => NodeOwner::Actor,
        _ => named(&node["repository"]["nameWithOwner"]).map_or(NodeOwner::Other, NodeOwner::Inside),
    }
}

#[derive(Debug, PartialEq)]
enum Token {
    Punct(char),
    Spread,
    Name(String),
    Text(String),
}

fn graphql_tokens(source: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = source.chars().collect();
    let unclosed = || "gh api graphql: the query has an unclosed string.".to_string();
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        match c {
            _ if c.is_whitespace() || c == ',' || c == '\u{feff}' => at += 1,
            '#' => {
                while chars.get(at).is_some_and(|c| *c != '\n' && *c != '\r') {
                    at += 1;
                }
            }
            '.' if chars[at..].starts_with(&['.', '.', '.']) => {
                tokens.push(Token::Spread);
                at += 3;
            }
            '!' | '$' | '&' | '(' | ')' | ':' | '=' | '@' | '[' | ']' | '{' | '}' | '|' => {
                tokens.push(Token::Punct(c));
                at += 1;
            }
            '"' if chars[at..].starts_with(&['"', '"', '"']) => {
                let start = at + 3;
                let mut end = start;
                while !chars[end..].starts_with(&['"', '"', '"']) || chars[end - 1] == '\\' {
                    end += 1;
                    if end >= chars.len() {
                        return Err(unclosed());
                    }
                }
                tokens.push(Token::Text(chars[start..end].iter().collect()));
                at = end + 3;
            }
            '"' => {
                let mut text = String::new();
                at += 1;
                loop {
                    match chars.get(at) {
                        Some('"') => break,
                        Some('\\') => {
                            text.push('\\');
                            text.extend(chars.get(at + 1));
                            at += 2;
                        }
                        Some('\n') | Some('\r') | None => return Err(unclosed()),
                        Some(c) => {
                            text.push(*c);
                            at += 1;
                        }
                    }
                }
                tokens.push(Token::Text(text));
                at += 1;
            }
            _ if c == '_' || c.is_ascii_alphanumeric() || c == '-' => {
                let start = at;
                while chars.get(at).is_some_and(|c| *c == '_' || c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.') && !chars[at..].starts_with(&['.', '.', '.'])) {
                    at += 1;
                }
                tokens.push(Token::Name(chars[start..at].iter().collect()));
            }
            _ => return Err(format!("gh api graphql: unexpected {c:?} in the query.")),
        }
    }
    Ok(tokens)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Level {
    Query,
    Mutation,
    Inside,
    Plain,
}

struct GraphqlDoc<'a> {
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
    variables: serde_json::Map<String, Value>,
    fragments: HashMap<String, usize>,
    checked: HashSet<(String, Level)>,
    repo: &'a str,
    scope: GraphqlScope,
}

fn graphql_scope(query: &str, variables: &Value, repo: &str) -> Result<GraphqlScope, String> {
    let mut doc = GraphqlDoc {
        tokens: graphql_tokens(query)?,
        at: 0,
        depth: 0,
        variables: serde_json::Map::new(),
        fragments: HashMap::new(),
        checked: HashSet::new(),
        repo,
        scope: GraphqlScope::default(),
    };
    let mut operations = Vec::new();
    while let Some(token) = doc.peek() {
        match token {
            Token::Punct('{') => operations.push((doc.at, Level::Query)),
            Token::Name(word) if word == "query" => operations.push((doc.at, Level::Query)),
            Token::Name(word) if word == "mutation" => operations.push((doc.at, Level::Mutation)),
            Token::Name(word) if word == "fragment" => {
                doc.at += 1;
                let name = doc.name()?;
                doc.expect(Token::Name("on".into()))?;
                doc.name()?;
                doc.directives()?;
                if doc.fragments.insert(name, doc.at).is_some() {
                    return Err("gh api graphql: the query names one fragment twice.".into());
                }
            }
            _ => return Err("gh api graphql here takes queries, mutations and fragments.".into()),
        }
        doc.skip_definition()?;
    }
    for (start, level) in operations {
        doc.at = start;
        doc.variables = variables.as_object().cloned().unwrap_or_default();
        doc.checked.clear();
        if !doc.is(&Token::Punct('{')) {
            doc.at += 1;
            if matches!(doc.peek(), Some(Token::Name(_))) {
                doc.at += 1;
            }
            if doc.is(&Token::Punct('(')) {
                doc.variable_definitions()?;
            }
            doc.directives()?;
        }
        doc.selection_set(level)?;
    }
    Ok(doc.scope)
}

impl GraphqlDoc<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn is(&self, token: &Token) -> bool {
        self.peek() == Some(token)
    }

    fn next(&mut self) -> Result<&Token, String> {
        self.at += 1;
        self.tokens.get(self.at - 1).ok_or_else(|| "gh api graphql: the query ends too early.".to_string())
    }

    fn expect(&mut self, token: Token) -> Result<(), String> {
        let found = self.next()?;
        if *found == token {
            Ok(())
        } else {
            Err(format!("gh api graphql: expected {token:?}, found {found:?}."))
        }
    }

    fn name(&mut self) -> Result<String, String> {
        match self.next()? {
            Token::Name(name) => Ok(name.clone()),
            other => Err(format!("gh api graphql: expected a name, found {other:?}.")),
        }
    }

    fn deeper(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_GRAPHQL_DEPTH {
            return Err("gh api graphql: the query nests too deep.".into());
        }
        Ok(())
    }

    fn skip_definition(&mut self) -> Result<(), String> {
        let mut parens = 0usize;
        while parens > 0 || !self.is(&Token::Punct('{')) {
            match self.next()? {
                Token::Punct('(') => parens += 1,
                Token::Punct(')') => parens = parens.saturating_sub(1),
                _ => {}
            }
        }
        let mut braces = 0usize;
        loop {
            match self.next()? {
                Token::Punct('{') => braces += 1,
                Token::Punct('}') if braces == 1 => return Ok(()),
                Token::Punct('}') => braces -= 1,
                _ => {}
            }
        }
    }

    fn variable_definitions(&mut self) -> Result<(), String> {
        self.expect(Token::Punct('('))?;
        while !self.is(&Token::Punct(')')) {
            self.expect(Token::Punct('$'))?;
            let name = self.name()?;
            self.expect(Token::Punct(':'))?;
            while self.is(&Token::Punct('[')) {
                self.at += 1;
            }
            self.name()?;
            while matches!(self.peek(), Some(Token::Punct(']' | '!'))) {
                self.at += 1;
            }
            if self.is(&Token::Punct('=')) {
                self.at += 1;
                let default = self.value()?;
                self.variables.entry(name).or_insert(default);
            }
            self.directives()?;
        }
        self.at += 1;
        Ok(())
    }

    fn fragment(&mut self, name: String, level: Level) -> Result<(), String> {
        let start = *self.fragments.get(&name).ok_or_else(|| format!("gh api graphql: the query has no fragment {name}."))?;
        if !self.checked.insert((name, level)) {
            return Ok(());
        }
        let resume = self.at;
        self.at = start;
        self.selection_set(level)?;
        self.at = resume;
        Ok(())
    }

    fn directives(&mut self) -> Result<(), String> {
        while self.is(&Token::Punct('@')) {
            self.at += 1;
            self.name()?;
            if self.is(&Token::Punct('(')) {
                let arguments = self.arguments()?;
                self.read(&arguments)?;
            }
        }
        Ok(())
    }

    fn selection_set(&mut self, level: Level) -> Result<(), String> {
        self.deeper()?;
        self.expect(Token::Punct('{'))?;
        while !self.is(&Token::Punct('}')) {
            self.selection(level)?;
        }
        self.at += 1;
        self.depth -= 1;
        Ok(())
    }

    fn selection(&mut self, level: Level) -> Result<(), String> {
        if self.is(&Token::Spread) {
            self.at += 1;
            if self.is(&Token::Name("on".into())) {
                self.at += 1;
                self.name()?;
            } else if matches!(self.peek(), Some(Token::Name(_))) {
                let name = self.name()?;
                self.directives()?;
                return self.fragment(name, level);
            }
            self.directives()?;
            return self.selection_set(level);
        }
        let mut field = self.name()?;
        if self.is(&Token::Punct(':')) {
            self.at += 1;
            field = self.name()?;
        }
        if level == Level::Query && !QUERY_ROOTS.contains(&field.as_str()) {
            return Err(format!("gh api graphql here reads only repository, node, nodes and rateLimit at the top of a query, not {field}."));
        }
        let arguments = if self.is(&Token::Punct('(')) { self.arguments()? } else { Vec::new() };
        if field == "repository" {
            let (owner, name) = self.repo.split_once('/').unwrap_or_default();
            let named = |key: &str, want: &str| {
                let mut values = arguments.iter().filter(|(found, _)| found == key).map(|(_, value)| value).peekable();
                values.peek().is_some() && values.all(|value| value.as_str().is_some_and(|value| value.eq_ignore_ascii_case(want)))
            };
            if !named("owner", owner) || !named("name", name) {
                return Err(format!("gh api graphql here only reaches {}.", self.repo));
            }
        }
        if level == Level::Mutation {
            let mut write = GraphqlWrite::default();
            for (key, value) in &arguments {
                graphql_values(key, value, self.repo, &mut write)?;
            }
            self.scope.writes.push(write);
        } else {
            self.read(&arguments)?;
        }
        self.directives()?;
        if self.is(&Token::Punct('{')) {
            let inner = match level {
                Level::Query if field == "rateLimit" => Level::Plain,
                Level::Query | Level::Mutation => Level::Inside,
                Level::Inside if GRAPHQL_PATHS.contains(&field.as_str()) => Level::Inside,
                Level::Inside if PEOPLE.contains(&field.as_str()) => Level::Plain,
                _ => return Err(format!("gh api graphql here does not follow {field}: queries reach the issues, pull requests, reviews, comments, commits and branches of {}, and only the plain fields of people.", self.repo)),
            };
            self.selection_set(inner)?;
        }
        Ok(())
    }

    fn read(&mut self, arguments: &[(String, Value)]) -> Result<(), String> {
        let mut write = GraphqlWrite::default();
        for (key, value) in arguments {
            graphql_values(key, value, self.repo, &mut write)?;
        }
        self.scope.reads.extend(write.ids);
        Ok(())
    }

    fn arguments(&mut self) -> Result<Vec<(String, Value)>, String> {
        self.expect(Token::Punct('('))?;
        let mut arguments = Vec::new();
        while !self.is(&Token::Punct(')')) {
            let key = self.name()?;
            self.expect(Token::Punct(':'))?;
            arguments.push((key, self.value()?));
        }
        self.at += 1;
        Ok(arguments)
    }

    fn value(&mut self) -> Result<Value, String> {
        Ok(match self.next()? {
            Token::Punct('$') => {
                let name = self.name()?;
                self.variables.get(&name).cloned().unwrap_or_default()
            }
            Token::Text(text) => Value::String(text.clone()),
            Token::Name(word) if word.starts_with(|c: char| c == '-' || c.is_ascii_digit()) => Value::String(word.clone()),
            Token::Name(_) => Value::Null,
            Token::Punct('[') => {
                self.deeper()?;
                let mut items = Vec::new();
                while !self.is(&Token::Punct(']')) {
                    items.push(self.value()?);
                }
                self.at += 1;
                self.depth -= 1;
                Value::Array(items)
            }
            Token::Punct('{') => {
                self.deeper()?;
                let mut fields = serde_json::Map::new();
                while !self.is(&Token::Punct('}')) {
                    let key = self.name()?;
                    self.expect(Token::Punct(':'))?;
                    let value = self.value()?;
                    fields.insert(key, value);
                }
                self.at += 1;
                self.depth -= 1;
                Value::Object(fields)
            }
            other => return Err(format!("gh api graphql: unexpected {other:?} in the query.")),
        })
    }
}

fn graphql_values(key: &str, value: &Value, repo: &str, write: &mut GraphqlWrite) -> Result<(), String> {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                graphql_values(key, value, repo, write)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                graphql_values(key, item, repo, write)?;
            }
        }
        Value::Null | Value::Bool(_) => {}
        scalar => {
            let text = scalar.as_str().map_or_else(|| scalar.to_string(), str::to_string);
            if key == "repositoryNameWithOwner" {
                if !text.eq_ignore_ascii_case(repo) {
                    return Err(format!("gh api graphql here only reaches {repo}."));
                }
                write.names_repo = true;
            } else if key != "clientMutationId" && (matches!(key, "id" | "ids") || key.ends_with("Id") || key.ends_with("Ids")) {
                write.ids.push(text);
            }
        }
    }
    Ok(())
}

fn api_rest(endpoint: &str, repo: &str) -> Result<Option<Vec<String>>, String> {
    let outside = || format!("gh api here only reaches repos/{repo}/... (or repos/{{owner}}/{{repo}}/...).");
    let trimmed = endpoint.trim();
    let path = match trimmed.get(..23) {
        Some(prefix) if prefix.eq_ignore_ascii_case("https://api.github.com/") => &trimmed[23..],
        _ if trimmed.contains("://") => return Err(outside()),
        _ => trimmed,
    };
    let path = path.split(['?', '#']).next().unwrap_or_default().trim_start_matches('/');
    if path.eq_ignore_ascii_case("graphql") {
        return Ok(None);
    }
    let segments: Vec<String> = path.split('/').map(unescaped).collect::<Option<_>>().ok_or_else(outside)?;
    if segments.len() < 3 || segments.iter().any(|segment| segment.is_empty() || *segment == "." || *segment == "..") || !segments[0].eq_ignore_ascii_case("repos") {
        return Err(outside());
    }
    let (owner, name) = repo.split_once('/').ok_or_else(outside)?;
    let owner_ok = matches!(segments[1].as_str(), "{owner}" | ":owner") || segments[1].eq_ignore_ascii_case(owner);
    let name_ok = matches!(segments[2].as_str(), "{repo}" | ":repo") || segments[2].eq_ignore_ascii_case(name);
    if !owner_ok || !name_ok {
        return Err(outside());
    }
    Ok(Some(segments[3..].iter().map(|segment| segment.to_ascii_lowercase()).collect()))
}

fn unescaped(segment: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(segment.len());
    let mut rest = segment.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        rest = tail;
        if byte != b'%' {
            bytes.push(byte);
            continue;
        }
        let hex = rest.get(..2).filter(|hex| hex.iter().all(u8::is_ascii_hexdigit))?;
        bytes.push(u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?);
        rest = &rest[2..];
    }
    String::from_utf8(bytes).ok().filter(|text| !text.contains(['/', '\\', '%']))
}

const NEVER: &[&str] = &[
    "hooks",
    "keys",
    "collaborators",
    "invitations",
    "environments",
    "rulesets",
    "transfer",
    "dependabot",
    "codespaces",
    "interaction-limits",
    "autolinks",
    "properties",
    "teams",
    "vulnerability-alerts",
    "automated-security-fixes",
    "private-vulnerability-reporting",
];

const WRITES: &[(&[&str], &[&str])] = &[
    (&["POST"], &["issues"]),
    (&["PATCH"], &["issues", "*"]),
    (&["POST"], &["issues", "*", "comments"]),
    (&["PATCH"], &["issues", "comments", "*"]),
    (&["POST", "PUT", "DELETE"], &["issues", "*", "labels"]),
    (&["DELETE"], &["issues", "*", "labels", "*"]),
    (&["POST", "DELETE"], &["issues", "*", "assignees"]),
    (&["POST"], &["pulls"]),
    (&["PATCH"], &["pulls", "*"]),
    (&["POST"], &["pulls", "*", "reviews"]),
    (&["PUT"], &["pulls", "*", "reviews", "*"]),
    (&["POST"], &["pulls", "*", "reviews", "*", "events"]),
    (&["POST"], &["pulls", "*", "comments"]),
    (&["POST"], &["pulls", "*", "comments", "*", "replies"]),
    (&["PATCH"], &["pulls", "comments", "*"]),
    (&["POST", "DELETE"], &["pulls", "*", "requested_reviewers"]),
    (&["POST"], &["statuses", "*"]),
    (&["POST"], &["check-runs"]),
    (&["PATCH"], &["check-runs", "*"]),
    (&["POST"], &["actions", "runs", "*", "rerun"]),
    (&["POST"], &["actions", "runs", "*", "rerun-failed-jobs"]),
    (&["POST"], &["actions", "runs", "*", "cancel"]),
    (&["POST"], &["actions", "jobs", "*", "rerun"]),
    (&["POST"], &["actions", "workflows", "*", "dispatches"]),
    (&["POST"], &["labels"]),
    (&["PATCH"], &["labels", "*"]),
    (&["POST"], &["git", "blobs"]),
    (&["POST"], &["git", "trees"]),
    (&["POST"], &["git", "commits"]),
    (&["POST"], &["git", "refs"]),
    (&["PATCH", "DELETE"], &["git", "refs", "heads", "**"]),
    (&["PUT", "DELETE"], &["contents", "**"]),
];

fn api_allowed(method: &str, rest: &[String]) -> Result<(), String> {
    let first = rest.first().map(String::as_str).unwrap_or_default();
    let second = rest.get(1).map(String::as_str).unwrap_or_default();
    let sensitive = NEVER.contains(&first)
        || (first == "actions" && matches!(second, "secrets" | "variables" | "permissions" | "runners" | "oidc"))
        || (first == "branches" && rest.iter().any(|segment| segment == "protection"));
    if sensitive {
        return Err("That part of the repository settings is not available from a run.".into());
    }
    if method == "GET" {
        return Ok(());
    }
    if rest.is_empty() {
        return Err("Changing the repository itself is not available from a run.".into());
    }
    let matches = |shape: &[&str]| {
        let (fixed, open) = match shape.split_last() {
            Some((&"**", fixed)) => (fixed, true),
            _ => (shape, false),
        };
        (if open { rest.len() > fixed.len() } else { rest.len() == fixed.len() }) && fixed.iter().zip(rest).all(|(want, got)| *want == "*" || want == got)
    };
    if WRITES.iter().any(|(methods, shape)| methods.contains(&method) && matches(shape)) {
        Ok(())
    } else {
        Err(format!("gh api {method} on that path is not available from a run: only issues, pull requests, reviews, comments, labels, statuses, check runs, workflow reruns, dispatches, commits, branches and files can change."))
    }
}

fn git_globals(args: &[String]) -> Result<(Vec<String>, &[String]), String> {
    let mut dirs = Vec::new();
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        match arg.as_str() {
            "-C" => {
                dirs.push(args.get(index + 1).cloned().ok_or("-C needs a folder")?);
                index += 2;
            }
            other if other.starts_with("-C") && other.len() > 2 => {
                dirs.push(other[2..].to_string());
                index += 1;
            }
            "-P" | "--no-pager" | "--no-optional-locks" => index += 1,
            other if other.starts_with('-') => return Err(format!("git {other} before fetch or push is not available for GitHub here; use -C only.")),
            _ => break,
        }
    }
    Ok((dirs, &args[index..]))
}

#[derive(Debug, PartialEq, Eq)]
struct Network {
    flags: Vec<String>,
    remote: Option<String>,
    refspecs: Vec<String>,
}

fn parse_network(sub: &str, args: &[String]) -> Result<Network, String> {
    let refused: &[&str] = match sub {
        "push" => &["--all", "--branches", "--mirror", "--tags", "--follow-tags", "--delete", "-d", "--prune", "--receive-pack", "--exec", "--repo", "--recurse-submodules"],
        "fetch" | "pull" => &["--upload-pack", "--all", "--multiple", "--recurse-submodules", "--recurse-submodules-default"],
        "ls-remote" => &["--upload-pack", "--exec"],
        _ => return Err("only fetch, ls-remote and push reach GitHub here".into()),
    };
    let valued: &[&str] = &[
        "--depth",
        "--deepen",
        "--shallow-since",
        "--shallow-exclude",
        "--negotiation-tip",
        "--refmap",
        "-j",
        "--jobs",
        "--filter",
        "-o",
        "--push-option",
        "--server-option",
        "--sort",
    ];
    let mut network = Network { flags: Vec::new(), remote: None, refspecs: Vec::new() };
    let mut index = 0;
    let mut positional_only = false;
    while let Some(arg) = args.get(index) {
        index += 1;
        if !positional_only && arg == "--" {
            positional_only = true;
            continue;
        }
        if !positional_only && arg.starts_with('-') {
            let flag = arg.split_once('=').map_or(arg.as_str(), |(flag, _)| flag);
            if refused.contains(&flag) {
                return Err(format!("git {sub} {flag} is not available from a run"));
            }
            network.flags.push(arg.clone());
            if valued.contains(&arg.as_str()) {
                let value = args.get(index).ok_or_else(|| format!("{arg} needs a value"))?;
                network.flags.push(value.clone());
                index += 1;
            }
            continue;
        }
        if network.remote.is_none() {
            network.remote = Some(arg.clone());
        } else {
            network.refspecs.push(arg.clone());
        }
    }
    Ok(network)
}

#[derive(Debug, PartialEq, Eq)]
struct CloneRequest {
    flags: Vec<String>,
    source: String,
    target: Option<String>,
    flag_error: Option<String>,
}

fn parse_clone(args: &[String]) -> Result<CloneRequest, String> {
    const BOOLEAN_FLAGS: &[&str] = &[
        "-q",
        "--quiet",
        "-v",
        "--verbose",
        "--progress",
        "-n",
        "--no-checkout",
        "--bare",
        "--single-branch",
        "--no-single-branch",
        "--no-tags",
        "--sparse",
        "--reject-shallow",
        "--no-reject-shallow",
        "-4",
        "--ipv4",
        "-6",
        "--ipv6",
        "--no-hardlinks",
    ];
    const VALUED_FLAGS: &[&str] = &[
        "--depth",
        "--shallow-since",
        "--shallow-exclude",
        "--branch",
        "-b",
        "--origin",
        "-o",
        "--filter",
        "--jobs",
        "-j",
        "--revision",
    ];
    const SHORT_VALUED_PREFIXES: &[&str] = &["-b", "-o", "-j"];
    const REFUSED_VALUED_FLAGS: &[&str] = &[
        "--upload-pack",
        "-u",
        "--config",
        "-c",
        "--template",
        "--reference",
        "--reference-if-able",
        "--separate-git-dir",
        "--server-option",
        "--bundle-uri",
    ];
    let mut flags = Vec::new();
    let mut positionals = Vec::new();
    let mut flag_error = None;
    let mut index = 0;
    let mut positional_only = false;
    while let Some(arg) = args.get(index) {
        index += 1;
        if !positional_only && arg == "--" {
            positional_only = true;
            continue;
        }
        if !positional_only && arg.starts_with('-') {
            let (flag, attached) = match arg.split_once('=') {
                Some((flag, value)) if flag.starts_with("--") => (flag, Some(value)),
                _ => (arg.as_str(), None),
            };
            if BOOLEAN_FLAGS.contains(&arg.as_str()) {
                flags.push(arg.clone());
                continue;
            }
            if VALUED_FLAGS.contains(&flag) {
                flags.push(arg.clone());
                if attached.is_none() {
                    let value = args.get(index).ok_or_else(|| format!("{arg} needs a value"))?;
                    flags.push(value.clone());
                    index += 1;
                }
                continue;
            }
            if SHORT_VALUED_PREFIXES.iter().any(|prefix| arg.starts_with(prefix) && arg.len() > prefix.len()) {
                flags.push(arg.clone());
                continue;
            }
            if flag_error.is_none() {
                flag_error = Some(format!("git clone {flag} is not available from a run"));
            }
            if attached.is_none() && REFUSED_VALUED_FLAGS.contains(&flag) && index < args.len() {
                index += 1;
            }
            continue;
        }
        positionals.push(arg.clone());
    }
    let mut positionals = positionals.into_iter();
    let source = positionals.next().ok_or_else(|| "git clone needs a repository URL".to_string())?;
    let target = positionals.next();
    if positionals.next().is_some() {
        return Err("git clone takes a repository URL and optional folder".into());
    }
    Ok(CloneRequest { flags, source, target, flag_error })
}
fn explicit_refspecs(sub: &str, refspecs: &[String], current: Option<&str>) -> Vec<String> {
    match (sub, refspecs.is_empty(), current) {
        ("push", true, Some(branch)) => vec![format!("refs/heads/{branch}:refs/heads/{branch}")],
        _ => refspecs.to_vec(),
    }
}

fn push_targets(refspecs: &[String], current: Option<&str>) -> Result<Vec<String>, String> {
    let detached = || "this checkout has no branch to push".to_string();
    if refspecs.is_empty() {
        return current.map(|branch| vec![branch.to_string()]).ok_or_else(detached);
    }
    let mut targets = Vec::new();
    for spec in refspecs {
        let spec = spec.trim_start_matches('+');
        let (source, target) = spec.split_once(':').unwrap_or((spec, spec));
        if source.is_empty() {
            return Err("deleting branches is not allowed from a run".into());
        }
        if target.contains('*') || source.contains('*') {
            return Err("push one branch at a time, without patterns".into());
        }
        let target = if target == "HEAD" || target == "@" { current.ok_or_else(detached)? } else { target };
        let target = target.strip_prefix("refs/heads/").unwrap_or(target);
        if target.starts_with("refs/") || target.is_empty() {
            return Err("only branches can be pushed from a run".into());
        }
        targets.push(target.to_string());
    }
    Ok(targets)
}

pub fn invoked() -> Option<&'static str> {
    if cfg!(not(unix)) {
        return None;
    }
    let arg0 = std::env::args_os().next()?;
    let name = Path::new(&arg0).file_name()?.to_str()?.to_string();
    TOOLS.into_iter().find(|tool| *tool == name)
}

fn git_subcommand(args: &[String]) -> Option<(&str, &[String])> {
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        match arg.as_str() {
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--super-prefix" | "--config-env" => index += 2,
            other if other.starts_with('-') => index += 1,
            other => return Some((other, &args[index + 1..])),
        }
    }
    None
}

fn git_network(args: &[String]) -> bool {
    git_subcommand(args).is_some_and(|(sub, _)| NETWORK.contains(&sub))
}

fn wants_stdin(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "-" || arg.ends_with("=-") || arg.ends_with("@-"))
}

pub fn shim(tool: &str) -> i32 {
    let raw: Vec<OsString> = std::env::args_os().skip(1).collect();
    let socket = std::env::var_os(SOCKET_ENV).filter(|socket| !socket.is_empty());
    let text: Option<Vec<String>> = raw.iter().map(|arg| arg.to_str().map(String::from)).collect();
    let (Some(socket), Some(args)) = (socket, text) else {
        return exec_real(tool, &raw);
    };
    if tool == "git" && !git_network(&args) {
        return exec_real(tool, &raw);
    }
    let stdin = if tool == "gh" && wants_stdin(&args) && unsafe { libc::isatty(0) } == 0 {
        use std::io::Read;
        let mut buffer = Vec::new();
        let _ = std::io::stdin().take(STDIN_LIMIT as u64 + 1).read_to_end(&mut buffer);
        if buffer.len() > STDIN_LIMIT {
            eprintln!("{tool}: input over 1 MB is not passed on here");
            return 1;
        }
        Some(String::from_utf8_lossy(&buffer).into_owned())
    } else {
        None
    };
    let cwd = std::env::current_dir().unwrap_or_default();
    let request = Request { tool: tool.to_string(), args, cwd, stdin };
    match ask(Path::new(&socket), &request) {
        Some(Reply::Done { code, stdout, stderr }) => {
            use std::io::Write;
            let _ = std::io::stdout().write_all(stdout.as_bytes());
            let _ = std::io::stderr().write_all(stderr.as_bytes());
            code
        }
        Some(Reply::Refused { message }) => {
            eprintln!("{tool}: {message}");
            1
        }
        Some(Reply::Local) => exec_real(tool, &raw),
        None => {
            eprintln!("{tool}: {SILENT}");
            1
        }
    }
}

fn ask(socket: &Path, request: &Request) -> Option<Reply> {
    use std::io::{Read, Write};
    let mut stream = SyncIpcStream::connect(socket).ok()?;
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_read_timeout(Some(COMMAND_WAIT + Duration::from_secs(60)));
    stream.write_all(&serde_json::to_vec(request).ok()?).ok()?;
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut text = Vec::new();
    let _ = (&stream).take(REPLY_LIMIT).read_to_end(&mut text);
    serde_json::from_slice(&text).ok()
}

fn real_binary(tool: &str) -> Option<PathBuf> {
    let me = std::env::current_exe().ok().and_then(|exe| exe.canonicalize().ok());
    let shims = std::env::var_os(SHIMS_ENV).and_then(|dir| PathBuf::from(dir).canonicalize().ok());
    let path = std::env::var_os("PATH").unwrap_or_else(|| OsString::from("/usr/bin:/bin"));
    std::env::split_paths(&path).find_map(|dir| {
        if shims.is_some() && dir.canonicalize().ok() == shims {
            return None;
        }
        let candidate = dir.join(tool);
        let real = candidate.canonicalize().ok()?;
        (crate::shell::is_executable_file(&real) && Some(&real) != me.as_ref()).then_some(candidate)
    })
}

fn exec_real(tool: &str, args: &[OsString]) -> i32 {
    let Some(real) = real_binary(tool) else {
        eprintln!("{tool}: command not found");
        return 127;
    };
    let error = loka_shared::platform::exec(std::process::Command::new(real).args(args));
    eprintln!("{tool}: {error}");
    126
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPO: &str = "Acme/Widgets";

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(String::from).collect()
    }

    fn gh(text: &str) -> Result<(), String> {
        vet_gh(&words(text), REPO, &|value, _| value == "-" || value.starts_with("body") || value.starts_with("out")).map(|_| ())
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn the_github_gate_is_off_on_windows() {
        let root = std::env::temp_dir().join(format!("loka-gate-off-{}", uuid::Uuid::new_v4().simple()));
        assert!(start(&root).await.is_err() && !root.exists());
        assert_eq!(invoked(), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_brokered_run_finds_the_shims_first_and_never_sees_a_token() {
        assert!(!give_shims(&mut tokio::process::Command::new("omp"), &BTreeMap::new()));
        let environment: BTreeMap<String, String> = [(SHIMS_ENV.to_string(), "/runner/github/bin".to_string())].into();
        let mut cmd = tokio::process::Command::new("omp");
        cmd.env("PATH", "/usr/bin").env("GH_TOKEN", "x").env("GITHUB_TOKEN", "y");
        give_shims(&mut cmd, &environment);
        let envs: BTreeMap<_, _> = cmd.as_std().get_envs().map(|(name, value)| (name.to_owned(), value.map(|value| value.to_owned()))).collect();
        assert_eq!(envs[std::ffi::OsStr::new("PATH")].as_deref(), Some(std::ffi::OsStr::new("/runner/github/bin:/usr/bin")));
        assert_eq!(envs[std::ffi::OsStr::new("GH_TOKEN")], None);
        assert_eq!(envs[std::ffi::OsStr::new("GITHUB_TOKEN")], None);
    }

    #[test]
    fn every_place_gh_and_git_keep_a_login_is_hidden() {
        let paths = login_paths(Some(Path::new("/home/a")), Some("/data/gh".into()), Some("/xdg".into()));
        for hidden in ["/home/a/.config/gh", "/home/a/.git-credentials", "/home/a/.config/git/credentials", "/data/gh", "/xdg/gh", "/xdg/git/credentials"] {
            assert!(paths.contains(&PathBuf::from(hidden)), "{hidden}");
        }
        assert_eq!(login_paths(None, Some("".into()), None), Vec::<PathBuf>::new());
    }

    #[test]
    fn gh_reaches_only_this_quests_repository() {
        for allowed in [
            "pr list",
            "pr view 12 --json title,body",
            "pr create --title x --body-file body.md",
            "pr comment 3 --body-file -",
            "pr checks 3",
            "pr merge 3 --squash",
            "issue view 4",
            "issue comment 4 --body hi",
            "run view 99 --log-failed",
            "run list -w ci.yml",
            "run download 99 --dir out",
            "workflow run ci.yml -F ref=main",
            "release view v1",
            "repo view",
            "repo view acme/widgets",
            "label create bug",
            "pr list -R acme/widgets",
            "pr view https://github.com/Acme/Widgets/pull/3",
            "--version",
            "auth --help",
        ] {
            assert_eq!(gh(allowed), Ok(()), "{allowed}");
        }
        for refused in [
            "pr checkout 3",
            "issue delete 4",
            "issue transfer 4 other/repo",
            "issue develop 4 --checkout",
            "pr list -R other/repo",
            "pr list --repo=other/repo",
            "pr list -Rother/repo",
            "pr view https://github.com/other/repo/pull/3",
            "pr view 3 --web",
            "pr view 3 -w",
            "pr create --body-file /etc/passwd",
            "pr create -F ../secret",
            "run download 99 -D /tmp/x",
            "workflow run ci.yml -F key=@/etc/passwd",
            "repo view other/repo",
            "repo edit --visibility public",
            "repo delete",
            "auth token",
            "gist create body.md",
            "secret set X",
            "variable list",
            "ssh-key list",
            "codespace list",
            "org list",
            "extension install x",
            "alias set x y",
            "config set editor vim",
            "search repos x",
            "status",
            "browse",
            "project list",
            "label delete bug",
            "release create v2",
            "",
        ] {
            assert!(gh(refused).is_err(), "{refused}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn gh_api_stays_under_this_repository_and_changes_only_work_items_commits_branches_and_files() {
        for allowed in [
            "api repos/acme/widgets/pulls",
            "api /repos/Acme/Widgets/pulls/3/comments",
            "api repos/{owner}/{repo}/issues?state=open",
            "api repos/:owner/:repo/actions/runs --paginate",
            "api https://api.github.com/repos/acme/widgets/commits/abc/status",
            "api repos/acme/widgets/issues -f title=x",
            "api -X PATCH repos/acme/widgets/pulls/3 -f body=x",
            "api --method=post repos/acme/widgets/issues/3/comments -F body=@body.md",
            "api -XPOST repos/acme/widgets/actions/runs/9/rerun-failed-jobs",
            "api repos/acme/widgets/pulls/3/reviews --input body.json",
            "api -X DELETE repos/acme/widgets/issues/3/labels/bug",
            "api repos/acme/widgets/contents/README.md -H Accept:application/vnd.github.raw",
            "api graphql -f query=x",
            "api /graphql -F query=@body.graphql",
            "api https://api.github.com/graphql --input body.json",
            "api -X POST repos/acme/widgets/git/blobs -f content=x",
            "api -X POST repos/acme/widgets/git/trees --input body.json",
            "api -X POST repos/acme/widgets/git/commits --input body.json",
            "api -X POST repos/acme/widgets/git/refs -f ref=refs/heads/fix -f sha=x",
            "api -X PATCH repos/acme/widgets/git/refs/heads/plat-1/fix -F force=true -f sha=x",
            "api -X DELETE repos/acme/widgets/git/refs/heads/fix",
            "api -X PUT repos/acme/widgets/contents/src/x.rs -f content=y -f branch=fix",
            "api -X DELETE repos/acme/widgets/contents/x -f sha=y -f branch=fix",
            "api -X PUT repos/acme/widgets/contents/docs/release%20notes.md -f content=y",
        ] {
            assert_eq!(gh(allowed), Ok(()), "{allowed}");
        }
        for refused in [
            "api graphql -F query=@/etc/passwd",
            "api graphql --hostname evil.example",
            "api user",
            "api repos/other/widgets/pulls",
            "api repos/acme/other/pulls",
            "api repos/acme/widgets/../other/pulls",
            "api repos/acme/widgets/./hooks",
            "api repos/acme/widgets/%2e%2e/x",
            "api repos/acme/widgets/contents%2f..%2fhooks",
            "api repos/acme/widgets/%252e%252e/hooks",
            "api repos/acme/widgets/contents/a%zz",
            "api repos/acme/widgets/contents/a%5c..",
            "api repos/acme/widgets//pulls",
            "api https://evil.example/repos/acme/widgets/pulls",
            "api repos/acme/widgets/hooks",
            "api repos/acme/widgets/keys",
            "api repos/acme/widgets/collaborators/bob -X PUT",
            "api repos/acme/widgets/actions/secrets",
            "api repos/acme/widgets/actions/variables",
            "api repos/acme/widgets/environments",
            "api repos/acme/widgets/branches/main/protection",
            "api repos/acme/widgets/rulesets",
            "api -X DELETE repos/acme/widgets",
            "api -X PATCH repos/acme/widgets -f private=false",
            "api repos/acme/widgets/transfer -f new_owner=x",
            "api -X PATCH repos/acme/widgets/git/refs/heads -f sha=x",
            "api -X PATCH repos/acme/widgets/git/refs/tags/v1 -f sha=x",
            "api -X DELETE repos/acme/widgets/git/refs/tags/v1",
            "api -X PUT repos/acme/widgets/contents -f content=y",
            "api -X POST repos/acme/widgets/git/tags --input body.json",
            "api -X DELETE repos/acme/widgets/issues/3",
            "api repos/acme/widgets/forks -X POST",
            "api repos/acme/widgets/issues -F body=@/etc/passwd",
            "api repos/acme/widgets/issues --input /etc/passwd",
            "api repos/acme/widgets/issues --hostname evil.example",
            "api repos/acme/widgets/pulls repos/other/x/pulls",
            "api --unknown repos/acme/widgets/pulls",
            "api",
        ] {
            assert!(gh(refused).is_err(), "{refused}");
        }

        let scope = |query: &str, variables: Value| graphql_scope(query, &variables, REPO);
        let commit = "mutation($input: CreateCommitOnBranchInput!) { createCommitOnBranch(input: $input) { commit { oid url } } }";
        let branch = |repo: &str| serde_json::json!({ "input": { "branch": { "repositoryNameWithOwner": repo, "branchName": "fix" }, "expectedHeadOid": "abc", "message": { "headline": "fix: x" } } });
        let write = |ids: &[&str], names_repo| GraphqlScope { reads: Vec::new(), writes: vec![GraphqlWrite { ids: ids.iter().map(|id| id.to_string()).collect(), names_repo }] };
        let read = |ids: &[&str]| GraphqlScope { reads: ids.iter().map(|id| id.to_string()).collect(), writes: Vec::new() };
        assert_eq!(scope(commit, branch("acme/widgets")), Ok(write(&[], true)));
        assert_eq!(scope(r#"mutation { resolveReviewThread(input: {threadId: "PRRT_1", clientMutationId: "x"}) { thread { id isResolved } } }"#, Value::Null), Ok(write(&["PRRT_1"], false)));
        assert_eq!(
            scope(
                "query($o: String!, $n: String!, $pr: Int!) { repository(owner: $o, name: $n) { pullRequest(number: $pr) { reviewThreads(first: 100) { pageInfo { hasNextPage endCursor } nodes { id isResolved path comments(first: 10) { nodes { body author { login ... on User { name } } } } } } } } }",
                serde_json::json!({ "o": "Acme", "n": "Widgets", "pr": 3 })
            ),
            Ok(GraphqlScope::default())
        );
        assert_eq!(scope(r#"{ node(id: "PR_1") { ... on PullRequest { title headRefOid commits(last: 1) { nodes { commit { oid signature { isValid state wasSignedByGitHub signer { login } } status { state } } } } } } rateLimit { remaining } }"#, Value::Null), Ok(read(&["PR_1"])));
        assert_eq!(
            scope(
                r#"query($o: String = "acme", $n: String! = "widgets") { repository(owner: $o, name: $n) { ...Threads } } fragment Threads on Repository { pullRequest(number: 1) { reviewThreads(first: 10) { nodes { ...Thread } } } } fragment Thread on PullRequestReviewThread { id isResolved }"#,
                Value::Null
            ),
            Ok(GraphqlScope::default())
        );
        assert_eq!(scope(r#"mutation { ...Resolve } fragment Resolve on Mutation { resolveReviewThread(input: {threadId: "PRRT_1"}) { thread { id } } }"#, Value::Null), Ok(write(&["PRRT_1"], false)));
        let fragment_chain: String = (0..30).map(|level| format!(" fragment F{level} on Repository {{ ...F{next} ...F{next} }}", next = level + 1)).collect::<String>().replace("...F30 ...F30", "id");
        assert_eq!(scope(&format!(r#"{{ repository(owner: "acme", name: "widgets") {{ ...F0 }} }}{fragment_chain}"#), Value::Null), Ok(GraphqlScope::default()));
        let deep_selection = format!(r#"{{ repository(owner: "acme", name: "widgets") {{ {} }} }}"#, "pullRequest(number: 1) { ".repeat(20_000));
        let deep_value = format!(r#"{{ repository(owner: "acme", name: "widgets") {{ issues(labels: {}) {{ totalCount }} }} }}"#, "[".repeat(200_000));
        for (query, variables) in [
            (commit, branch("other/widgets")),
            ("mutation { createCommitOnBranch(input: {branch: {repositoryNameWithOwner: \"acme/widgets\"}}) { commit { repository { owner { login } } } } }", Value::Null),
            (r#"{ repository(owner: "other", name: "widgets") { id } }"#, Value::Null),
            (r#"{ repository(owner: "acme", name: "widgets", owner: "other") { id } }"#, Value::Null),
            (r#"{ repository(owner: "acme", name: "widgets") { owner { ... on User { repositories(first: 5) { nodes { name } } } } } }"#, Value::Null),
            (r#"{ repository(owner: "acme", name: "widgets") { forks(first: 5) { nodes { name } } } }"#, Value::Null),
            (r#"{ repository(owner: "acme", name: "widgets") { pullRequest(number: 1) { headRepository { name } } } }"#, Value::Null),
            (r#"{ repository(owner: "acme", name: "widgets") { pullRequest(number: 1) { author { ... on User { pullRequests(first: 1) { nodes { body } } } } } } }"#, Value::Null),
            (r#"{ node(id: "PR_1") { ... on PullRequest { author { ... on User { repositories(first: 1) { totalCount } } } } } }"#, Value::Null),
            (r#"{ node(id: "C_1") { ... on Commit { signature { signer { repositories(first: 1) { totalCount } } } } } }"#, Value::Null),
            ("{ viewer { login } }", Value::Null),
            (r#"{ search(query: "repo:other/x", type: REPOSITORY, first: 1) { repositoryCount } }"#, Value::Null),
            ("query { ...F } fragment F on Query { viewer { login } }", Value::Null),
            (r#"{ repository(owner: "acme", name: "widgets") { ...F } } fragment F on Repository { forks(first: 1) { totalCount } }"#, Value::Null),
            (r#"{ repository(owner: "acme", name: "widgets") { ...Missing } }"#, Value::Null),
            (r#"{ repository(owner: "acme", name: "widgets") { pullRequest(number: 1) { headRef { target { ... on Commit { history(first: 5) { nodes { oid } } } } } } } }"#, Value::Null),
            ("mutation { ...F } fragment F on Mutation { createCommitOnBranch(input: {branch: {repositoryNameWithOwner: \"other/widgets\"}}) { clientMutationId } }", Value::Null),
            (r#"query($o: String = "other") { repository(owner: $o, name: "widgets") { id } }"#, Value::Null),
            (r#"query($o: String = "acme") { repository(owner: $o, name: "widgets") { id } }"#, serde_json::json!({ "o": "other" })),
            ("subscription { x }", Value::Null),
            (r#"mutation { createCommitOnBranch(input: {branch: {repositoryNameWithOwner: "acme/widgets""#, Value::Null),
            (&deep_selection, Value::Null),
            (&deep_value, Value::Null),
        ] {
            assert!(scope(query, variables).is_err(), "{}", &query[..query.len().min(200)]);
        }

        let owners = BTreeMap::from([
            ("PRRT_1".to_string(), NodeOwner::Inside("Acme/Widgets".into())),
            ("R_1".to_string(), NodeOwner::Repository("acme/widgets".into())),
            ("U_1".to_string(), NodeOwner::Actor),
            ("PRRT_2".to_string(), NodeOwner::Inside("other/widgets".into())),
            ("R_2".to_string(), NodeOwner::Repository("other/widgets".into())),
            ("BPR_1".to_string(), NodeOwner::Other),
        ]);
        for allowed in [write(&["PRRT_1"], false), write(&["PRRT_1", "U_1"], false), write(&[], true), read(&["R_1", "PRRT_1"])] {
            assert_eq!(allowed.allowed(&owners, REPO), Ok(()), "{allowed:?}");
        }
        for refused in [write(&["PRRT_2"], false), write(&["U_1"], false), write(&["R_1"], false), write(&["BPR_1"], true), write(&["unknown"], true), write(&[], false), read(&["R_2"]), read(&["U_1"])] {
            assert!(refused.allowed(&owners, REPO).is_err(), "{refused:?}");
        }

        let call = |fields: &[(bool, &str)], input: Option<&str>| ApiCall {
            fields: fields.iter().map(|(typed, field)| (*typed, field.to_string())).collect(),
            input: input.map(str::to_string),
            field_args: Vec::new(),
            paginate: false,
            method: "POST".into(),
            graphql: true,
        };
        assert_eq!(
            graphql_body(&call(&[(false, "query=q"), (true, "input[threadId]=PRRT_1"), (true, "pr=3"), (false, "ids[]=a")], None), None),
            Ok(("q".to_string(), serde_json::json!({ "input": { "threadId": "PRRT_1" }, "pr": 3, "ids": ["a"] })))
        );
        assert_eq!(graphql_body(&call(&[], Some("-")), Some(r#"{"query":"q","variables":{"a":1}}"#)), Ok(("q".to_string(), serde_json::json!({ "a": 1 }))));
        assert!(graphql_body(&call(&[(false, "query=q")], Some("-")), Some(r#"{"query":"r"}"#)).is_err());
        assert!(graphql_body(&call(&[], Some("query.graphql")), None).is_err());
        assert!(graphql_body(&call(&[(false, "query=q"), (false, &format!("a{}=1", "[b]".repeat(10_000)))], None), None).is_err());

        let dir = std::env::temp_dir().join(format!("loka-gate-graphql-{}", Uuid::new_v4()));
        let outside = std::env::temp_dir().join(format!("loka-gate-outside-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let roots = [dir.canonicalize().unwrap()];
        let resolve = r#"mutation { resolveReviewThread(input: {threadId: "PRRT_1"}) { thread { isResolved } } }"#;
        let threads = "query($owner: String!, $name: String!, $pr: Int!) { repository(owner: $owner, name: $name) { pullRequest(number: $pr) { reviewThreads(first: 100) { nodes { id isResolved } } } } }";
        std::fs::write(dir.join("resolve.graphql"), resolve).unwrap();
        std::fs::write(dir.join("threads.graphql"), threads).unwrap();
        std::fs::write(dir.join("body.json"), serde_json::json!({ "query": commit, "variables": branch("acme/widgets") }).to_string()).unwrap();
        std::fs::write(dir.join("note.md"), "https://github.com/other/repo/pull/1 looks related").unwrap();
        std::fs::write(outside.join("secret.txt"), "secret").unwrap();
        std::fs::write(outside.join("linked.txt"), "secret").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), dir.join("link.graphql")).unwrap();
        std::fs::hard_link(outside.join("linked.txt"), dir.join("hard.md")).unwrap();
        assert!(std::process::Command::new("mkfifo").arg(dir.join("pipe.graphql")).status().unwrap().success());
        let content = "QUFB".repeat(MAX_ARGV_FIELDS);
        std::fs::write(dir.join("big.b64"), &content).unwrap();
        let request = |line: &str, stdin: Option<&str>| vetted_request(&words(line), &dir, stdin.map(str::to_string), REPO, &roots);

        let ((args, stdin), scope) = request("api graphql -F query=@resolve.graphql --jq .data", None).unwrap();
        std::fs::write(dir.join("resolve.graphql"), r#"mutation { resolveReviewThread(input: {threadId: "PRRT_other"}) { clientMutationId } }"#).unwrap();
        assert_eq!(args, ["api", "graphql", &format!("--raw-field=query={resolve}"), "--jq", ".data"]);
        let scope = scope.unwrap();
        assert_eq!((stdin, &scope), (None, &write(&["PRRT_1"], false)));
        assert_eq!(scope.allowed(&owners, REPO), Ok(()));

        let ((args, stdin), scope) = request("api graphql --input=body.json", Some("ignored")).unwrap();
        std::fs::write(dir.join("body.json"), "{}").unwrap();
        assert_eq!(args, ["api", "graphql", "--input", "-"]);
        assert_eq!(serde_json::from_str::<Value>(&stdin.unwrap()).unwrap()["query"], commit);
        let scope = scope.unwrap();
        assert_eq!(scope, write(&[], true));
        assert_eq!(scope.allowed(&owners, REPO), Ok(()));

        let ((args, _), scope) = request("api graphql -F query=@threads.graphql -F owner={owner} --field name=:repo -F pr=3", None).unwrap();
        assert_eq!(args, ["api", "graphql", &format!("--raw-field=query={threads}"), "--field=owner=Acme", "--field=name=Widgets", "--field=pr=3"]);
        assert_eq!(scope, Some(GraphqlScope::default()));
        assert_eq!(placeholders_filled("{owner}/{repo} :repo, :repository {branch}", REPO), "Acme/Widgets Widgets, :repository {branch}");

        let ((args, stdin), scope) = request("pr comment 3 --body-file note.md", None).unwrap();
        assert_eq!((args, stdin, scope), (words("pr comment 3").into_iter().chain(["--body=https://github.com/other/repo/pull/1 looks related".to_string()]).collect(), None, None));
        let ((args, stdin), _) = request("api -X PUT repos/acme/widgets/contents/x --input body.json", None).unwrap();
        assert_eq!((args, stdin.as_deref()), (words("api -X PUT repos/acme/widgets/contents/x --input -"), Some("{}")));
        let ((args, stdin), _) = request("api -X PUT repos/acme/widgets/contents/big.bin -F content=@big.b64 -f message=add --field=sha=:repo -F size=3 --jq .commit.sha", None).unwrap();
        assert_eq!(args, words("api -X PUT repos/acme/widgets/contents/big.bin --jq .commit.sha --input -"));
        assert_eq!(serde_json::from_str::<Value>(&stdin.unwrap()).unwrap(), serde_json::json!({ "content": content, "message": "add", "sha": "Widgets", "size": 3 }));
        let ((args, stdin), _) = request("api -X GET repos/acme/widgets/contents/big.bin -F ref=@big.b64", None).unwrap();
        assert_eq!((args.len(), stdin), (5, None));

        for refused in [
            "api graphql -F query=@link.graphql",
            "api repos/acme/widgets/issues/3/comments -F body=@link.graphql",
            "api repos/acme/widgets/issues --input hard.md",
            "pr comment 3 --body-file link.graphql",
            "issue comment 3 -F hard.md",
            "workflow run ci.yml -F notes=@link.graphql",
            "api graphql -F query=@missing.graphql",
            "api graphql -F query=@pipe.graphql",
            "pr comment 3 --body-file pipe.graphql",
        ] {
            assert!(request(refused, None).is_err(), "{refused}");
        }
        std::fs::remove_dir_all(&outside).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn repository_names_come_from_every_github_url_shape() {
        for url in [
            "https://github.com/Acme/Widgets.git",
            "https://github.com/Acme/Widgets",
            "git@github.com:Acme/Widgets.git",
            "ssh://git@github.com/Acme/Widgets",
            "github.com/Acme/Widgets/pull/3",
        ] {
            assert_eq!(repo_of_url(url).as_deref(), Some("Acme/Widgets"), "{url}");
        }
        for url in ["https://gitlab.com/Acme/Widgets", "https://github.com.evil/Acme/Widgets", "https://github.com/Acme", "/tmp/repo", "https://github.com/../x"] {
            assert_eq!(repo_of_url(url), None, "{url}");
        }
        assert!(same_repo("acme/widgets", REPO) && !same_repo("acme/widgets2", REPO));
    }

    #[test]
    fn git_network_commands_are_parsed_and_unsafe_ones_refused() {
        assert!(git_network(&words("fetch origin")));
        assert!(git_network(&words("-C sub -c x=y push")));
        assert!(git_network(&words("--no-pager ls-remote")));
        assert!(!git_network(&words("status")));
        assert!(!git_network(&words("-c remote.origin.url=x log")));
        assert!(git_network(&words("clone https://github.com/a/b")));
        assert_eq!(git_globals(&words("-C sub push origin x")).map(|(dirs, rest)| (dirs, rest.to_vec())), Ok((words("sub"), words("push origin x"))));
        assert!(git_globals(&words("-c credential.helper=x push")).is_err());
        assert!(git_globals(&words("--git-dir=/x fetch")).is_err());
        assert_eq!(
            parse_network("push", &words("-u --force-with-lease origin feature:feature")),
            Ok(Network { flags: words("-u --force-with-lease"), remote: Some("origin".into()), refspecs: words("feature:feature") })
        );
        assert_eq!(parse_network("fetch", &words("--depth 1 origin main")).map(|n| n.flags), Ok(words("--depth 1")));
        for refused in ["--mirror", "--all", "--tags", "--delete", "-d", "--receive-pack=x", "--exec=x", "--repo=x", "--prune", "--follow-tags"] {
            assert!(parse_network("push", &words(&format!("{refused} origin"))).is_err(), "{refused}");
        }
        assert!(parse_network("fetch", &words("--upload-pack=evil origin")).is_err());
        assert!(parse_network("fetch", &words("--all")).is_err());
        assert!(parse_network("ls-remote", &words("--exec=evil origin")).is_err());
        assert!(parse_network("clone", &words("x")).is_err());
    }

    #[test]
    fn a_bare_push_sends_only_the_current_branch_whatever_push_default_says() {
        assert_eq!(explicit_refspecs("push", &[], Some("quest/a")), vec!["refs/heads/quest/a:refs/heads/quest/a".to_string()]);
        assert_eq!(explicit_refspecs("push", &["x".to_string()], Some("quest/a")), vec!["x".to_string()]);
        assert!(explicit_refspecs("fetch", &[], Some("quest/a")).is_empty());
    }

    #[test]
    fn pushes_name_their_target_branches_and_never_delete_or_push_refs() {
        assert_eq!(push_targets(&[], Some("feature")), Ok(words("feature")));
        assert!(push_targets(&[], None).is_err());
        assert_eq!(push_targets(&words("HEAD"), Some("feature")), Ok(words("feature")));
        assert_eq!(push_targets(&words("+HEAD:refs/heads/other"), Some("feature")), Ok(words("other")));
        assert_eq!(push_targets(&words("a b:c"), Some("x")), Ok(words("a c")));
        assert!(push_targets(&words(":feature"), Some("x")).is_err());
        assert!(push_targets(&words("HEAD:refs/tags/v1"), Some("x")).is_err());
        assert!(push_targets(&words("HEAD:refs/notes/x"), Some("x")).is_err());
        assert!(push_targets(&words("refs/heads/*:refs/heads/*"), Some("x")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_shim_puts_its_folder_first_on_the_path_once() {
        let path = path_with_shims("/shims", Some(std::ffi::OsStr::new("/usr/bin:/shims:/bin")));
        assert_eq!(path, OsString::from("/shims:/usr/bin:/bin"));
        assert_eq!(path_with_shims("/shims", None), OsString::from("/shims"));
        let rotated = path_with_shims(
            "/T/loka-github-200/bin",
            Some(std::ffi::OsStr::new("/T/loka-github-100/bin:/usr/bin:/T/loka-github-200/bin:/T/loka-github-150/bin:/opt/bin")),
        );
        assert_eq!(rotated, OsString::from("/T/loka-github-200/bin:/usr/bin:/opt/bin"));
        assert_eq!(path_with_shims("/T/loka-github-200/bin", Some(std::ffi::OsStr::new("/repo/loka-github-tools:/bin"))), OsString::from("/T/loka-github-200/bin:/repo/loka-github-tools:/bin"));
        assert!(wants_stdin(&words("pr comment 3 --body-file -")) && wants_stdin(&words("api x -F body=@-")) && !wants_stdin(&words("pr list")));
    }

    #[cfg(unix)]
    #[test]
    fn files_given_to_gh_must_stay_inside_the_quest_and_its_temp_folder() {
        let base = std::env::temp_dir().join(format!("github-gate-{}", Uuid::new_v4().simple()));
        let quest = base.join("quest");
        let temp = base.join("temp");
        std::fs::create_dir_all(quest.join("docs")).unwrap();
        std::fs::create_dir_all(&temp).unwrap();
        std::fs::write(quest.join("docs").join("body.md"), "x").unwrap();
        std::fs::write(temp.join("body.md"), "x").unwrap();
        std::fs::write(base.join("secret"), "x").unwrap();
        std::os::unix::fs::symlink(base.join("secret"), quest.join("link")).unwrap();
        let roots = vec![quest.canonicalize().unwrap(), temp.canonicalize().unwrap()];
        let cwd = roots[0].clone();
        assert!(file_allowed(&cwd, &roots, "docs/body.md", false));
        assert!(file_allowed(&cwd, &roots, &temp.join("body.md").display().to_string(), false));
        assert!(file_allowed(&cwd, &roots, "-", false));
        assert!(file_allowed(&cwd, &roots, "new-dir", true));
        assert!(!file_allowed(&cwd, &roots, "../secret", false));
        assert!(!file_allowed(&cwd, &roots, "link", false), "a symlink out of the quest is refused");
        assert!(!file_allowed(&cwd, &roots, "/etc/hosts", false));
        assert!(!file_allowed(&cwd, &roots, "../outside/new", true));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn only_processes_a_run_started_get_its_grant() {
        let me = std::process::id();
        let grant = Grant { repo: Some(REPO.into()), workdir: PathBuf::from("/q"), files: vec![PathBuf::from("/q")], protected: words("main") };
        let lease = Uuid::new_v4();
        assert_eq!(grant_for_process(me), None);
        {
            let _run = OpenRun::new(lease, grant.clone(), Arc::new(Mutex::new(vec![crate::cli::ProcessId { pid: me, started_at: crate::cli::process_start(me) }.into()])), None);
            assert_eq!(grant_for_process(me), Some(grant.clone()));
            let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
            assert_eq!(grant_for_process(child.id()), Some(grant.clone()), "a child of the run gets its grant");
            let _ = child.kill();
            let _ = child.wait();
        }
        assert_eq!(grant_for_process(me), None, "the grant ends with the run");
    }

    fn grant_for_process(pid: u32) -> Option<Grant> {
        run_for_process(pid).map(|(grant, _)| grant)
    }

    fn fence(verdict: Option<bool>) -> Fence {
        Fence { lease: Uuid::new_v4(), check: Some(Arc::new(move |_| Box::pin(async move { verdict }))), repo_check: None }
    }

    #[tokio::test]
    async fn only_a_lease_the_server_ended_stops_the_run() {
        assert!(fence(Some(false)).stopped().await);
        assert!(!fence(Some(true)).stopped().await);
        assert!(!fence(None).stopped().await, "an unreachable server does not stop a run, the outage grace does");
        assert!(!Fence { lease: Uuid::new_v4(), check: None, repo_check: None }.stopped().await);
    }

    #[tokio::test]
    async fn a_stopped_run_can_not_push_or_use_gh() {
        let base = std::env::temp_dir().join(format!("github-gate-fence-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&base).unwrap();
        let dir = base.canonicalize().unwrap();
        let git = |args: &[&str]| assert!(std::process::Command::new("git").current_dir(&dir).args(args).status().unwrap().success());
        git(&["init", "-q", "-b", "quest-fence"]);
        git(&["remote", "add", "origin", &format!("https://github.com/{REPO}.git")]);
        let grant = Grant { repo: Some(REPO.into()), workdir: dir.clone(), files: vec![dir.clone()], protected: words("main") };
        let stopped = Reply::Refused { message: STOPPED.into() };
        assert_eq!(serve_git(&grant, &fence(Some(false)), &dir, &words("push -u origin quest-fence")).await, stopped);
        assert_eq!(serve_gh(&grant, &fence(Some(false)), &dir, &words("pr view 12"), None).await, stopped);
        assert_eq!(serve_git(&grant, &fence(Some(false)), &dir, &words("push origin main")).await, Reply::Refused {
            message: "pushing main, the default branch, is not allowed from a run: push your own branch and let Loka open the pull request".into()
        });
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn set_repo_fills_missing_repo_once_and_repo_check_refreshes_on_demand() {
        let lease = Uuid::new_v4();
        let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        let pid = child.id();
        let base = std::env::temp_dir().join(format!("github-gate-attach-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&base).unwrap();
        let dir = base.canonicalize().unwrap();
        let grant = Grant { repo: None, workdir: dir.clone(), files: vec![dir.clone()], protected: words("main") };
        let pids = Arc::new(Mutex::new(vec![crate::cli::ProcessId { pid, started_at: crate::cli::process_start(pid) }.into()]));
        let _run = OpenRun::new(lease, grant.clone(), pids, Some(Arc::new(|_| Box::pin(async { Some(false) }))))
            .with_repo_check(Arc::new(|_| Box::pin(async { Some((REPO.to_string(), Some("develop".to_string()))) })));
        let (initial, fence) = run_for_process(pid).unwrap();
        assert_eq!(initial.repo, None);
        assert_eq!(serve_gh(&initial, &fence, &dir, &words("pr view 12"), None).await, Reply::Refused { message: STOPPED.into() });
        let updated = grant_for_process(pid).unwrap();
        assert_eq!(updated.repo, Some(REPO.to_string()));
        assert!(updated.protected.contains(&"develop".to_string()), "attached repo default branch is protected");
        assert_eq!(set_repo(lease, "other/repo", None), None, "an already attached repo cannot be switched");
        assert_eq!(set_repo(lease, REPO, Some("release")).map(|(r, p)| (r, p.contains(&"release".to_string()))), Some((REPO.to_string(), true)));
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn git_clone_works_for_attached_repo_and_refuses_unattached_or_unsafe_clones() {
        let parsed = parse_clone(&words("--depth 1 -b main https://github.com/acme/widgets checkout")).unwrap();
        assert_eq!(
            parsed,
            CloneRequest {
                flags: words("--depth 1 -b main"),
                source: "https://github.com/acme/widgets".into(),
                target: Some("checkout".into()),
                flag_error: None,
            }
        );
        let attached_short = parse_clone(&words("-bmain --filter=blob:none https://github.com/Acme/Widgets.git")).unwrap();
        assert_eq!(attached_short.flags, words("-bmain --filter=blob:none"));
        assert_eq!(attached_short.target, None);
        assert_eq!(attached_short.flag_error, None);
        for unsafe_args in [
            "--upload-pack=evil https://github.com/Acme/Widgets",
            "-u evil https://github.com/Acme/Widgets",
            "-c core.sshCommand=evil https://github.com/Acme/Widgets",
            "--config core.hooksPath=/tmp https://github.com/Acme/Widgets",
            "--template=/tmp/hooks https://github.com/Acme/Widgets",
            "--recurse-submodules https://github.com/Acme/Widgets",
            "--recursive https://github.com/Acme/Widgets",
            "--reference /other https://github.com/Acme/Widgets",
            "--separate-git-dir /tmp/git https://github.com/Acme/Widgets",
            "--bundle-uri https://evil.example/b https://github.com/Acme/Widgets",
        ] {
            let parsed = parse_clone(&words(unsafe_args)).unwrap();
            assert!(parsed.flag_error.is_some(), "expected unsafe flag refusal for: {unsafe_args}");
        }

        let base = std::env::temp_dir().join(format!("github-gate-clone-{}", Uuid::new_v4().simple()));
        let work = base.join("quest");
        let outside = base.join("outside");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let work_real = work.canonicalize().unwrap();
        std::os::unix::fs::symlink(&outside, work_real.join("escape-link")).unwrap();

        let lease = Uuid::new_v4();
        let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        let pid = child.id();
        let grant = Grant { repo: None, workdir: work_real.clone(), files: vec![work_real.clone()], protected: words("main") };
        let pids = Arc::new(Mutex::new(vec![crate::cli::ProcessId { pid, started_at: crate::cli::process_start(pid) }.into()]));
        let _run = OpenRun::new(lease, grant, pids, Some(Arc::new(|_| Box::pin(async { Some(false) }))))
            .with_repo_check(Arc::new(|_| Box::pin(async { Some((REPO.to_string(), Some("main".to_string()))) })));
        let (initial, fence) = run_for_process(pid).unwrap();
        assert_eq!(initial.repo, None);

        let stopped = Reply::Refused { message: STOPPED.into() };
        let sub = work_real.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        for allowed in [
            "clone https://github.com/acme/widgets",
            "clone https://github.com/Acme/Widgets.git",
            "clone --depth 1 -b main https://github.com/acme/widgets.git checkout",
            "clone --filter=blob:none https://github.com/Acme/Widgets.git",
            "clone git@github.com:Acme/Widgets.git .",
            "clone ssh://git@github.com/acme/widgets sub/dir",
            "-C sub clone https://github.com/Acme/Widgets",
        ] {
            assert_eq!(serve_git(&initial, &fence, &work_real, &words(allowed)).await, stopped, "expected attached clone to pass vetting: {allowed}");
        }

        let refreshed = grant_for_process(pid).unwrap();
        assert_eq!(refreshed.repo, Some(REPO.to_string()));

        for local_cmd in [
            "clone ./local-repo copy",
            "clone https://example.com/someone/repo.git",
            "clone https://github.com/other/repo",
            "clone https://github.com/other/widgets.git",
            "clone git@github.com:other/repo.git",
            "clone --mirror https://github.com/other/repo",
            "clone --filter=blob:none https://github.com/other/repo",
            "clone -c advice.detachedHead=false https://github.com/other/repo",
            "-c advice.detachedHead=false clone https://example.com/repo.git",
            "-c advice.detachedHead=false clone https://github.com/other/repo",
            "-c advice.detachedHead=false clone https://github.com/Acme/Widgets",
            "--git-dir=/tmp/custom.git clone https://example.com/repo.git",
            "--git-dir /tmp/custom.git clone https://github.com/other/repo",
            "--git-dir=/tmp/custom.git clone https://github.com/Acme/Widgets",
        ] {
            assert_eq!(
                serve_git(&refreshed, &fence, &work_real, &words(local_cmd)).await,
                Reply::Local,
                "expected local fallback for {local_cmd}"
            );
        }

        for refused_cmd in [
            "clone https://github.com/Acme/Widgets ../outside",
            "clone https://github.com/Acme/Widgets /tmp/outside-clone",
            "clone https://github.com/Acme/Widgets escape-link",
            "clone --upload-pack=evil https://github.com/Acme/Widgets",
            "clone --recurse-submodules https://github.com/Acme/Widgets",
            "clone --mirror https://github.com/Acme/Widgets",
            "clone https://github.com/Acme/Widgets/../../Acme/Other.git",
            "clone https://github.com/Acme/Widgets/..",
            "clone https://github.com/Acme/Widgets/.",
            "clone https://github.com/Acme/Widgets/extra",
            "clone https://github.com/Acme/Widgets?token=1",
            "clone https://github.com/Acme/Widgets#frag",
            "clone https://github.com/Acme/Widgets%2f..%2fOther.git",
            "clone https://github.com/Acme/%2e%2e/Other.git",
            "clone https://github.com/Acme/Widgets%5cOther.git",
            "clone https://github.com/Acme/Widgets//",
            "clone https://github.com/Acme/..git",
        ] {
            let reply = serve_git(&refreshed, &fence, &work_real, &words(refused_cmd)).await;
            assert!(matches!(reply, Reply::Refused { ref message } if message != STOPPED), "expected refusal for {refused_cmd}, got {reply:?}");
        }

        assert_eq!(
            clone_command_args(&words("--depth 1"), REPO, Some("checkout")),
            words("clone --depth 1 -- https://github.com/Acme/Widgets.git checkout")
        );
        assert_eq!(strict_github_clone_repo("https://github.com/Acme/Widgets/../../Acme/Other.git"), None);
        assert_eq!(strict_github_clone_repo("https://github.com/Acme/Widgets%2e%2e"), None);
        assert_eq!(strict_github_clone_repo("https://github.com/Acme/Widgets/extra"), None);
        assert_eq!(strict_github_clone_repo("git@github.com:acme/widgets.git").as_deref(), Some("acme/widgets"));

        assert_eq!(
            serve_gh(&refreshed, &fence, &work_real, &words("auth git-credential get"), Some("protocol=https\nhost=github.com\n\n".into())).await,
            Reply::Refused { message: ALLOWED.into() },
            "gh auth git-credential must stay refused so raw host tokens never enter the sandbox"
        );
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&base);
    }
    #[tokio::test]
    async fn git_fetch_and_ls_remote_work_in_temp_clones_and_keep_cross_repo_fail_closed() {
        let base = std::env::temp_dir().join(format!("github-gate-fetch-{}", Uuid::new_v4().simple()));
        let work = base.join("quest");
        let temp = base.join("temp");
        let attached_clone = temp.join("attached");
        let other_clone = temp.join("other");
        let outside = base.join("outside");
        for dir in [&work, &attached_clone, &other_clone, &outside] {
            std::fs::create_dir_all(dir).unwrap();
        }
        for (dir, url) in [
            (&work, "https://github.com/Acme/Widgets.git"),
            (&attached_clone, "https://github.com/Acme/Widgets.git"),
            (&other_clone, "https://github.com/Other/Secret.git"),
            (&outside, "https://github.com/Acme/Widgets.git"),
        ] {
            assert!(std::process::Command::new("git").args(["init", "-q"]).current_dir(dir).status().unwrap().success());
            assert!(std::process::Command::new("git").args(["remote", "add", "origin", url]).current_dir(dir).status().unwrap().success());
        }
        let work_real = work.canonicalize().unwrap();
        let temp_real = temp.canonicalize().unwrap();
        let attached_real = attached_clone.canonicalize().unwrap();
        let other_real = other_clone.canonicalize().unwrap();
        let outside_real = outside.canonicalize().unwrap();
        let grant = Grant {
            repo: Some(REPO.into()),
            workdir: work_real.clone(),
            files: vec![work_real.clone(), temp_real.clone()],
            protected: words("main"),
        };
        let stopped = Reply::Refused { message: STOPPED.into() };
        let f = fence(Some(false));

        assert_eq!(serve_git(&grant, &f, &work_real, &words("fetch origin refs/pull/397/head")).await, stopped);
        assert_eq!(serve_git(&grant, &f, &attached_real, &words("fetch origin refs/pull/397/head")).await, stopped);
        assert_eq!(
            serve_git(&grant, &f, &work_real, &["-C".into(), attached_real.display().to_string(), "fetch".into(), "origin".into(), "refs/pull/397/head".into()]).await,
            stopped
        );
        assert_eq!(
            serve_git(&grant, &f, &work_real, &[format!("-C{}", attached_real.display()), "fetch".into(), "origin".into(), "main".into()]).await,
            stopped
        );
        assert_eq!(
            serve_git(&grant, &f, &temp_real, &words("ls-remote https://github.com/Acme/Widgets.git HEAD")).await,
            stopped
        );

        assert_eq!(serve_git(&grant, &f, &other_real, &words("fetch origin main")).await, Reply::Local);
        assert_eq!(serve_git(&grant, &f, &work_real, &words("fetch https://github.com/Other/Secret.git main")).await, Reply::Local);
        assert_eq!(serve_git(&grant, &f, &work_real, &words("fetch https://github.com/Acme/Widgets/../../Other/Secret.git main")).await, Reply::Local);
        assert_eq!(serve_git(&grant, &f, &temp_real, &words("ls-remote https://github.com/Other/Secret.git HEAD")).await, Reply::Local);
        assert_eq!(serve_git(&grant, &f, &outside_real, &words("fetch origin main")).await, Reply::Local);
        assert_eq!(
            serve_gh(&grant, &f, &work_real, &words("auth git-credential get"), Some("protocol=https\nhost=github.com\n\n".into())).await,
            Reply::Refused { message: ALLOWED.into() }
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn give_shims_preserves_git_shim_ahead_of_macos_login_shell_path_helper() {
        let base = std::env::temp_dir().join(format!("github-gate-zdot-{}", Uuid::new_v4().simple()));
        let shims = base.join("bin");
        std::fs::create_dir_all(&shims).unwrap();
        for tool in TOOLS {
            let path = shims.join(tool);
            std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        install_zdot(&shims).unwrap();

        let env = BTreeMap::from([(SHIMS_ENV.to_string(), shims.display().to_string())]);
        let mut cmd = tokio::process::Command::new("/bin/zsh");
        assert!(give_shims(&mut cmd, &env));
        let envs: BTreeMap<String, Option<String>> = cmd
            .as_std()
            .get_envs()
            .filter_map(|(k, v)| Some((k.to_str()?.to_string(), v.and_then(|v| v.to_str()).map(String::from))))
            .collect();
        let zdot = shims.join("zdot");
        assert_eq!(envs.get("ZDOTDIR").cloned().flatten().as_deref(), Some(zdot.to_str().unwrap()));

        #[cfg(target_os = "macos")]
        {
            let out = std::process::Command::new("/bin/zsh")
                .args(["-l", "-c", "command -v git"])
                .env("PATH", envs.get("PATH").cloned().flatten().unwrap_or_default())
                .env(SHIMS_ENV, shims.display().to_string())
                .env("ZDOTDIR", &zdot)
                .env("HOME", &base)
                .output()
                .unwrap();
            let resolved = String::from_utf8_lossy(&out.stdout).trim().to_string();
            assert_eq!(resolved, shims.join("git").display().to_string(), "stderr={}", String::from_utf8_lossy(&out.stderr));
        }

        let _ = std::fs::remove_dir_all(&base);
    }
}
