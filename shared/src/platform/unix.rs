use std::ffi::OsString;
use std::path::{Path, PathBuf};
use tracing::{info, warn};

const WANTED_OPEN_FILES: u64 = 65536;
const MACOS_OPEN_MAX: u64 = 10240;

pub const HOME_VAR: &str = "HOME";

pub fn home_dir() -> Option<OsString> {
    std::env::var_os(HOME_VAR)
}

pub fn child_home(value: OsString) -> Option<PathBuf> {
    Some(value.into())
}

pub fn own_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

pub fn check_home() -> std::io::Result<()> {
    Ok(())
}

pub const SHORT_SOCKET_PATHS: bool = true;
pub const STRICT_ROOT_VERIFICATION: bool = false;
pub const SUPPORTS_TERMINALS: bool = true;
pub const SUPPORTS_SCRIPT_SCHEDULES: bool = true;
pub const SUPPORTS_CONDITIONAL_SCHEDULES: bool = true;
pub const SUPPORTS_CHAT_SHELL: bool = true;
pub const SUPPORTS_COMMAND_LINE_REAP: bool = true;
pub const SHELLS_OFF_TEXT: &str = "Terminals from other devices are off on this Mac. Turn them on in the Loka app on it, under Devices.";
pub const CLAUDE_NOT_FOUND: &str = "Claude Code is not installed on this device, or Loka cannot find the claude command. Install it (curl -fsSL https://claude.ai/install.sh | bash) or put it on the PATH, then restart the Loka app or runner.";
pub const CLAUDE_PREFLIGHT_HINT: &str = "install Claude Code (curl -fsSL https://claude.ai/install.sh | bash) and sign in with `claude` (or set CLAUDE_CODE_OAUTH_TOKEN)";
pub const CODEX_INTERRUPT_KEEP: &[&str] = &["codex", "node_repl", "cua-repl", "loka-agent mcp"];

pub fn normal_path(path: PathBuf) -> PathBuf {
    path
}

pub fn program_in(dir: &Path, name: &str) -> Option<PathBuf> {
    Some(dir.join(name))
}

pub fn npm_script_in(_dir: &Path, _name: &str) -> Option<PathBuf> {
    None
}

pub fn path_aliases(_path: &Path) -> Vec<PathBuf> {
    Vec::new()
}

pub const HOST_ENV: &[&str] = &[];

pub const RESERVED_ENV: &[&str] = &[];

pub fn same_env_name(name: &str, other: &str) -> bool {
    name == other
}

pub fn env_name_starts_with(name: &str, prefix: &str) -> bool {
    name.starts_with(prefix)
}

pub fn disk_space(path: &Path) -> Option<(f64, f64)> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut stats) } != 0 {
        return None;
    }
    let block = stats.f_frsize as f64;
    Some((stats.f_bavail as f64 * block, stats.f_blocks as f64 * block))
}

pub fn disk_bytes(meta: &std::fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::blocks(meta) * 512
}

pub fn raise_open_files() -> Option<u64> {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        warn!("Could not read the open files limit");
        return None;
    }
    let before: u64 = limit.rlim_cur;
    let wanted = WANTED_OPEN_FILES.min(limit.rlim_max);
    if before >= wanted {
        return Some(before);
    }
    for target in [wanted, wanted.min(MACOS_OPEN_MAX)] {
        let raised = libc::rlimit { rlim_cur: target as libc::rlim_t, rlim_max: limit.rlim_max };
        if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &raised) } == 0 {
            info!(before, after = target, "Raised open files limit");
            return Some(target);
        }
    }
    warn!(limit = before, "Could not raise open files limit");
    Some(before)
}

pub fn hide_process_memory() -> bool {
    #[cfg(target_os = "linux")]
    {
        let ok = unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } == 0;
        if !ok {
            warn!("Could not mark the process non-dumpable; child processes of the same user can read its environment");
        }
        ok
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

pub fn open_files() -> Option<usize> {
    let entries = std::fs::read_dir("/dev/fd").ok()?;
    Some(entries.count().saturating_sub(1))
}

pub fn host_name() -> Option<String> {
    let mut buffer = [0u8; 256];
    let found = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } == 0;
    if !found {
        return None;
    }
    let end = buffer.iter().position(|byte| *byte == 0).unwrap_or(buffer.len());
    Some(String::from_utf8_lossy(&buffer[..end]).into_owned())
}

