use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use uuid::Uuid;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER, ERROR_SHARING_VIOLATION, ERROR_SUCCESS, FILETIME,
    GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
    SE_OBJECT_TYPE, SetSecurityInfo,
};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, GetTokenInformation, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_ELEVATION,
    TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateDirectoryW, CreateFileW, DELETE, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_RENAME_INFO, FILE_RENAME_INFO_0, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdInfo, FileRenameInfoEx, GetDiskFreeSpaceExW,
    GetFileInformationByHandleEx, GetShortPathNameW,
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW, READ_CONTROL, SetFileInformationByHandle,
    WRITE_DAC,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::SystemInformation::{
    ComputerNameDnsHostname, GetComputerNameExW, GetSystemDirectoryW,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessHandleCount, GetProcessTimes, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION,
};

fn encode_wide_null(value: &OsStr) -> Option<Vec<u16>> {
    let mut wide: Vec<u16> = value.encode_wide().collect();
    if wide.contains(&0) {
        return None;
    }
    wide.push(0);
    Some(wide)
}

pub fn disk_space(path: &Path) -> Option<(f64, f64)> {
    let canonical = std::fs::canonicalize(path).ok()?;
    let target = if canonical.is_file() {
        canonical.parent()?
    } else {
        canonical.as_path()
    };
    let wide = encode_wide_null(target.as_os_str())?;
    let mut free_available: u64 = 0;
    let mut total_bytes: u64 = 0;
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free_available, &mut total_bytes, std::ptr::null_mut()) };
    (ok != 0).then_some((free_available as f64, total_bytes as f64))
}

pub const HOME_VAR: &str = "USERPROFILE";

pub fn home_dir() -> Option<OsString> {
    std::env::home_dir().filter(|home| home.is_absolute()).map(PathBuf::into_os_string)
}

pub fn child_home(value: OsString) -> Option<PathBuf> {
    Some(PathBuf::from(value)).filter(|home| home.is_absolute())
}

pub fn own_env(name: &str) -> Option<String> {
    if name.eq_ignore_ascii_case(HOME_VAR) {
        return home_dir()?.into_string().ok();
    }
    std::env::var(name).ok()
}

pub fn check_home() -> std::io::Result<()> {
    home_dir().map(|_| ()).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "Windows did not report a home folder for this user. Set USERPROFILE to your user folder and start Loka again.",
        )
    })
}

pub const SHORT_SOCKET_PATHS: bool = false;
pub const STRICT_ROOT_VERIFICATION: bool = true;
pub const SUPPORTS_TERMINALS: bool = false;
pub const SUPPORTS_SCRIPT_SCHEDULES: bool = false;
pub const SUPPORTS_CONDITIONAL_SCHEDULES: bool = false;
pub const SUPPORTS_CHAT_SHELL: bool = false;
pub const SUPPORTS_COMMAND_LINE_REAP: bool = false;
pub const SHELLS_OFF_TEXT: &str = "Terminals do not work on Windows yet.";
pub const CLAUDE_NOT_FOUND: &str = "Claude Code is not installed on this device, or Loka cannot find the claude command. Install it in PowerShell (irm https://claude.ai/install.ps1 | iex) or put it on the PATH, then restart the Loka app or runner.";
pub const CLAUDE_PREFLIGHT_HINT: &str = "install Claude Code in PowerShell (irm https://claude.ai/install.ps1 | iex) and sign in with `claude` (or set CLAUDE_CODE_OAUTH_TOKEN)";
pub const CODEX_INTERRUPT_KEEP: &[&str] = &[
    "codex",
    "node_repl",
    "cua-repl",
    "loka-agent mcp",
    "loka-agent.exe mcp",
    "loka-agent.exe\" mcp",
];

pub fn program_in(dir: &Path, name: &str) -> Option<PathBuf> {
    let is_exe = Path::new(name).extension().is_some_and(|extension| extension.eq_ignore_ascii_case("exe"));
    let file = if is_exe { name.to_string() } else { format!("{name}.exe") };
    Some(dir.join(file)).filter(|program| program.is_absolute())
}

pub fn npm_script_in(dir: &Path, name: &str) -> Option<PathBuf> {
    Some(dir.join(format!("{name}.cmd"))).filter(|script| script.is_absolute())
}

fn plain_path(path: &Path) -> Option<PathBuf> {
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else { return None };
    let mut plain = match prefix.kind() {
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => format!("{}:", drive as char),
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => format!(r"\\{}\{}", server.to_str()?, share.to_str()?),
        _ => return None,
    };
    if parts.next() != Some(Component::RootDir) {
        return None;
    }
    plain.push('\\');
    Some(PathBuf::from(plain).join(parts.as_path()))
}

const LONGEST_WORKING_DIR: usize = 258;

