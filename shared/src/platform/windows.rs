use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::SystemInformation::{ComputerNameDnsHostname, GetComputerNameExW};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount, GetProcessTimes};

fn encode_wide_null(value: &OsStr) -> Option<Vec<u16>> {
    let mut wide: Vec<u16> = value.encode_wide().collect();
    if wide.contains(&0) {
        return None;
    }
    wide.push(0);
    Some(wide)
}

pub fn disk_space(path: &Path) -> Option<(f64, f64)> {
    let target = if path.is_file() {
        match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        }
    } else {
        path
    };
    let wide = encode_wide_null(target.as_os_str())?;
    let mut free_available: u64 = 0;
    let mut total_bytes: u64 = 0;
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free_available, &mut total_bytes, std::ptr::null_mut()) };
    (ok != 0).then_some((free_available as f64, total_bytes as f64))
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

pub fn login_shell() -> String {
    if let Some(paths) = std::env::var_os("PATH") {
        if let Some(pwsh) = std::env::split_paths(&paths).map(|dir| dir.join("pwsh.exe")).find(|path| path.is_file()) {
            return pwsh.to_string_lossy().into_owned();
        }
    }
    let system_root = std::env::var_os("SystemRoot")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let powershell = system_root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    if powershell.is_file() {
        return powershell.to_string_lossy().into_owned();
    }
    if let Some(comspec) = std::env::var_os("COMSPEC").filter(|value| !value.is_empty()).map(PathBuf::from) {
        if comspec.is_file() {
            return comspec.to_string_lossy().into_owned();
        }
    }
    r"C:\Windows\System32\cmd.exe".to_string()
}

pub fn account_shell() -> Option<String> {
    None
}

pub fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}
