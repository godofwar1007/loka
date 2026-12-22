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
    let system_root = system_root
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let powershell = system_root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    if powershell.is_file() {
        return powershell.to_string_lossy().into_owned();
    }
    if let Some(comspec) = comspec
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_file())
    {
        return comspec.to_string_lossy().into_owned();
    }
    system_root.join(r"System32\cmd.exe").to_string_lossy().into_owned()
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

pub fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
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
    fn resolve_login_shell_rejects_relative_paths_and_follows_fallback_order() {
        let root = std::env::temp_dir().join(format!("loka-shell-{}", Uuid::new_v4().simple()));
        let planted_dir = root.join("planted");
        let planted_pwsh = planted_dir.join("pwsh.exe");
        let win_with_ps = root.join("win-with-ps");
        let fake_ps = win_with_ps.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let win_without_ps = root.join("win-without-ps");
        let custom_comspec = root.join("custom-cmd.exe");

        std::fs::create_dir_all(&planted_dir).unwrap();
        std::fs::write(&planted_pwsh, b"").unwrap();
        std::fs::create_dir_all(fake_ps.parent().unwrap()).unwrap();
        std::fs::write(&fake_ps, b"").unwrap();
        std::fs::create_dir_all(&win_without_ps).unwrap();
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
            Some(win_without_ps.as_os_str()),
            Some(custom_comspec.as_os_str()),
        );
        assert_eq!(chosen_comspec, custom_comspec.to_string_lossy());

        let relative_comspec = relative_path_from(&cwd, &custom_comspec).unwrap_or_else(|| PathBuf::from(r"relative\cmd.exe"));
        let chosen_cmd_ignoring_relative_comspec = resolve_login_shell(
            None,
            Some(win_without_ps.as_os_str()),
            Some(relative_comspec.as_os_str()),
        );
        assert_eq!(chosen_cmd_ignoring_relative_comspec, win_without_ps.join(r"System32\cmd.exe").to_string_lossy());

        let chosen_cmd = resolve_login_shell(None, Some(win_without_ps.as_os_str()), None);
        assert_eq!(chosen_cmd, win_without_ps.join(r"System32\cmd.exe").to_string_lossy());

        let chosen_ignoring_relative_sysroot = resolve_login_shell(None, Some(OsStr::new(r"relative\Windows")), None);
        assert!(chosen_ignoring_relative_sysroot.starts_with(r"C:\Windows\System32\"), "{chosen_ignoring_relative_sysroot}");

        std::fs::remove_dir_all(&root).unwrap();
    }
}