fn is_changed_in_short_form(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    if name.ends_with(['.', ' ']) {
        return true;
    }
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let port = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"));
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || port.is_some_and(|number| matches!(number, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
}

pub fn own_file_name(name: &str) -> String {
    let is_plain = |letter: char| matches!(letter, 'a'..='z' | '0'..='9' | ' ' | '-' | '_' | '.');
    if !name.is_empty() && name.chars().all(is_plain) && !is_changed_in_short_form(OsStr::new(name)) {
        return name.into();
    }
    let allowed = |letter: char| !letter.is_control() && !r#"<>:"/\|?*"#.contains(letter);
    let readable: String = name.chars().map(|letter| if allowed(letter) { letter } else { '_' }).collect();
    let own = Uuid::new_v5(&Uuid::NAMESPACE_OID, name.as_bytes()).simple().to_string();
    let stem = if is_changed_in_short_form(OsStr::new(name)) { "_" } else { "" };
    format!("{stem}{readable}-{}", &own[..12])
}

pub fn normal_path(path: PathBuf) -> PathBuf {
    let is_long_drive_path =
        matches!(path.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::VerbatimDisk(_)));
    if !is_long_drive_path || path.components().any(|part| matches!(part, Component::Normal(name) if is_changed_in_short_form(name))) {
        return path;
    }
    match plain_path(&path) {
        Some(short) if short.as_os_str().encode_wide().count() <= LONGEST_WORKING_DIR && is_same_file(&path, &short).unwrap_or(false) => short,
        _ => path,
    }
}

fn short_name(path: &Path) -> Option<PathBuf> {
    let wide = encode_wide_null(path.as_os_str())?;
    let size = unsafe { GetShortPathNameW(wide.as_ptr(), std::ptr::null_mut(), 0) };
    let mut buffer = vec![0u16; size as usize];
    let written = unsafe { GetShortPathNameW(wide.as_ptr(), buffer.as_mut_ptr(), size) };
    (written > 0 && written < size).then(|| PathBuf::from(OsString::from_wide(&buffer[..written as usize])))
}

fn from_nearest_known(path: &Path, form: impl Fn(&Path) -> Option<PathBuf>) -> Option<PathBuf> {
    path.ancestors().find_map(|known| {
        let found = plain_path(&form(known)?)?;
        let rest = path.strip_prefix(known).ok()?;
        Some(if rest.as_os_str().is_empty() { found } else { found.join(rest) })
    })
}

fn short_path(path: &Path) -> Option<PathBuf> {
    from_nearest_known(path, short_name)
}

fn long_path(path: &Path) -> Option<PathBuf> {
    plain_path(path)?;
    from_nearest_known(path, |known| std::fs::canonicalize(known).ok())
}

fn user_temp_dirs() -> Vec<PathBuf> {
    let usual = std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("Temp"));
    [Some(std::env::temp_dir()), usual].into_iter().flatten().filter_map(|dir| long_path(&dir)).collect()
}

fn git_bash_temp_path(path: &Path, temp: &Path) -> Option<PathBuf> {
    let mut parts = path.components();
    for wanted in temp.components() {
        if parts.next()?.as_os_str().to_str()?.to_lowercase() != wanted.as_os_str().to_str()?.to_lowercase() {
            return None;
        }
    }
    let rest = parts.as_path().to_str()?.replace('\\', "/");
    (!rest.is_empty()).then(|| PathBuf::from(format!("/tmp/{rest}")))
}

fn git_bash_path(plain: &Path) -> Option<PathBuf> {
    let text = plain.to_str()?.replace('\\', "/");
    let Some((drive, rest)) = text.split_once(':') else { return Some(PathBuf::from(text)) };
    Some(PathBuf::from(format!("/{}{rest}", drive.to_ascii_lowercase())))
}

fn short_parent_long_leaf(path: &Path) -> Option<PathBuf> {
    let plain = plain_path(path)?;
    let parent = plain.parent()?;
    let leaf = long_path(&plain)?.file_name()?.to_os_string();
    let short_parent = short_path(parent)?;
    Some(short_parent.join(leaf))
}

pub fn path_aliases(path: &Path) -> Vec<PathBuf> {
    let plain = plain_path(path);
    let short = short_path(path);
    let long = long_path(path);
    let mixed = short_parent_long_leaf(path);
    let bash = [&plain, &short, &long, &mixed].map(|form| git_bash_path(form.as_deref()?));
    let bash_temp = long.as_deref().and_then(|long| user_temp_dirs().iter().find_map(|temp| git_bash_temp_path(long, temp)));
    let mut aliases: Vec<PathBuf> = Vec::new();
    for form in [plain, short, long, mixed].into_iter().chain(bash).chain([bash_temp]).flatten() {
        if form.as_os_str() != path.as_os_str() && !aliases.iter().any(|known| known.as_os_str() == form.as_os_str()) {
            aliases.push(form);
        }
    }
    aliases
}

pub const HOST_ENV: &[&str] = &[
    "SystemRoot",
    "windir",
    "SystemDrive",
    "COMSPEC",
    "PATHEXT",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "USERNAME",
    "APPDATA",
    "LOCALAPPDATA",
    "ProgramData",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "TEMP",
    "TMP",
];

pub const RESERVED_ENV: &[&str] = &[
    "SYSTEMROOT",
    "WINDIR",
    "SYSTEMDRIVE",
    "COMSPEC",
    "PATHEXT",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
];

pub fn same_env_name(name: &str, other: &str) -> bool {
    name.eq_ignore_ascii_case(other)
}

pub fn env_name_starts_with(name: &str, prefix: &str) -> bool {
    name.get(..prefix.len()).is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

pub fn disk_bytes(meta: &std::fs::Metadata) -> u64 {
    if meta.is_file() { meta.len() } else { 0 }
}

pub fn raise_open_files() -> Option<u64> {
    None
}

pub fn hide_process_memory() -> bool {
    true
}

pub fn open_files() -> Option<usize> {
    let mut count: u32 = 0;
    let ok = unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) };
    (ok != 0).then_some(count as usize)
}

pub fn host_name() -> Option<String> {
    let mut size: u32 = 0;
    unsafe {
        GetComputerNameExW(ComputerNameDnsHostname, std::ptr::null_mut(), &mut size);
    }
    if size > 0 {
        let mut buffer = vec![0u16; size as usize];
        let ok = unsafe { GetComputerNameExW(ComputerNameDnsHostname, buffer.as_mut_ptr(), &mut size) };
        if ok != 0 {
            let len = (size as usize).min(buffer.len());
            let decoded = String::from_utf16_lossy(&buffer[..len]);
            let name = decoded.trim_end_matches('\0');
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }
    std::env::var("COMPUTERNAME").ok().filter(|name| !name.is_empty())
}

fn filetime_ticks(time: FILETIME) -> u64 {
    ((time.dwHighDateTime as u64) << 32) | (time.dwLowDateTime as u64)
}

pub fn process_cpu_seconds() -> Option<f64> {
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let mut created = zero;
    let mut exited = zero;
    let mut kernel = zero;
    let mut user = zero;
    let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user) };
    (ok != 0).then(|| filetime_ticks(kernel).saturating_add(filetime_ticks(user)) as f64 / 1e7)
}

