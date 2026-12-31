use std::collections::BTreeMap;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use super::{ProcessId, ProcessList, ProcessLookup, ProcessRoot, Termination};

#[cfg(target_os = "macos")]
pub fn parent_pid_checked(pid: u32) -> ProcessLookup<u32> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let read = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    if read == size {
        return ProcessLookup::Found(info.pbi_ppid);
    }
    if std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) {
        ProcessLookup::Denied
    } else {
        ProcessLookup::Missing
    }
}

#[cfg(target_os = "linux")]
pub fn parent_pid_checked(pid: u32) -> ProcessLookup<u32> {
    if pid == 0 {
        return ProcessLookup::Missing;
    }
    let stat = match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat,
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => return ProcessLookup::Denied,
        Err(_) => return ProcessLookup::Missing,
    };
    match stat
        .rfind(')')
        .and_then(|end| stat.get(end + 1..))
        .and_then(|rest| rest.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
    {
        Some(ppid) => ProcessLookup::Found(ppid),
        None => ProcessLookup::Missing,
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn parent_pid_checked(_pid: u32) -> ProcessLookup<u32> {
    ProcessLookup::Missing
}

#[cfg(target_os = "macos")]
pub fn process_exe_checked(pid: u32) -> ProcessLookup<PathBuf> {
    let mut buf = vec![0u8; 4096];
    let len = unsafe { libc::proc_pidpath(pid as libc::c_int, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if len > 0 {
        buf.truncate(len as usize);
        return ProcessLookup::Found(PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(buf)));
    }
    if std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) {
        ProcessLookup::Denied
    } else {
        ProcessLookup::Missing
    }
}

#[cfg(target_os = "linux")]
pub fn process_exe_checked(pid: u32) -> ProcessLookup<PathBuf> {
    match std::fs::read_link(format!("/proc/{pid}/exe")) {
        Ok(path) => ProcessLookup::Found(path),
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => ProcessLookup::Denied,
        Err(_) => ProcessLookup::Missing,
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn process_exe_checked(_pid: u32) -> ProcessLookup<PathBuf> {
    ProcessLookup::Missing
}

#[cfg(target_os = "macos")]
pub fn process_start(pid: u32) -> Option<u64> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let read = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    (read == size).then(|| info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
}

#[cfg(target_os = "linux")]
pub fn process_start(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.get(stat.rfind(')')? + 1..)?.split_whitespace().nth(19)?.parse().ok()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn process_start(_pid: u32) -> Option<u64> {
    None
}

#[cfg(target_os = "macos")]
pub async fn process_parents() -> Option<BTreeMap<u32, u32>> {
    const PROC_ALL_PIDS: u32 = 1;
    let bytes = unsafe { libc::proc_listpids(PROC_ALL_PIDS, 0, std::ptr::null_mut(), 0) };
    if bytes <= 0 {
        return None;
    }
    let capacity = (bytes as usize / std::mem::size_of::<libc::pid_t>()).saturating_add(64);
    let mut pids = vec![0 as libc::pid_t; capacity];
    let filled = unsafe {
        libc::proc_listpids(
            PROC_ALL_PIDS,
            0,
            pids.as_mut_ptr().cast(),
            (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int,
        )
    };
    if filled <= 0 {
        return None;
    }
    let count = (filled as usize) / std::mem::size_of::<libc::pid_t>();
    let mut map = BTreeMap::new();
    for &pid in &pids[..count] {
        if pid <= 0 {
            continue;
        }
        let pid = pid as u32;
        if let ProcessLookup::Found(ppid) = parent_pid_checked(pid) {
            map.insert(pid, ppid);
        }
    }
    Some(map)
}

#[cfg(not(target_os = "macos"))]
pub async fn process_parents() -> Option<BTreeMap<u32, u32>> {
    let output = tokio::process::Command::new("ps")
        .args(["-axo", "pid=,ppid="])
        .output()
        .await
        .ok()?;
    Some(
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| {
                let mut fields = line.split_whitespace();
                Some((fields.next()?.parse().ok()?, fields.next()?.parse().ok()?))
            })
            .collect(),
    )
}

pub const CLEANS_UP_WITHOUT_PROCESS_LIST: bool = true;

fn process_list(output: Output) -> ProcessList {
    ProcessList { complete: output.status.success(), text: String::from_utf8_lossy(&output.stdout).into_owned() }
}

pub async fn list_commands() -> Option<ProcessList> {
    let output = tokio::process::Command::new("ps").args(["-axo", "pid=,command="]).output().await.ok()?;
    Some(process_list(output))
}

async fn list_commands_with_age() -> Option<ProcessList> {
    let output = tokio::process::Command::new("ps").args(["-axo", "pid=,ppid=,etime=,command="]).output().await.ok()?;
    Some(process_list(output))
}

fn elapsed_secs(etime: &str) -> Option<u64> {
    let (days, rest) = match etime.split_once('-') {
        Some((days, rest)) => (days.parse::<u64>().ok()?, rest),
        None => (0, etime),
    };
    let mut secs = 0;
    for part in rest.split(':') {
        secs = secs * 60 + part.parse::<u64>().ok()?;
    }
    Some(days * 86_400 + secs)
}

pub async fn recent_descendants(root: &ProcessRoot, within: Duration, skip: &[&str]) -> Vec<ProcessRoot> {
    let Some(listing) = list_commands_with_age().await else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for line in listing.text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(pid), Some(parent), Some(etime)) = (fields.next(), fields.next(), fields.next()) else {
            continue;
        };
        let (Ok(pid), Ok(parent), Some(age)) = (pid.parse::<u32>(), parent.parse::<u32>(), elapsed_secs(etime)) else {
            continue;
        };
        rows.push((pid, parent, age, fields.collect::<Vec<_>>().join(" ")));
    }
    if !root.id.can_be_stopped() {
        return Vec::new();
    }
    let root_pid = root.id.pid;
    let mut tree = vec![root_pid];
    let mut index = 0;
    while index < tree.len() {
        let parent = tree[index];
        tree.extend(rows.iter().filter(|row| row.1 == parent).map(|row| row.0));
        index += 1;
    }
    let started = super::identify_processes(tree.iter().copied().filter(|pid| *pid != root_pid));
    let recent: Vec<u32> = rows
        .iter()
        .filter(|row| row.0 != root_pid && tree.contains(&row.0))
        .filter(|row| row.2 <= within.as_secs())
        .filter(|row| !skip.iter().any(|pattern| row.3.contains(pattern)))
        .map(|row| row.0)
        .collect();
    let tops: Vec<u32> = recent
        .iter()
        .copied()
        .filter(|pid| rows.iter().find(|row| row.0 == *pid).is_none_or(|row| !recent.contains(&row.1)))
        .collect();
    started
        .into_iter()
        .filter(|process| tops.contains(&process.pid))
        .map(ProcessRoot::from)
        .collect()
}

pub async fn list_commands_with_parent() -> Option<ProcessList> {
    let output = tokio::process::Command::new("ps").args(["axewwo", "pid=,ppid=,command="]).output().await.ok()?;
    Some(process_list(output))
}

pub fn list_commands_with_parent_blocking(with_env: bool) -> Option<ProcessList> {
    let flags = if with_env { "axewwo" } else { "axwwo" };
    let output = Command::new("/bin/ps").args([flags, "pid=,ppid=,command="]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    Some(process_list(output))
}

pub fn mentions(command: &str, dir: &str) -> bool {
    command.match_indices(dir).any(|(at, _)| {
        command[at + dir.len()..].chars().next().is_none_or(|next| next == '/' || next == '"' || next == '\'' || next.is_whitespace())
    })
}

pub fn port_listeners(port: u16) -> Vec<u32> {
    let lsof = ["/usr/sbin/lsof", "/usr/bin/lsof"].into_iter().find(|path| Path::new(path).is_file());
    let Some(lsof) = lsof else {
        return Vec::new();
    };
    let Ok(output) = Command::new(lsof).args(["-nP", "-t", &format!("-iTCP:{port}"), "-sTCP:LISTEN"]).stdin(Stdio::null()).stderr(Stdio::null()).output() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout).lines().filter_map(|line| line.trim().parse().ok()).collect()
}

pub fn is_process_alive(pid: u32) -> bool {
    pid > 0 && libc::pid_t::try_from(pid).is_ok_and(|p| unsafe { libc::kill(p, 0) == 0 })
}

#[cfg(target_os = "linux")]
pub fn physical_memory_bytes() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find(|l| l.starts_with("MemTotal:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

#[cfg(target_os = "macos")]
pub fn physical_memory_bytes() -> Option<u64> {
    let output = std::process::Command::new("/usr/sbin/sysctl")
        .args(["-n", "hw.memsize"])
        .output()
        .ok()?;
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn physical_memory_bytes() -> Option<u64> {
    None
}

pub(super) fn identify_child(_child: &tokio::process::Child, pid: u32) -> Option<ProcessRoot> {
    let started_at = process_start(pid)?;
    Some(ProcessId { pid, started_at: Some(started_at) }.into())
}

fn filter_targets(targets: &[ProcessId]) -> Vec<ProcessId> {
    let self_pid = std::process::id();
    let mut by_pid = BTreeMap::new();
    for target in targets {
        if target.pid > 1 && target.pid != self_pid && libc::pid_t::try_from(target.pid).is_ok() {
            by_pid.entry(target.pid).or_insert(target.started_at);
        }
    }
    by_pid
        .into_iter()
        .map(|(pid, started_at)| ProcessId { pid, started_at })
        .collect()
}

fn send_signal(pid: u32, signal: libc::c_int) {
    if let Ok(pid) = libc::pid_t::try_from(pid) {
        unsafe {
            libc::kill(pid, signal);
        }
    }
}

pub fn terminate_checked_blocking(targets: &[ProcessId], grace: Duration) -> Vec<u32> {
    let active = filter_targets(targets);
    if active.is_empty() {
        return Vec::new();
    }
    for &target in &active {
        if target.still_matches() {
            send_signal(target.pid, libc::SIGTERM);
        }
    }
    let deadline = Instant::now() + grace;
    while Instant::now() < deadline
        && active.iter().any(|&target| is_process_alive(target.pid) && target.still_matches())
    {
        std::thread::sleep(Duration::from_millis(100));
    }
    let stubborn: Vec<u32> = active
        .into_iter()
        .filter(|&target| is_process_alive(target.pid) && target.still_matches())
        .map(|target| target.pid)
        .collect();
    if stubborn.is_empty() {
        return Vec::new();
    }
    for &pid in &stubborn {
        send_signal(pid, libc::SIGKILL);
    }
    std::thread::sleep(Duration::from_millis(200));
    stubborn.into_iter().filter(|&pid| is_process_alive(pid)).collect()
}

pub async fn terminate_checked(targets: &[ProcessId], grace: Duration) -> Termination {
    let active = filter_targets(targets);
    if active.is_empty() {
        return Termination::default();
    }
    for &target in &active {
        if target.still_matches() {
            send_signal(target.pid, libc::SIGTERM);
        }
    }
    let deadline = tokio::time::Instant::now() + grace;
    while tokio::time::Instant::now() < deadline {
        if active.iter().all(|&target| !is_process_alive(target.pid) || !target.still_matches()) {
            return Termination::default();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let stubborn: Vec<u32> = active
        .into_iter()
        .filter(|&target| is_process_alive(target.pid) && target.still_matches())
        .map(|target| target.pid)
        .collect();
    for &pid in &stubborn {
        send_signal(pid, libc::SIGKILL);
    }
    Termination { forced: stubborn, still_running: Vec::new() }
}

pub struct ProcessTreeGuard {
    pgid: Option<libc::pid_t>,
}

impl ProcessTreeGuard {
    pub fn spawn_tokio(cmd: &mut tokio::process::Command) -> std::io::Result<(tokio::process::Child, Self)> {
        cmd.process_group(0);
        let child = cmd.spawn()?;
        let pgid = child
            .id()
            .and_then(|pid| libc::pid_t::try_from(pid).ok())
            .filter(|&pid| pid > 1);
        Ok((child, Self { pgid }))
    }

    pub fn spawn_std(cmd: &mut std::process::Command) -> std::io::Result<(std::process::Child, Self)> {
        cmd.process_group(0);
        let child = cmd.spawn()?;
        let pgid = libc::pid_t::try_from(child.id()).ok().filter(|&pid| pid > 1);
        Ok((child, Self { pgid }))
    }

    pub fn terminate_force(&self) {
        if let Some(pgid) = self.pgid {
            unsafe {
                libc::killpg(pgid, libc::SIGKILL);
            }
        }
    }

    pub fn release(self) {}
}

#[derive(Clone)]
pub struct ProcessJob;

impl ProcessJob {
    pub fn new() -> std::io::Result<Self> {
        Ok(Self)
    }

    pub fn spawn_tokio_nested(
        &self,
        _child_job: Option<&Self>,
        cmd: &mut tokio::process::Command,
    ) -> std::io::Result<tokio::process::Child> {
        cmd.spawn()
    }

    pub fn spawn_tree_guard_tokio(
        &self,
        cmd: &mut tokio::process::Command,
    ) -> std::io::Result<(tokio::process::Child, ProcessTreeGuard)> {
        ProcessTreeGuard::spawn_tokio(cmd)
    }

    pub fn spawn_hidden_tree_guard_tokio(
        &self,
        _child_job: Option<&Self>,
        cmd: &mut tokio::process::Command,
    ) -> std::io::Result<(tokio::process::Child, ProcessTreeGuard)> {
        ProcessTreeGuard::spawn_tokio(cmd)
    }

    pub fn contains_pid(&self, _pid: u32) -> bool {
        false
    }

    pub fn terminate(&self) {}
}

pub fn isolate_console_group(_cmd: &mut std::process::Command) {}

pub fn is_console_interrupt_exit(_exit_code: i32) -> bool {
    false
}