pub fn process_cpu_seconds() -> Option<f64> {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
        return None;
    }
    let seconds = |time: libc::timeval| time.tv_sec as f64 + time.tv_usec as f64 / 1e6;
    Some(seconds(usage.ru_utime) + seconds(usage.ru_stime))
}

#[cfg(target_os = "macos")]
pub fn resident_bytes() -> Option<u64> {
    let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
    let read = unsafe {
        libc::proc_pidinfo(std::process::id() as libc::c_int, libc::PROC_PIDTASKINFO, 0, (&mut info as *mut libc::proc_taskinfo).cast(), size)
    };
    (read == size).then_some(info.pti_resident_size)
}

#[cfg(not(target_os = "macos"))]
pub fn resident_bytes() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    Some(pages * page.max(0) as u64)
}

pub fn login_shell() -> String {
    let from_env = std::env::var("SHELL").ok();
    let candidates = if cfg!(target_os = "macos") { [account_shell(), from_env] } else { [from_env, account_shell()] };
    candidates
        .into_iter()
        .flatten()
        .find(|shell| usable_shell(shell))
        .unwrap_or_else(|| if cfg!(target_os = "macos") { "/bin/zsh".to_string() } else { "/bin/bash".to_string() })
}

fn usable_shell(shell: &str) -> bool {
    let path = Path::new(shell);
    path.is_absolute()
        && path.is_file()
        && !matches!(path.file_name().and_then(|name| name.to_str()), Some("nologin" | "false" | "true" | "sh"))
}

pub fn account_shell() -> Option<String> {
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    let mut buffer = vec![0 as libc::c_char; 16 * 1024];
    let code = unsafe { libc::getpwuid_r(libc::getuid(), &mut entry, buffer.as_mut_ptr(), buffer.len(), &mut found) };
    if code != 0 || found.is_null() || entry.pw_shell.is_null() {
        return None;
    }
    unsafe { std::ffi::CStr::from_ptr(entry.pw_shell) }.to_str().ok().map(str::to_string)
}

pub fn create_dir_with_private_acl(_dir: &Path) -> std::io::Result<()> {
    Ok(())
}

pub fn no_git_hooks() -> String {
    "/dev/null".into()
}

pub fn own_file_name(name: &str) -> String {
    name.into()
}

pub fn private_files_dir(shared: PathBuf) -> std::io::Result<PathBuf> {
    Ok(shared)
}

pub fn write_git_hook(_hook: &Path, _script: &str) -> Option<std::io::Result<()>> {
    None
}

pub fn git_credentials_dir() -> std::io::Result<PathBuf> {
    Ok(PathBuf::from("/tmp"))
}

pub fn is_same_folder(recorded: &Path, ours: &Path) -> bool {
    recorded == ours
}

pub fn is_own_folder(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir() && meta.uid() == unsafe { libc::geteuid() })
}

pub fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

pub fn is_private_owner_file(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.is_file() && meta.nlink() == 1 && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o777 == 0o600
}

pub fn shell_path(path: &Path) -> String {
    path.display().to_string()
}

pub fn claude_rule_path(path: &str) -> Option<String> {
    let p = path.trim_end_matches('/');
    Some(if p.starts_with('/') { format!("/{p}") } else { p.to_string() })
}

pub fn lean_claude_allow_rule(path: &Path) -> Option<String> {
    path.is_absolute().then(|| format!("Read(/{})", path.display()))
}

pub fn lean_claude_deny_rule(working_dir: &Path) -> std::io::Result<Option<String>> {
    Ok(working_dir.is_absolute().then(|| format!("Read(/{}/**)", working_dir.display())))
}

#[derive(Default)]
pub struct GitBashHold;

impl GitBashHold {
    pub fn start() -> Self {
        Self
    }

    pub fn check_running(&mut self) -> bool {
        true
    }

    pub fn restart_once(&mut self) {}

    pub fn take_warning(&mut self) -> Option<String> {
        None
    }

    pub fn cancel_flag(&self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false))
    }
}

pub fn exec(command: &mut std::process::Command) -> std::io::Error {
    std::os::unix::process::CommandExt::exec(command)
}

pub fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    file.write_all(bytes)?;
    file.sync_all()
}