pub fn resident_bytes() -> Option<u64> {
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    (ok != 0).then_some(counters.WorkingSetSize as u64)
}

fn windows_system_dir() -> Option<PathBuf> {
    let size = unsafe { GetSystemDirectoryW(std::ptr::null_mut(), 0) };
    if size == 0 {
        return None;
    }
    let mut buffer = vec![0u16; size as usize];
    let written = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), size) };
    if written == 0 || written >= size {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&buffer[..written as usize])))
}

fn resolve_login_shell(path_env: Option<&OsStr>, system_root: Option<&OsStr>, comspec: Option<&OsStr>) -> String {
    if let Some(paths) = path_env {
        if let Some(pwsh) = std::env::split_paths(paths)
            .filter(|dir| !dir.as_os_str().is_empty() && dir.is_absolute())
            .map(|dir| dir.join("pwsh.exe"))
            .find(|path| path.is_file())
        {
            return pwsh.to_string_lossy().into_owned();
        }
    }
    let valid_root = system_root
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    if let Some(root) = &valid_root {
        let powershell = root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        if powershell.is_file() {
            return powershell.to_string_lossy().into_owned();
        }
    }
    if let Some(comspec) = comspec
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_file())
    {
        return comspec.to_string_lossy().into_owned();
    }
    if let Some(root) = &valid_root {
        let cmd = root.join(r"System32\cmd.exe");
        if cmd.is_file() {
            return cmd.to_string_lossy().into_owned();
        }
    }
    let system_dir = windows_system_dir().unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32"));
    let powershell = system_dir.join(r"WindowsPowerShell\v1.0\powershell.exe");
    if powershell.is_file() {
        return powershell.to_string_lossy().into_owned();
    }
    system_dir.join("cmd.exe").to_string_lossy().into_owned()
}

pub fn login_shell() -> String {
    resolve_login_shell(
        std::env::var_os("PATH").as_deref(),
        std::env::var_os("SystemRoot").as_deref(),
        std::env::var_os("COMSPEC").as_deref(),
    )
}

pub fn account_shell() -> Option<String> {
    None
}

struct WinHandle(HANDLE);

impl Drop for WinHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

pub(super) struct LocalAllocGuard(pub(super) *mut core::ffi::c_void);

impl Drop for LocalAllocGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                LocalFree(self.0);
            }
        }
    }
}

struct TempFileGuard(Option<PathBuf>);

impl TempFileGuard {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

unsafe fn wide_ptr_to_string(ptr: *const u16) -> String {
    let mut len = 0usize;
    while *ptr.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
}

pub(super) fn sid_to_string(sid: PSID) -> std::io::Result<String> {
    let mut text: *mut u16 = std::ptr::null_mut();
    let converted = unsafe { ConvertSidToStringSidW(sid, &mut text) };
    if converted == 0 || text.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let _text_guard = LocalAllocGuard(text.cast());
    Ok(unsafe { wide_ptr_to_string(text) })
}

pub(super) fn current_user_sid() -> std::io::Result<String> {
    user_sid_of(unsafe { GetCurrentProcess() })
}

pub(super) fn process_user_sid(pid: u32) -> std::io::Result<String> {
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let process = WinHandle(raw);
    user_sid_of(process.0)
}

fn user_sid_of(process: HANDLE) -> std::io::Result<String> {
    let mut raw_token: HANDLE = std::ptr::null_mut();
    let opened = unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut raw_token) };
    if opened == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let token = WinHandle(raw_token);
    let mut byte_len: u32 = 0;
    let probe = unsafe { GetTokenInformation(token.0, TokenUser, std::ptr::null_mut(), 0, &mut byte_len) };
    if probe != 0 || byte_len < std::mem::size_of::<TOKEN_USER>() as u32 {
        return Err(std::io::Error::other("unexpected token user length"));
    }
    let probe_err = std::io::Error::last_os_error();
    if probe_err.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) {
        return Err(probe_err);
    }
    let word_count = (byte_len as usize).div_ceil(std::mem::size_of::<usize>());
    let mut buffer = vec![0usize; word_count];
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            byte_len,
            &mut byte_len,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let token_user = unsafe { &*(buffer.as_ptr().cast::<TOKEN_USER>()) };
    if token_user.User.Sid.is_null() {
        return Err(std::io::Error::other("missing token user SID"));
    }
    sid_to_string(token_user.User.Sid)
}

fn private_file_aces() -> std::io::Result<String> {
    let sid = current_user_sid()?;
    Ok(format!("(A;;FA;;;{sid})(A;;FA;;;SY)"))
}

pub(super) fn private_file_sddl() -> std::io::Result<String> {
    Ok(format!("D:P{}", private_file_aces()?))
}

pub(super) fn security_descriptor_from_sddl(sddl: &str) -> std::io::Result<LocalAllocGuard> {
    let wide = encode_wide_null(OsStr::new(sddl))
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid SDDL"))?;
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    };
    if converted == 0 || descriptor.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(LocalAllocGuard(descriptor))
}

const FILE_RENAME_FLAG_REPLACE_IF_EXISTS: u32 = 0x0000_0001;
const FILE_RENAME_FLAG_POSIX_SEMANTICS: u32 = 0x0000_0002;
pub(super) const RENAME_MAX_ATTEMPTS: usize = 10;

fn temp_sibling_path(path: &Path) -> std::io::Result<PathBuf> {
    let file_name = path
        .file_name()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing file name"))?;
    let parent_dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temp_name = OsString::from(".");
    temp_name.push(file_name);
    temp_name.push(format!(".tmp-{}", Uuid::new_v4().simple()));
    Ok(parent_dir.join(temp_name))
}

fn is_transient_rename_error(err: &std::io::Error) -> bool {
    matches!(
        err.raw_os_error(),
        Some(code) if code == ERROR_ACCESS_DENIED as i32 || code == ERROR_SHARING_VIOLATION as i32
    )
}

fn target_refuses_overwrite(target: &Path) -> bool {
    std::fs::metadata(target).is_ok_and(|meta| meta.is_dir() || meta.permissions().readonly())
}

pub(super) fn rename_backoff(attempt: usize) -> Duration {
    Duration::from_millis((5 * (attempt as u64 + 1)).min(25))
}

fn rename_posix_on_handle(handle: HANDLE, target_wide_without_nul: &[u16]) -> std::io::Result<()> {
    let header_offset = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let name_bytes = target_wide_without_nul
        .len()
        .checked_mul(std::mem::size_of::<u16>())
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "target path too long"))?;
    let total_bytes = (header_offset + (target_wide_without_nul.len() + 1) * std::mem::size_of::<u16>())
        .max(std::mem::size_of::<FILE_RENAME_INFO>());
    let total_bytes_u32 = u32::try_from(total_bytes)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "rename buffer too large"))?;
    let words = total_bytes.div_ceil(std::mem::size_of::<usize>());
    let mut buffer = vec![0usize; words];
    let info = unsafe { &mut *(buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>()) };
    info.Anonymous = FILE_RENAME_INFO_0 {
        Flags: FILE_RENAME_FLAG_REPLACE_IF_EXISTS | FILE_RENAME_FLAG_POSIX_SEMANTICS,
    };
    info.RootDirectory = std::ptr::null_mut();
    info.FileNameLength = name_bytes;
    let dst = unsafe { (buffer.as_mut_ptr().cast::<u8>()).add(header_offset).cast::<u16>() };
    unsafe {
        std::ptr::copy_nonoverlapping(target_wide_without_nul.as_ptr(), dst, target_wide_without_nul.len());
        *dst.add(target_wide_without_nul.len()) = 0;
    }
    let ok = unsafe { SetFileInformationByHandle(handle, FileRenameInfoEx, buffer.as_ptr().cast(), total_bytes_u32) };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

pub fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let file_name = path
        .file_name()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing file name"))?;
    if encode_wide_null(path.as_os_str()).is_none() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid target path"));
    }
    let parent_raw = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent_raw.as_os_str().is_empty() && parent_raw != Path::new(".") {
        std::fs::create_dir_all(parent_raw)?;
    }
    let canonical_parent = std::fs::canonicalize(parent_raw)?;
    let target_path = canonical_parent.join(file_name);
    let temp_path = temp_sibling_path(&target_path)?;
    let temp_wide = encode_wide_null(temp_path.as_os_str())
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid temp path"))?;
    let target_wide = encode_wide_null(target_path.as_os_str())
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid target path"))?;
    let target_wide_no_nul = &target_wide[..target_wide.len() - 1];
    let sddl = private_file_sddl()?;
    let descriptor = security_descriptor_from_sddl(&sddl)?;
    let security_attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    let handle = unsafe {
        CreateFileW(
            temp_wide.as_ptr(),
            GENERIC_WRITE | DELETE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            &security_attributes,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error());
    }
    let mut temp_guard = TempFileGuard(Some(temp_path));
    let mut renamed = false;
    {
        let mut file = unsafe { std::fs::File::from_raw_handle(handle) };
        file.write_all(bytes)?;
        file.sync_all()?;
        for attempt in 0..RENAME_MAX_ATTEMPTS {
            match rename_posix_on_handle(file.as_raw_handle() as HANDLE, target_wide_no_nul) {
                Ok(()) => {
                    renamed = true;
                    break;
                }
                Err(err) => {
                    if target_refuses_overwrite(&target_path) {
                        return Err(err);
                    }
                    if is_transient_rename_error(&err) && attempt + 1 < RENAME_MAX_ATTEMPTS {
                        std::thread::sleep(rename_backoff(attempt));
                        continue;
                    }
                    break;
                }
            }
        }
    }
    if !renamed {
        let mut last_err = None;
        for attempt in 0..RENAME_MAX_ATTEMPTS {
            let moved = unsafe {
                MoveFileExW(
                    temp_wide.as_ptr(),
                    target_wide.as_ptr(),
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                )
            };
            if moved != 0 {
                renamed = true;
                break;
            }
            let err = std::io::Error::last_os_error();
            if target_refuses_overwrite(&target_path) {
                return Err(err);
            }
            let retry = is_transient_rename_error(&err) && attempt + 1 < RENAME_MAX_ATTEMPTS;
            last_err = Some(err);
            if retry {
                std::thread::sleep(rename_backoff(attempt));
                continue;
            }
            break;
        }
        if !renamed {
            return Err(last_err.unwrap_or_else(std::io::Error::last_os_error));
        }
    }
    temp_guard.disarm();
    Ok(())
}

fn private_dir_sddl() -> std::io::Result<String> {
    let sid = current_user_sid()?;
    Ok(format!("O:{sid}D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)"))
}

pub fn create_dir_with_private_acl(dir: &Path) -> std::io::Result<()> {
    let invalid = || std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid private folder path");
    let name = dir.file_name().ok_or_else(invalid)?;
    let parent = dir.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let target = std::fs::canonicalize(parent)?.join(name);
    let wide = encode_wide_null(target.as_os_str()).ok_or_else(invalid)?;
    let descriptor = security_descriptor_from_sddl(&private_dir_sddl()?)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    if unsafe { CreateDirectoryW(wide.as_ptr(), &attributes) } == 0 {
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(error);
        }
    }
    keep_dir_private(&target, &descriptor)
}

fn keep_dir_private(dir: &Path, wanted: &LocalAllocGuard) -> std::io::Result<()> {
    let refused = |reason: &str| std::io::Error::new(std::io::ErrorKind::PermissionDenied, format!("{} {reason}", dir.display()));
    let folder = std::fs::OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir)?;
    let found = folder.metadata()?;
    let (owner, us) = (owner_sid(&folder, SE_FILE_OBJECT)?, current_user_sid()?);
    if !is_our_folder(found.is_dir(), found.file_type().is_symlink(), &owner, &us) {
        return Err(refused("already exists and is not a folder of this user, so it cannot be a private folder"));
    }
    let private = access_rules(&dacl_sddl_from_descriptor(wanted.0)?).ok_or_else(|| refused("has no private access rules"))?;
    let is_private = || Ok::<bool, std::io::Error>(access_rules(&handle_dacl_sddl(&folder)?).as_ref() == Some(&private));
    if is_private()? {
        return Ok(());
    }
    set_private_dacl(&folder, wanted)?;
    if !is_private()? {
        return Err(refused("could not be closed to other users"));
    }
    Ok(())
}

pub(crate) fn is_our_folder(is_dir: bool, is_link: bool, owner: &str, us: &str) -> bool {
    is_dir && !is_link && owner == us
}

pub fn private_files_dir(shared: PathBuf) -> std::io::Result<PathBuf> {
    let dir = shared.join("loka-private");
    create_dir_with_private_acl(&dir)?;
    Ok(dir)
}

const NEVER_A_FOLDER: &str = r"C:\loka<no-hooks>";

pub fn no_git_hooks() -> String {
    no_git_hooks_in(std::env::temp_dir())
}

pub(super) fn no_git_hooks_in(temp: PathBuf) -> String {
    let empty = || {
        let dir = std::path::absolute(private_files_dir(temp)?)?.join("no-git-hooks");
        create_dir_with_private_acl(&dir)?;
        let is_empty = std::fs::read_dir(&dir)?.next().is_none();
        Ok::<_, std::io::Error>(dir.into_os_string().into_string().ok().filter(|_| is_empty))
    };
    empty().ok().flatten().unwrap_or_else(|| NEVER_A_FOLDER.into())
}

pub fn write_git_hook(hook: &Path, script: &str) -> Option<std::io::Result<()>> {
    Some(write_private_file(hook, script.as_bytes()))
}

pub fn git_credentials_dir() -> std::io::Result<PathBuf> {
    private_files_dir(std::env::temp_dir())
}

pub fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| {
        meta.is_dir()
            && !meta.file_type().is_symlink()
            && (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) == 0
    })
}

pub fn is_own_folder(dir: &Path) -> bool {
    let checked = || {
        let folder = std::fs::OpenOptions::new()
            .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(dir)?;
        let found = folder.metadata()?;
        let ours = is_our_owner(&owner_sid(&folder, SE_FILE_OBJECT)?, &current_user_sid()?, is_elevated()?);
        Ok::<bool, std::io::Error>(
            found.is_dir()
                && !found.file_type().is_symlink()
                && (found.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) == 0
                && ours,
        )
    };
    checked().unwrap_or(false)
}

const ADMINISTRATORS: &str = "S-1-5-32-544";

pub(crate) fn is_our_owner(owner: &str, us: &str, elevated: bool) -> bool {
    owner == us || (elevated && owner == ADMINISTRATORS)
}

pub fn is_same_file(one: &Path, other: &Path) -> std::io::Result<bool> {
    let open = |path: &Path| std::fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path);
    let (one, other) = (open(one)?, open(other)?);
    Ok(file_identity(&one)? == file_identity(&other)?)
}

pub fn is_same_folder(recorded: &Path, ours: &Path) -> bool {
    let on_a_drive = matches!(recorded.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)));
    on_a_drive && recorded.is_absolute() && is_same_file(recorded, ours).unwrap_or(false)
}

fn file_identity(file: &std::fs::File) -> std::io::Result<(u64, [u8; 16])> {
    let mut info = FILE_ID_INFO::default();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&mut info as *mut FILE_ID_INFO).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((info.VolumeSerialNumber, info.FileId.Identifier))
}

fn is_elevated() -> std::io::Result<bool> {
    let mut raw_token: HANDLE = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw_token) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let token = WinHandle(raw_token);
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut read = 0;
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut read,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(elevation.TokenIsElevated != 0)
}

pub fn is_private_owner_file(_meta: &std::fs::Metadata) -> bool {
    false
}

pub fn shell_path(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\\', "/").replace('\'', r"'\''"))
}

pub fn claude_rule_path(path: &str) -> Option<String> {
    if path.starts_with('~') {
        return Some(path.trim_end_matches(['/', '\\']).to_string());
    }
    if path.starts_with('/') && !path.starts_with("//") {
        let trimmed = path.trim_end_matches('/');
        return Some(if trimmed.starts_with('/') { format!("/{trimmed}") } else { trimmed.to_string() });
    }
    let mut components = Path::new(path).components();
    let drive = match components.next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => (letter as char).to_ascii_lowercase(),
            _ => return None,
        },
        _ => return None,
    };
    if !matches!(components.next(), Some(Component::RootDir)) {
        return None;
    }
    let mut rule = format!("//{drive}");
    for component in components {
        match component {
            Component::Normal(part) => {
                rule.push('/');
                for ch in part.to_str()?.chars() {
                    if matches!(ch, '[' | ']') {
                        rule.push('\\');
                    }
                    rule.push(ch);
                }
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(rule)
}

pub fn lean_claude_allow_rule(path: &Path) -> Option<String> {
    path.is_absolute()
        .then(|| path.to_str().and_then(claude_rule_path))
        .flatten()
        .map(|rule| format!("Read({rule})"))
}

pub fn lean_claude_deny_rule(working_dir: &Path) -> std::io::Result<Option<String>> {
    let rule = working_dir
        .is_absolute()
        .then(|| working_dir.to_str().and_then(claude_rule_path))
        .flatten()
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("working folder cannot be expressed as a Claude read rule: {}", working_dir.display()),
            )
        })?;
    Ok(Some(format!("Read({rule}/**)")))
}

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

pub struct StopSignals {
    ctrl_c: tokio::signal::windows::CtrlC,
    ctrl_break: tokio::signal::windows::CtrlBreak,
    close: tokio::signal::windows::CtrlClose,
}

impl StopSignals {
    pub fn listen() -> std::io::Result<Self> {
        Ok(Self {
            ctrl_c: tokio::signal::windows::ctrl_c()?,
            ctrl_break: tokio::signal::windows::ctrl_break()?,
            close: tokio::signal::windows::ctrl_close()?,
        })
    }

    pub async fn recv(&mut self) -> &'static str {
        tokio::select! {
            _ = self.ctrl_c.recv() => "Ctrl+C",
            _ = self.ctrl_break.recv() => "Ctrl+Break",
            _ = self.close.recv() => "a closed console window",
        }
    }
}

pub fn exec(_command: &mut std::process::Command) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Unsupported, "Windows cannot replace this program with another one")
}

fn access_rules(sddl: &str) -> Option<String> {
    let rules = sddl.strip_prefix("D:PAI").or_else(|| sddl.strip_prefix("D:P"))?;
    Some(rules.to_string())
}

fn set_private_dacl(object: &impl AsRawHandle, wanted: &LocalAllocGuard) -> std::io::Result<()> {
    let mut present = 0;
    let mut defaulted = 0;
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let read = unsafe { GetSecurityDescriptorDacl(wanted.0, &mut present, &mut dacl, &mut defaulted) };
    if read == 0 {
        return Err(std::io::Error::last_os_error());
    }
    if present == 0 || dacl.is_null() {
        return Err(std::io::Error::other("the private access rules are empty"));
    }
    let status = unsafe {
        SetSecurityInfo(
            object.as_raw_handle(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            dacl,
            std::ptr::null(),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(std::io::Error::from_raw_os_error(status as i32));
    }
    Ok(())
}

pub(super) fn owner_sid(object: &impl AsRawHandle, kind: SE_OBJECT_TYPE) -> std::io::Result<String> {
    let mut owner: PSID = std::ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            object.as_raw_handle(),
            kind,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(std::io::Error::from_raw_os_error(status as i32));
    }
    let _descriptor_guard = LocalAllocGuard(descriptor);
    if owner.is_null() {
        return Err(std::io::Error::other("the object has no owner"));
    }
    sid_to_string(owner)
}

fn dacl_sddl_from_descriptor(descriptor: PSECURITY_DESCRIPTOR) -> std::io::Result<String> {
    let mut sddl_ptr: *mut u16 = std::ptr::null_mut();
    let ok = unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &mut sddl_ptr,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 || sddl_ptr.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let _sddl_guard = LocalAllocGuard(sddl_ptr.cast());
    Ok(unsafe { wide_ptr_to_string(sddl_ptr) })
}

#[cfg(test)]
pub(crate) fn file_dacl_sddl(path: &Path) -> std::io::Result<String> {
    let canonical = std::fs::canonicalize(path)?;
    let file = std::fs::OpenOptions::new().access_mode(READ_CONTROL).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(&canonical)?;
    handle_dacl_sddl(&file)
}

pub(crate) fn handle_dacl_sddl(object: &impl AsRawHandle) -> std::io::Result<String> {
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            object.as_raw_handle(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS || descriptor.is_null() {
        return Err(std::io::Error::from_raw_os_error(status as i32));
    }
    let _descriptor_guard = LocalAllocGuard(descriptor);
    dacl_sddl_from_descriptor(descriptor)
}

#[cfg(test)]
pub(crate) fn is_exact_private_dacl_sddl(actual: &str) -> std::io::Result<bool> {
    let expected = private_file_sddl()?;
    let descriptor = security_descriptor_from_sddl(&expected)?;
    let canonical = dacl_sddl_from_descriptor(descriptor.0)?.to_ascii_uppercase();
    let aces = canonical
        .strip_prefix("D:P")
        .ok_or_else(|| std::io::Error::other(format!("unexpected canonical SDDL: {canonical}")))?;
    let normalized = actual.to_ascii_uppercase();
    Ok(normalized == format!("D:P{aces}") || normalized == format!("D:PAI{aces}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Component;
    use uuid::Uuid;

    fn relative_path_from(base: &Path, target: &Path) -> Option<PathBuf> {
        let base_components: Vec<Component<'_>> = base.components().collect();
        let target_components: Vec<Component<'_>> = target.components().collect();
        if base_components.first() != target_components.first() {
            return None;
        }
        let shared = base_components
            .iter()
            .zip(target_components.iter())
            .take_while(|(left, right)| left == right)
            .count();
        let mut relative = PathBuf::new();
        for component in &base_components[shared..] {
            if matches!(component, Component::Normal(_)) {
                relative.push("..");
            }
        }
        for component in &target_components[shared..] {
            relative.push(component.as_os_str());
        }
        (!relative.is_absolute()).then_some(relative)
    }

    #[test]
    fn only_what_is_below_the_temp_folder_has_a_tmp_form() {
        let temp = Path::new(r"C:\Users\Zoë Ünal\AppData\Local\Temp");
        for (path, form) in [
            (r"C:\Users\Zoë Ünal\AppData\Local\Temp\loka-q-1\log", Some("/tmp/loka-q-1/log")),
            (r"c:\USERS\ZOË ÜNAL\appdata\LOCAL\temp\Loka Q", Some("/tmp/Loka Q")),
            (r"C:\Users\Zoë Ünal\AppData\Local\Temp", None),
            (r"C:\Users\Zoë Ünal\AppData\Local\Temporary\loka-q-1", None),
            (r"C:\Users\Zoë Ünal\AppData\Local", None),
            (r"D:\Users\Zoë Ünal\AppData\Local\Temp\loka-q-1", None),
        ] {
            assert_eq!(git_bash_temp_path(Path::new(path), temp), form.map(PathBuf::from), "{path}");
        }
    }

    #[test]
    fn resolve_login_shell_rejects_relative_paths_and_follows_fallback_order() {
        let root = std::env::temp_dir().join(format!("loka-shell-{}", Uuid::new_v4().simple()));
        let planted_dir = root.join("planted");
        let planted_pwsh = planted_dir.join("pwsh.exe");
        let win_with_ps = root.join("win-with-ps");
        let fake_ps = win_with_ps.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let win_with_cmd = root.join("win-with-cmd");
        let fake_cmd = win_with_cmd.join(r"System32\cmd.exe");
        let custom_comspec = root.join("custom-cmd.exe");

        std::fs::create_dir_all(&planted_dir).unwrap();
        std::fs::write(&planted_pwsh, b"").unwrap();
        std::fs::create_dir_all(fake_ps.parent().unwrap()).unwrap();
        std::fs::write(&fake_ps, b"").unwrap();
        std::fs::create_dir_all(fake_cmd.parent().unwrap()).unwrap();
        std::fs::write(&fake_cmd, b"").unwrap();
        std::fs::write(&custom_comspec, b"").unwrap();

        let cwd = std::env::current_dir().unwrap();
        let mut unsafe_segments = vec![PathBuf::from(""), PathBuf::from(".")];
        if let Some(rel_planted) = relative_path_from(&cwd, &planted_dir) {
            assert!(rel_planted.join("pwsh.exe").is_file());
            unsafe_segments.push(rel_planted);
        }
        let unsafe_path = std::env::join_paths(&unsafe_segments).unwrap();
        let chosen_ignoring_relative_path = resolve_login_shell(
            Some(unsafe_path.as_os_str()),
            Some(win_with_ps.as_os_str()),
            Some(custom_comspec.as_os_str()),
        );
        assert_eq!(chosen_ignoring_relative_path, fake_ps.to_string_lossy());

        let mut mixed_segments = unsafe_segments.clone();
        mixed_segments.push(planted_dir.clone());
        let mixed_path = std::env::join_paths(&mixed_segments).unwrap();
        let chosen_pwsh = resolve_login_shell(
            Some(mixed_path.as_os_str()),
            Some(win_with_ps.as_os_str()),
            Some(custom_comspec.as_os_str()),
        );
        assert_eq!(chosen_pwsh, planted_pwsh.to_string_lossy());

        let chosen_ps = resolve_login_shell(
            None,
            Some(win_with_ps.as_os_str()),
            Some(custom_comspec.as_os_str()),
        );
        assert_eq!(chosen_ps, fake_ps.to_string_lossy());

        let chosen_comspec = resolve_login_shell(
            None,
            Some(win_with_cmd.as_os_str()),
            Some(custom_comspec.as_os_str()),
        );
        assert_eq!(chosen_comspec, custom_comspec.to_string_lossy());

        let relative_comspec = relative_path_from(&cwd, &custom_comspec).unwrap_or_else(|| PathBuf::from(r"relative\cmd.exe"));
        let chosen_cmd_ignoring_relative_comspec = resolve_login_shell(
            None,
            Some(win_with_cmd.as_os_str()),
            Some(relative_comspec.as_os_str()),
        );
        assert_eq!(chosen_cmd_ignoring_relative_comspec, fake_cmd.to_string_lossy());

        let chosen_cmd = resolve_login_shell(None, Some(win_with_cmd.as_os_str()), None);
        assert_eq!(chosen_cmd, fake_cmd.to_string_lossy());

        let bogus_root = root.join("nonexistent-windows");
        let chosen_from_bogus_sysroot = resolve_login_shell(None, Some(bogus_root.as_os_str()), None);
        assert!(Path::new(&chosen_from_bogus_sysroot).is_file(), "expected existing fallback shell: {chosen_from_bogus_sysroot}");

        let chosen_ignoring_relative_sysroot = resolve_login_shell(None, Some(OsStr::new(r"relative\Windows")), None);
        assert!(Path::new(&chosen_ignoring_relative_sysroot).is_file(), "expected existing fallback shell: {chosen_ignoring_relative_sysroot}");

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn temp_sibling_path_handles_bare_filenames_and_rejects_missing_file_names() {
        let bare = temp_sibling_path(Path::new("secret.key")).unwrap();
        assert_eq!(bare.parent(), Some(Path::new(".")));
        let bare_name = bare.file_name().unwrap().to_string_lossy();
        assert!(bare_name.starts_with(".secret.key.tmp-"), "unexpected temp name: {bare_name}");

        let nested = temp_sibling_path(Path::new(r"nested\secret.key")).unwrap();
        assert_eq!(nested.parent(), Some(Path::new("nested")));
        let nested_name = nested.file_name().unwrap().to_string_lossy();
        assert!(nested_name.starts_with(".secret.key.tmp-"), "unexpected temp name: {nested_name}");

        for invalid in [Path::new(""), Path::new(r"C:\"), Path::new("."), Path::new("..")] {
            let err = temp_sibling_path(invalid).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "expected InvalidInput for {:?}", invalid);
        }
    }

    #[test]
    fn resolve_git_bash_follows_order_and_never_picks_bash_on_path() {
        let root = std::env::temp_dir().join(format!("loka-git-bash-{}", Uuid::new_v4().simple()));
        let wsl = root.join("wsl");
        let path_git = root.join("path-git");
        let pf = root.join("pf");
        let pf_git = pf.join("Git");
        let configured = root.join("configured").join("bin").join("bash.exe");
        let empty = root.join("empty");

        std::fs::create_dir_all(&wsl).unwrap();
        std::fs::write(wsl.join("bash.exe"), b"").unwrap();
        std::fs::create_dir_all(path_git.join("cmd")).unwrap();
        std::fs::create_dir_all(path_git.join("bin")).unwrap();
        std::fs::create_dir_all(path_git.join("usr").join("bin")).unwrap();
        std::fs::write(path_git.join("cmd").join("git.exe"), b"").unwrap();
        std::fs::write(path_git.join("bin").join("bash.exe"), b"").unwrap();
        std::fs::write(path_git.join("usr").join("bin").join("bash.exe"), b"").unwrap();
        std::fs::write(path_git.join("usr").join("bin").join("cygpath.exe"), b"").unwrap();
        std::fs::create_dir_all(pf_git.join("usr").join("bin")).unwrap();
        std::fs::write(pf_git.join("usr").join("bin").join("bash.exe"), b"").unwrap();
        std::fs::write(pf_git.join("usr").join("bin").join("cygpath.exe"), b"").unwrap();
        std::fs::create_dir_all(configured.parent().unwrap()).unwrap();
        std::fs::write(&configured, b"").unwrap();
        std::fs::create_dir_all(&empty).unwrap();

        let win_root = root.join("Windows");
        let wsl_sys32 = win_root.join("System32").join("bash.exe");
        let text_file = root.join("not_bash.txt");
        std::fs::create_dir_all(wsl_sys32.parent().unwrap()).unwrap();
        std::fs::write(&wsl_sys32, b"").unwrap();
        std::fs::write(&text_file, b"hello").unwrap();

        let wsl_only = std::env::join_paths([&wsl]).unwrap();
        assert_eq!(resolve_git_bash(None, Some(&wsl_only), Some(empty.as_os_str()), Some(&win_root)), None);

        let relative_path = std::env::join_paths([Path::new("."), Path::new("relative")]).unwrap();
        assert_eq!(
            resolve_git_bash(Some(OsStr::new(r"relative\bash.exe")), Some(&relative_path), Some(empty.as_os_str()), Some(&win_root)),
            None
        );

        assert_eq!(
            resolve_git_bash(None, Some(&wsl_only), Some(pf.as_os_str()), Some(&win_root)),
            Some(pf_git.join("usr").join("bin").join("bash.exe"))
        );

        let with_git = std::env::join_paths([&wsl, &path_git.join("cmd")]).unwrap();
        assert_eq!(
            resolve_git_bash(None, Some(&with_git), Some(pf.as_os_str()), Some(&win_root)),
            Some(path_git.join("bin").join("bash.exe"))
        );

        assert_eq!(
            resolve_git_bash(Some(text_file.as_os_str()), Some(&with_git), Some(pf.as_os_str()), Some(&win_root)),
            Some(path_git.join("bin").join("bash.exe"))
        );
        assert_eq!(
            resolve_git_bash(Some(wsl_sys32.as_os_str()), Some(&with_git), Some(pf.as_os_str()), Some(&win_root)),
            Some(path_git.join("bin").join("bash.exe"))
        );

        assert_eq!(
            resolve_git_bash(Some(configured.as_os_str()), Some(&with_git), Some(pf.as_os_str()), Some(&win_root)),
            Some(configured)
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_git_bash_skips_shim_and_unrelated_sibling_bash_without_executing() {
        let root = std::env::temp_dir().join(format!("loka-h5-shim-{}", Uuid::new_v4().simple()));
        let shims = root.join("tools").join("shims");
        let sibling_bin = root.join("tools").join("bin");
        let ancestor_bin = root.join("bin");
        let pf = root.join("pf");
        let pf_git = pf.join("Git");
        let mingw_git = root.join("portable-git");
        let empty = root.join("empty");
        let win_root = root.join("Windows");

        std::fs::create_dir_all(&shims).unwrap();
        std::fs::create_dir_all(&sibling_bin).unwrap();
        std::fs::create_dir_all(&ancestor_bin).unwrap();
        std::fs::create_dir_all(pf_git.join("bin")).unwrap();
        std::fs::create_dir_all(pf_git.join("usr").join("bin")).unwrap();
        std::fs::create_dir_all(mingw_git.join("mingw64").join("bin")).unwrap();
        std::fs::create_dir_all(mingw_git.join("bin")).unwrap();
        std::fs::create_dir_all(mingw_git.join("usr").join("bin")).unwrap();
        std::fs::create_dir_all(&empty).unwrap();

        std::fs::write(shims.join("git.exe"), b"not-executable").unwrap();
        std::fs::write(sibling_bin.join("git.exe"), b"not-executable").unwrap();
        std::fs::write(sibling_bin.join("bash.exe"), b"not-executable").unwrap();
        std::fs::write(ancestor_bin.join("bash.exe"), b"not-executable").unwrap();

        std::fs::write(pf_git.join("bin").join("bash.exe"), b"").unwrap();
        std::fs::write(pf_git.join("usr").join("bin").join("bash.exe"), b"").unwrap();
        std::fs::write(pf_git.join("usr").join("bin").join("cygpath.exe"), b"").unwrap();

        std::fs::write(mingw_git.join("mingw64").join("bin").join("git.exe"), b"").unwrap();
        std::fs::write(mingw_git.join("bin").join("bash.exe"), b"").unwrap();
        std::fs::write(mingw_git.join("usr").join("bin").join("bash.exe"), b"").unwrap();
        std::fs::write(mingw_git.join("usr").join("bin").join("cygpath.exe"), b"").unwrap();

        let shim_and_sibling = std::env::join_paths([&shims, &sibling_bin]).unwrap();
        assert_eq!(
            resolve_git_bash(None, Some(&shim_and_sibling), Some(empty.as_os_str()), Some(&win_root)),
            None
        );
        assert_eq!(
            resolve_git_bash(None, Some(&shim_and_sibling), Some(pf.as_os_str()), Some(&win_root)),
            Some(pf_git.join("bin").join("bash.exe"))
        );

        let with_mingw = std::env::join_paths([&shims, &mingw_git.join("mingw64").join("bin")]).unwrap();
        assert_eq!(
            resolve_git_bash(None, Some(&with_mingw), Some(pf.as_os_str()), Some(&win_root)),
            Some(mingw_git.join("bin").join("bash.exe"))
        );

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
