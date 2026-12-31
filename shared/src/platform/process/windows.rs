mod listing;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_FILES, FILETIME, HANDLE, INVALID_HANDLE_VALUE, NTSTATUS,
    WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
    CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_SUSPENDED, GetProcessId, GetProcessTimes, INFINITE, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, QueryFullProcessImageNameW,
    TerminateProcess, WaitForSingleObject,
};

use super::{ProcessId, ProcessLookup, ProcessRoot, Termination};

pub use listing::{CLEANS_UP_WITHOUT_PROCESS_LIST, list_commands, mentions, recent_descendants};

const EXITED_PARENT_DEPTH: usize = 64;
const STATUS_CONTROL_C_EXIT: i32 = 0xC000_013Au32 as i32;

pub async fn list_commands_with_parent() -> Option<super::ProcessList> {
    None
}

pub fn list_commands_with_parent_blocking(_with_env: bool) -> Option<super::ProcessList> {
    None
}

pub fn port_listeners(_port: u16) -> Vec<u32> {
    Vec::new()
}

pub fn isolate_console_group(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;

    cmd.creation_flags(CREATE_NEW_PROCESS_GROUP);
}

pub fn is_console_interrupt_exit(exit_code: i32) -> bool {
    exit_code == STATUS_CONTROL_C_EXIT
}

#[repr(C)]
struct ProcessBasicInformation {
    exit_status: NTSTATUS,
    peb_base_address: *mut core::ffi::c_void,
    affinity_mask: usize,
    base_priority: i32,
    unique_process_id: usize,
    inherited_from_unique_process_id: usize,
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQueryInformationProcess(
        process_handle: HANDLE,
        process_information_class: u32,
        process_information: *mut core::ffi::c_void,
        process_information_length: u32,
        return_length: *mut u32,
    ) -> NTSTATUS;
    fn NtResumeProcess(process_handle: HANDLE) -> NTSTATUS;
}

struct WinHandle(HANDLE);

impl WinHandle {
    fn into_owned_handle(self) -> OwnedHandle {
        let raw = self.0;
        std::mem::forget(self);
        unsafe { OwnedHandle::from_raw_handle(raw as _) }
    }
}

impl Drop for WinHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

struct JobHandle(HANDLE);

unsafe impl Send for JobHandle {}
unsafe impl Sync for JobHandle {}

impl Drop for JobHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

fn classify_open_process_error<T>(raw_error: Option<i32>) -> ProcessLookup<T> {
    if raw_error == Some(ERROR_ACCESS_DENIED as i32) {
        ProcessLookup::Denied
    } else {
        ProcessLookup::Missing
    }
}

fn open_process_checked(pid: u32, access: u32) -> ProcessLookup<WinHandle> {
    if pid == 0 {
        return ProcessLookup::Missing;
    }
    let raw = unsafe { OpenProcess(access | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return classify_open_process_error(std::io::Error::last_os_error().raw_os_error());
    }
    let handle = WinHandle(raw);
    if unsafe { GetProcessId(handle.0) } != pid {
        return ProcessLookup::Missing;
    }
    ProcessLookup::Found(handle)
}

fn recorded_parent(handle: HANDLE) -> Option<u32> {
    let mut info: ProcessBasicInformation = unsafe { std::mem::zeroed() };
    let status = unsafe {
        NtQueryInformationProcess(
            handle,
            0,
            (&mut info as *mut ProcessBasicInformation).cast(),
            std::mem::size_of::<ProcessBasicInformation>() as u32,
            std::ptr::null_mut(),
        )
    };
    if status < 0 {
        return None;
    }
    u32::try_from(info.inherited_from_unique_process_id).ok()
}

fn verified_parent(
    ppid: u32,
    child_start: Option<u64>,
    parent_start: impl FnOnce(u32) -> ProcessLookup<Option<u64>>,
) -> ProcessLookup<u32> {
    if ppid == 0 {
        return ProcessLookup::Found(0);
    }
    match (child_start, parent_start(ppid)) {
        (_, ProcessLookup::Denied) => ProcessLookup::Denied,
        (Some(child), ProcessLookup::Found(Some(parent))) if parent <= child => ProcessLookup::Found(ppid),
        _ => ProcessLookup::Missing,
    }
}

fn process_start_checked(pid: u32) -> ProcessLookup<Option<u64>> {
    match open_process_checked(pid, PROCESS_QUERY_LIMITED_INFORMATION) {
        ProcessLookup::Found(handle) => ProcessLookup::Found(process_start_from_handle(handle.0)),
        ProcessLookup::Denied => ProcessLookup::Denied,
        ProcessLookup::Missing => ProcessLookup::Missing,
    }
}

pub fn parent_pid_checked(pid: u32) -> ProcessLookup<u32> {
    let handle = match open_process_checked(pid, PROCESS_QUERY_LIMITED_INFORMATION) {
        ProcessLookup::Found(handle) => handle,
        ProcessLookup::Denied => return ProcessLookup::Denied,
        ProcessLookup::Missing => return ProcessLookup::Missing,
    };
    match recorded_parent(handle.0) {
        Some(ppid) => verified_parent(ppid, process_start_from_handle(handle.0), process_start_checked),
        None => ProcessLookup::Missing,
    }
}

pub fn process_exe_checked(pid: u32) -> ProcessLookup<PathBuf> {
    let handle = match open_process_checked(pid, PROCESS_QUERY_LIMITED_INFORMATION) {
        ProcessLookup::Found(handle) => handle,
        ProcessLookup::Denied => return ProcessLookup::Denied,
        ProcessLookup::Missing => return ProcessLookup::Missing,
    };
    let mut capacity: usize = 1024;
    while capacity <= 32_768 {
        let mut buf = vec![0u16; capacity];
        let mut len = capacity as u32;
        let ok = unsafe { QueryFullProcessImageNameW(handle.0, 0, buf.as_mut_ptr(), &mut len) };
        if ok != 0 {
            let written = (len as usize).min(buf.len());
            return ProcessLookup::Found(PathBuf::from(OsString::from_wide(&buf[..written])));
        }
        let err = std::io::Error::last_os_error().raw_os_error();
        if err == Some(ERROR_INSUFFICIENT_BUFFER as i32) {
            capacity *= 2;
            continue;
        }
        if err == Some(ERROR_ACCESS_DENIED as i32) {
            return ProcessLookup::Denied;
        }
        return ProcessLookup::Missing;
    }
    ProcessLookup::Missing
}

fn filetime_ticks(time: FILETIME) -> u64 {
    ((time.dwHighDateTime as u64) << 32) | (time.dwLowDateTime as u64)
}

fn process_times_from_handle(handle: HANDLE) -> Option<(u64, Option<u64>)> {
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let mut created = zero;
    let mut exited = zero;
    let mut kernel = zero;
    let mut user = zero;
    let ok = unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) };
    if ok == 0 {
        return None;
    }
    let started = filetime_ticks(created);
    if started == 0 {
        return None;
    }
    let exited_ticks = filetime_ticks(exited);
    Some((started, (exited_ticks > 0).then_some(exited_ticks)))
}

fn process_start_from_handle(handle: HANDLE) -> Option<u64> {
    process_times_from_handle(handle).map(|(started, _)| started)
}

pub fn process_start(pid: u32) -> Option<u64> {
    match process_start_checked(pid) {
        ProcessLookup::Found(started) => started,
        ProcessLookup::Denied | ProcessLookup::Missing => None,
    }
}

pub(super) fn process_start_to_stop(pid: u32) -> Option<u64> {
    let start = process_start_checked(pid);
    if start == ProcessLookup::Denied {
        tracing::warn!(pid, "Could not open a process, so it was not stopped");
    }
    match start {
        ProcessLookup::Found(started) => started,
        ProcessLookup::Denied | ProcessLookup::Missing => None,
    }
}

pub(super) fn identify_child(child: &tokio::process::Child, pid: u32) -> Option<ProcessRoot> {
    let raw = child.raw_handle()?;
    let handle = unsafe { BorrowedHandle::borrow_raw(raw) }.try_clone_to_owned().ok()?;
    let started_at = process_start_from_handle(handle.as_raw_handle() as HANDLE)?;
    Some(ProcessRoot { id: ProcessId { pid, started_at: Some(started_at) }, _handle: Some(Arc::new(handle)) })
}

pub(super) fn pin_process_root(id: ProcessId) -> Option<ProcessRoot> {
    let expected = id.started_at?;
    let ProcessLookup::Found(handle) = open_process_checked(id.pid, PROCESS_QUERY_LIMITED_INFORMATION) else {
        return None;
    };
    let started = process_start_from_handle(handle.0)?;
    (started == expected).then(|| ProcessRoot {
        id,
        _handle: Some(Arc::new(handle.into_owned_handle())),
    })
}

fn pin_root_for_scan(root: &ProcessRoot, held: &mut Vec<WinHandle>) -> Option<(ProcessId, Option<u64>)> {
    let expected = root.id.started_at?;
    if let Some(handle) = root._handle.as_ref() {
        let (started, exited_at) = process_times_from_handle(handle.as_raw_handle() as HANDLE)?;
        return (started == expected).then_some((root.id, exited_at));
    }
    match open_process_checked(root.id.pid, PROCESS_QUERY_LIMITED_INFORMATION) {
        ProcessLookup::Found(handle) => {
            let (started, exited_at) = process_times_from_handle(handle.0)?;
            if started != expected {
                return None;
            }
            held.push(handle);
            Some((root.id, exited_at))
        }
        ProcessLookup::Denied => {
            tracing::warn!(pid = root.id.pid, "Could not open a process, so it was not stopped");
            None
        }
        ProcessLookup::Missing => None,
    }
}

fn verify_parent_life_window(
    child_start: Option<u64>,
    parent_start: Option<u64>,
    parent_exit: Option<u64>,
) -> bool {
    match (child_start, parent_start) {
        (Some(child), Some(parent)) => parent <= child && parent_exit.is_none_or(|exit| child <= exit),
        _ => false,
    }
}

fn snapshot_parents() -> Option<BTreeMap<u32, u32>> {
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return None;
    }
    let snapshot = WinHandle(raw);
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    if unsafe { Process32FirstW(snapshot.0, &mut entry) } == 0 {
        return None;
    }
    let mut map = BTreeMap::new();
    loop {
        if entry.th32ProcessID > 0 {
            map.insert(entry.th32ProcessID, entry.th32ParentProcessID);
        }
        if unsafe { Process32NextW(snapshot.0, &mut entry) } == 0 {
            break;
        }
    }
    whole_snapshot(map, std::io::Error::last_os_error().raw_os_error())
}

fn whole_snapshot(parents: BTreeMap<u32, u32>, stopped_by: Option<i32>) -> Option<BTreeMap<u32, u32>> {
    (stopped_by == Some(ERROR_NO_MORE_FILES as i32)).then_some(parents)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ObservedLink {
    id: ProcessId,
    exited_at: Option<u64>,
    parent: u32,
}

fn observe_process_held(pid: u32) -> Option<(ObservedLink, WinHandle)> {
    let ProcessLookup::Found(handle) = open_process_checked(pid, PROCESS_QUERY_LIMITED_INFORMATION) else {
        return None;
    };
    let (started_at, exited_at) = process_times_from_handle(handle.0)?;
    let parent = recorded_parent(handle.0)?;
    Some((ObservedLink { id: ProcessId { pid, started_at: Some(started_at) }, exited_at, parent }, handle))
}

fn add_exited_links(
    links: &mut BTreeMap<u32, ObservedLink>,
    mut observe: impl FnMut(u32) -> Option<ObservedLink>,
) {
    let mut looked_up = BTreeSet::new();
    let mut missing: BTreeSet<u32> = links.values().map(|link| link.parent).collect();
    for _ in 0..EXITED_PARENT_DEPTH {
        let mut next = BTreeSet::new();
        for pid in missing {
            if pid == 0 || links.contains_key(&pid) || !looked_up.insert(pid) {
                continue;
            }
            if let Some(link) = observe(pid) {
                let parent = link.parent;
                links.insert(pid, link);
                next.insert(parent);
            }
        }
        if next.is_empty() {
            break;
        }
        missing = next;
    }
}

fn observe_all_links_held(held: &mut Vec<WinHandle>) -> Option<BTreeMap<u32, ObservedLink>> {
    let snapshot = snapshot_parents()?;
    let mut links = BTreeMap::new();
    for pid in snapshot.into_keys() {
        if let Some((link, handle)) = observe_process_held(pid) {
            held.push(handle);
            links.insert(pid, link);
        }
    }
    add_exited_links(&mut links, |pid| {
        let (link, handle) = observe_process_held(pid)?;
        held.push(handle);
        Some(link)
    });
    Some(links)
}

fn observe_all_links() -> Option<BTreeMap<u32, ObservedLink>> {
    let mut held = Vec::new();
    observe_all_links_held(&mut held)
}

fn parents_from_links(links: &BTreeMap<u32, ObservedLink>) -> BTreeMap<u32, u32> {
    let mut parents = BTreeMap::new();
    for (&pid, link) in links {
        if link.parent == 0 {
            parents.insert(pid, 0);
            continue;
        }
        let parent = links.get(&link.parent);
        let parent_start = parent.and_then(|parent| parent.id.started_at);
        let parent_exit = parent.and_then(|parent| parent.exited_at);
        if verify_parent_life_window(link.id.started_at, parent_start, parent_exit) {
            parents.insert(pid, link.parent);
        } else {
            parents.insert(pid, 0);
        }
    }
    parents
}

fn select_verified_descendants(
    roots: &[(ProcessId, Option<u64>)],
    observed: &BTreeMap<u32, ObservedLink>,
) -> Vec<ProcessId> {
    let mut found: Vec<ProcessId> = Vec::new();
    let mut visited: BTreeSet<u32> = BTreeSet::new();
    let mut queue: Vec<(u32, u64, Option<u64>)> = Vec::new();
    for &(root_id, root_exit) in roots {
        let Some(root_start) = root_id.started_at else {
            continue;
        };
        let effective_exit = match observed.get(&root_id.pid) {
            Some(obs) if obs.id.started_at != Some(root_start) => continue,
            Some(obs) => root_exit.or(obs.exited_at),
            None => root_exit,
        };
        if visited.insert(root_id.pid) {
            found.push(root_id);
            queue.push((root_id.pid, root_start, effective_exit));
        }
    }
    let mut children: BTreeMap<u32, Vec<ObservedLink>> = BTreeMap::new();
    for &link in observed.values() {
        children.entry(link.parent).or_default().push(link);
    }
    while let Some((parent_pid, parent_start, parent_exit)) = queue.pop() {
        for link in children.get(&parent_pid).into_iter().flatten() {
            let Some(child_start) = link.id.started_at else {
                continue;
            };
            if link.parent != parent_pid
                || !verify_parent_life_window(Some(child_start), Some(parent_start), parent_exit)
            {
                continue;
            }
            if visited.insert(link.id.pid) {
                found.push(link.id);
                queue.push((link.id.pid, child_start, link.exited_at));
            }
        }
    }
    found
}

fn process_parents_blocking() -> Option<BTreeMap<u32, u32>> {
    let links = observe_all_links()?;
    Some(parents_from_links(&links))
}

pub async fn process_parents() -> Option<BTreeMap<u32, u32>> {
    tokio::task::spawn_blocking(process_parents_blocking).await.ok().flatten()
}

pub async fn process_trees(roots: &[ProcessRoot]) -> Vec<ProcessId> {
    let owned_roots = roots.to_vec();
    tokio::task::spawn_blocking(move || {
        let mut held = Vec::new();
        let verified_roots: Vec<(ProcessId, Option<u64>)> = owned_roots
            .iter()
            .filter_map(|root| pin_root_for_scan(root, &mut held))
            .collect();
        if verified_roots.is_empty() {
            return Vec::new();
        }
        let Some(observed) = observe_all_links_held(&mut held) else {
            return verified_roots.into_iter().map(|(id, _)| id).collect();
        };
        select_verified_descendants(&verified_roots, &observed)
    })
    .await
    .unwrap_or_default()
}

fn alive_from_wait(wait: ProcessLookup<u32>) -> bool {
    match wait {
        ProcessLookup::Found(status) => status == WAIT_TIMEOUT,
        ProcessLookup::Denied => true,
        ProcessLookup::Missing => false,
    }
}

pub fn is_process_alive(pid: u32) -> bool {
    alive_from_wait(match open_process_checked(pid, PROCESS_SYNCHRONIZE) {
        ProcessLookup::Found(handle) => ProcessLookup::Found(unsafe { WaitForSingleObject(handle.0, 0) }),
        ProcessLookup::Denied => ProcessLookup::Denied,
        ProcessLookup::Missing => ProcessLookup::Missing,
    })
}

pub fn physical_memory_bytes() -> Option<u64> {
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0 && status.ullTotalPhys > 0).then_some(status.ullTotalPhys)
}

fn is_protected_pid(pid: u32, self_pid: u32) -> bool {
    matches!(pid, 0 | 1 | 4) || pid == self_pid
}

fn unique_targets(targets: &[ProcessId]) -> BTreeMap<u32, u64> {
    let self_pid = std::process::id();
    let mut by_pid = BTreeMap::new();
    for target in targets.iter().filter(|target| !is_protected_pid(target.pid, self_pid)) {
        if let Some(started_at) = target.started_at {
            by_pid.entry(target.pid).or_insert(started_at);
        }
    }
    by_pid
}

fn open_verified_kill_handles(targets: &[ProcessId]) -> (Vec<(u32, WinHandle)>, Vec<u32>) {
    let mut verified = Vec::new();
    let mut refused = Vec::new();
    for (pid, started_at) in unique_targets(targets) {
        let handle = match open_process_checked(pid, PROCESS_TERMINATE | PROCESS_SYNCHRONIZE) {
            ProcessLookup::Found(handle) => handle,
            ProcessLookup::Denied => {
                let still_there = match process_start_checked(pid) {
                    ProcessLookup::Found(Some(current)) => current == started_at,
                    ProcessLookup::Found(None) | ProcessLookup::Denied => true,
                    ProcessLookup::Missing => false,
                };
                if still_there {
                    refused.push(pid);
                }
                continue;
            }
            ProcessLookup::Missing => continue,
        };
        if process_start_from_handle(handle.0) != Some(started_at) {
            continue;
        }
        if unsafe { WaitForSingleObject(handle.0, 0) } != WAIT_TIMEOUT {
            continue;
        }
        verified.push((pid, handle));
    }
    (verified, refused)
}

const LEAST_GRACE: Duration = Duration::from_millis(200);

fn ended_before(handle: &WinHandle, deadline: Instant) -> bool {
    let left = deadline.saturating_duration_since(Instant::now()).as_millis();
    let left = u32::try_from(left).unwrap_or(INFINITE).min(INFINITE - 1);
    unsafe { WaitForSingleObject(handle.0, left) != WAIT_TIMEOUT }
}

fn terminate_now(targets: &[ProcessId], grace: Duration) -> Termination {
    let (handles, mut still_running) = open_verified_kill_handles(targets);
    for (_, handle) in &handles {
        unsafe {
            TerminateProcess(handle.0, 1);
        }
    }
    let deadline = Instant::now() + grace.max(LEAST_GRACE);
    let mut forced = Vec::with_capacity(handles.len());
    for (pid, handle) in handles {
        if ended_before(&handle, deadline) {
            forced.push(pid);
        } else {
            still_running.push(pid);
        }
    }
    Termination { forced, still_running }
}

pub fn terminate_checked_blocking(targets: &[ProcessId], grace: Duration) -> Vec<u32> {
    terminate_now(targets, grace).still_running
}

pub async fn terminate_checked(targets: &[ProcessId], grace: Duration) -> Termination {
    let owned = targets.to_vec();
    let ended = tokio::task::spawn_blocking(move || terminate_now(&owned, grace)).await.unwrap_or_default();
    for pid in &ended.still_running {
        tracing::warn!(pid, "Could not stop a process, so it is still running");
    }
    ended
}

pub struct ProcessTreeGuard {
    job: JobHandle,
}

fn set_job_limits(job: &JobHandle, flags: JOB_OBJECT_LIMIT) -> std::io::Result<()> {
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = flags;
    let ok = unsafe {
        SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn create_kill_on_close_job() -> std::io::Result<JobHandle> {
    let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if raw.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let job = JobHandle(raw);
    set_job_limits(&job, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)?;
    Ok(job)
}

fn assign_jobs_and_resume(proc_handle: HANDLE, jobs: &[&JobHandle]) -> std::io::Result<()> {
    for job in jobs {
        let assigned = unsafe { AssignProcessToJobObject(job.0, proc_handle) };
        if assigned == 0 {
            let err = std::io::Error::last_os_error();
            return Err(std::io::Error::new(
                err.kind(),
                format!("could not assign process to its Windows job: {err}"),
            ));
        }
    }
    let status = unsafe { NtResumeProcess(proc_handle) };
    if status < 0 {
        return Err(std::io::Error::other(format!(
            "could not resume process in its Windows job: NtResumeProcess status 0x{:08x}",
            status as u32
        )));
    }
    Ok(())
}

fn spawn_into_jobs(
    cmd: &mut tokio::process::Command,
    jobs: &[&JobHandle],
) -> std::io::Result<tokio::process::Child> {
    let mut child = spawn_suspended(cmd)?;
    let proc_handle = child
        .raw_handle()
        .ok_or_else(|| std::io::Error::other("spawned child has no raw handle"))? as HANDLE;
    match assign_jobs_and_resume(proc_handle, jobs) {
        Ok(()) => Ok(child),
        Err(err) => {
            unsafe {
                TerminateProcess(proc_handle, 1);
            }
            let _ = child.start_kill();
            Err(err)
        }
    }
}

fn attach_and_resume(proc_handle: HANDLE) -> std::io::Result<ProcessTreeGuard> {
    let job = create_kill_on_close_job()?;
    assign_jobs_and_resume(proc_handle, &[&job])?;
    Ok(ProcessTreeGuard { job })
}

fn job_contains_pid(job: &JobHandle, pid: u32) -> bool {
    let ProcessLookup::Found(handle) = open_process_checked(pid, PROCESS_QUERY_LIMITED_INFORMATION) else {
        return false;
    };
    let mut inside: i32 = 0;
    let ok = unsafe { IsProcessInJob(handle.0, job.0, &mut inside) };
    ok != 0 && inside != 0
}

#[derive(Clone)]
pub struct ProcessJob {
    job: Arc<JobHandle>,
}

impl ProcessJob {
    pub fn new() -> std::io::Result<Self> {
        Ok(Self { job: Arc::new(create_kill_on_close_job()?) })
    }

    pub fn spawn_tokio_nested(
        &self,
        child_job: Option<&Self>,
        cmd: &mut tokio::process::Command,
    ) -> std::io::Result<tokio::process::Child> {
        match child_job {
            Some(child) => spawn_into_jobs(cmd, &[&self.job, &child.job]),
            None => spawn_into_jobs(cmd, &[&self.job]),
        }
    }

    pub fn spawn_tree_guard_tokio(
        &self,
        cmd: &mut tokio::process::Command,
    ) -> std::io::Result<(tokio::process::Child, ProcessTreeGuard)> {
        let guard_job = create_kill_on_close_job()?;
        let child = spawn_into_jobs(cmd, &[&self.job, &guard_job])?;
        Ok((child, ProcessTreeGuard { job: guard_job }))
    }

    pub fn contains_pid(&self, pid: u32) -> bool {
        job_contains_pid(&self.job, pid)
    }

    pub fn terminate(&self) {
        unsafe {
            TerminateJobObject(self.job.0, 1);
        }
    }
}

fn spawn_suspended(cmd: &mut tokio::process::Command) -> std::io::Result<tokio::process::Child> {
    cmd.creation_flags(CREATE_SUSPENDED | CREATE_NEW_PROCESS_GROUP).spawn()
}

fn spawn_suspended_std_with_flags(
    cmd: &mut std::process::Command,
    extra_flags: u32,
) -> std::io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;

    cmd.creation_flags(CREATE_SUSPENDED | extra_flags).spawn()
}

#[cfg(test)]
fn spawn_suspended_std(cmd: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    spawn_suspended_std_with_flags(cmd, CREATE_NEW_PROCESS_GROUP)
}

impl ProcessTreeGuard {
    pub fn spawn_tokio(cmd: &mut tokio::process::Command) -> std::io::Result<(tokio::process::Child, Self)> {
        let mut child = spawn_suspended(cmd)?;
        let proc_handle = child
            .raw_handle()
            .ok_or_else(|| std::io::Error::other("spawned child has no raw handle"))? as HANDLE;
        match attach_and_resume(proc_handle) {
            Ok(guard) => Ok((child, guard)),
            Err(err) => {
                unsafe {
                    TerminateProcess(proc_handle, 1);
                }
                let _ = child.start_kill();
                Err(err)
            }
        }
    }

    fn spawn_std_with_flags(
        cmd: &mut std::process::Command,
        extra_flags: u32,
    ) -> std::io::Result<(std::process::Child, Self)> {
        let mut child = spawn_suspended_std_with_flags(cmd, extra_flags)?;
        let proc_handle = child.as_raw_handle() as HANDLE;
        match attach_and_resume(proc_handle) {
            Ok(guard) => Ok((child, guard)),
            Err(err) => {
                unsafe {
                    TerminateProcess(proc_handle, 1);
                }
                let _ = child.wait();
                Err(err)
            }
        }
    }

    pub fn spawn_std(cmd: &mut std::process::Command) -> std::io::Result<(std::process::Child, Self)> {
        Self::spawn_std_with_flags(cmd, CREATE_NEW_PROCESS_GROUP)
    }

    pub fn spawn_std_hidden(cmd: &mut std::process::Command) -> std::io::Result<(std::process::Child, Self)> {
        Self::spawn_std_with_flags(cmd, CREATE_NO_WINDOW)
    }

    pub fn contains_pid(&self, pid: u32) -> bool {
        job_contains_pid(&self.job, pid)
    }

    pub fn terminate_force(&self) {
        unsafe {
            TerminateJobObject(self.job.0, 1);
        }
    }

    pub fn release(self) {
        if let Err(error) = set_job_limits(&self.job, 0) {
            tracing::warn!(%error, "Could not release a finished process tree, so what it left running stops now");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::process::Stdio;
    use std::sync::mpsc;
    use uuid::Uuid;

    struct KillPidOnDrop(u32, Option<u64>);

    impl Drop for KillPidOnDrop {
        fn drop(&mut self) {
            let _ = terminate_checked_blocking(&[ProcessId { pid: self.0, started_at: self.1 }], Duration::ZERO);
        }
    }

    fn leave_a_running_child() -> std::process::Command {
        let mut command = std::process::Command::new("cmd.exe");
        command
            .args(["/C", "start", "/B", "ping.exe", "-n", "30", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    fn exited_parent_with_running_child() -> (std::process::Child, KillPidOnDrop) {
        let mut parent = leave_a_running_child().spawn().unwrap();
        assert!(parent.wait().unwrap().success());
        let running = running_child_of(parent.id());
        (parent, running)
    }

    fn running_child_of(parent: u32) -> KillPidOnDrop {
        let running = process_parents_blocking()
            .unwrap()
            .into_iter()
            .filter(|(_, ppid)| *ppid == parent)
            .map(|(pid, _)| pid)
            .find(|pid| matches!(process_exe_checked(*pid), ProcessLookup::Found(exe) if exe.file_name().is_some_and(|name| name.eq_ignore_ascii_case("ping.exe"))))
            .expect("ping started by the exited cmd");
        KillPidOnDrop(running, process_start(running))
    }

    fn wait_for_pid_file(path: &Path) -> u32 {
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if let Ok(text) = std::fs::read_to_string(path) {
                if let Ok(pid) = text.trim().parse::<u32>() {
                    if pid > 0 {
                        return pid;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("grandchild PID file did not populate in time: {}", path.display());
    }

    fn wait_until_dead(pid: u32) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if !is_process_alive(pid) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        !is_process_alive(pid)
    }

    fn spawn_immediate_grandchild(pid_file: &Path) -> (tokio::process::Child, ProcessTreeGuard) {
        let mut cmd = tokio::process::Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "$p = Start-Process ping.exe -ArgumentList '-n','30','127.0.0.1' -PassThru -WindowStyle Hidden; [IO.File]::WriteAllText($env:LOKA_GRANDCHILD_PID_FILE, [string]$p.Id); Start-Sleep -Seconds 30",
        ])
        .env("LOKA_GRANDCHILD_PID_FILE", pid_file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        ProcessTreeGuard::spawn_tokio(&mut cmd).unwrap()
    }

    #[test]
    fn parent_pid_checked_median_lookup_is_sub_5ms() {
        let me = std::process::id();
        for _ in 0..5 {
            assert!(matches!(parent_pid_checked(me), ProcessLookup::Found(_)));
        }
        let mut samples = Vec::with_capacity(500);
        for _ in 0..500 {
            let started = Instant::now();
            let result = parent_pid_checked(me);
            samples.push(started.elapsed());
            assert!(matches!(result, ProcessLookup::Found(_)));
        }
        samples.sort_unstable();
        let median = samples[samples.len() / 2];
        eprintln!("parent_pid_checked median over 500 calls: {median:?}");
        assert!(median < Duration::from_millis(5), "expected fast per-PID lookup, got median {median:?}");
    }

    #[test]
    fn a_snapshot_that_stops_early_counts_as_no_list() {
        let parents = BTreeMap::from([(20, 10)]);
        assert_eq!(whole_snapshot(parents.clone(), Some(ERROR_NO_MORE_FILES as i32)), Some(parents.clone()));
        assert_eq!(whole_snapshot(parents.clone(), Some(ERROR_ACCESS_DENIED as i32)), None);
        assert_eq!(whole_snapshot(parents, None), None);
    }

    #[test]
    fn parents_from_links_drops_recycled_parents_and_unknown_parents() {
        let link = |pid, started, parent| {
            (pid, ObservedLink { id: ProcessId { pid, started_at: Some(started) }, exited_at: None, parent })
        };
        let links = BTreeMap::from([
            link(10, 100, 0),
            link(20, 200, 10),
            link(30, 300, 20),
            link(40, 150, 20),
            link(50, 500, 99),
            link(99, 600, 0),
            link(60, 700, 777),
        ]);
        let filtered = parents_from_links(&links);
        assert_eq!(filtered.get(&10), Some(&0));
        assert_eq!(filtered.get(&20), Some(&10));
        assert_eq!(filtered.get(&30), Some(&20));
        assert_eq!(filtered.get(&40), Some(&0));
        assert_eq!(filtered.get(&50), Some(&0));
        assert_eq!(filtered.get(&60), Some(&0));
    }

    #[test]
    fn exited_links_are_looked_up_once_each_and_to_a_limited_depth() {
        let mk = |pid, parent| ObservedLink { id: ProcessId { pid, started_at: Some(100) }, exited_at: None, parent };
        let exited = BTreeMap::from([(100, mk(100, 200)), (200, mk(200, 10)), (300, mk(300, 400))]);
        let mut calls: BTreeMap<u32, usize> = BTreeMap::new();
        let mut links = BTreeMap::from([
            (10, mk(10, 0)),
            (20, mk(20, 100)),
            (30, mk(30, 100)),
            (40, mk(40, 300)),
            (50, mk(50, 10)),
        ]);
        add_exited_links(&mut links, |pid| {
            *calls.entry(pid).or_default() += 1;
            exited.get(&pid).copied()
        });
        assert!(links.contains_key(&100) && links.contains_key(&200) && links.contains_key(&300));
        assert_eq!(calls, BTreeMap::from([(100, 1), (200, 1), (300, 1), (400, 1)]));

        let mut endless = BTreeMap::from([(1, mk(1, 2))]);
        add_exited_links(&mut endless, |pid| Some(mk(pid, pid + 1)));
        assert_eq!(endless.len(), 1 + EXITED_PARENT_DEPTH);
    }

    #[tokio::test]
    async fn a_running_grandchild_behind_an_exited_parent_is_found_and_killed() {
        let (parent, running) = exited_parent_with_running_child();
        assert!(!is_process_alive(parent.id()));
        let expected = ProcessId { pid: running.0, started_at: running.1 };
        let me = std::process::id();
        let root = ProcessId { pid: me, started_at: process_start(me) };
        let trees = crate::platform::process::process_trees(&[root.into()]).await;
        let found: Vec<ProcessId> = trees.into_iter().filter(|process| *process == expected).collect();
        assert_eq!(found, vec![expected]);
        terminate_checked(&found, Duration::ZERO).await;
        assert!(wait_until_dead(running.0));
        drop(parent);
    }

    #[tokio::test]
    async fn process_lookup_distinguishes_found_denied_and_missing() {
        let me = std::process::id();
        let parents = process_parents().await.expect("process_parents");
        let expected_ppid = *parents.get(&me).expect("self in process_parents");
        assert_eq!(parent_pid_checked(me), ProcessLookup::Found(expected_ppid));
        assert_eq!(parent_pid_checked(0), ProcessLookup::Missing);
        assert_eq!(parent_pid_checked(u32::MAX - 7), ProcessLookup::Missing);
        assert_eq!(classify_open_process_error::<u32>(Some(ERROR_ACCESS_DENIED as i32)), ProcessLookup::Denied);
        assert_eq!(classify_open_process_error::<u32>(Some(87)), ProcessLookup::Missing);
        assert_eq!(classify_open_process_error::<u32>(None), ProcessLookup::Missing);
        let pid4_parent = parent_pid_checked(4);
        assert!(matches!(pid4_parent, ProcessLookup::Denied | ProcessLookup::Found(0)), "unexpected PID 4 parent lookup: {pid4_parent:?}");
        let pid4_exe = process_exe_checked(4);
        assert!(matches!(pid4_exe, ProcessLookup::Denied | ProcessLookup::Missing), "unexpected PID 4 exe lookup: {pid4_exe:?}");
    }

    #[test]
    fn is_process_alive_handles_exit_code_259_while_handle_is_open() {
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/C", "exit", "259"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let status = child.wait().unwrap();
        assert_eq!(status.code(), Some(259));
        assert!(!is_process_alive(pid), "exited process with code 259 must not appear alive");
        drop(child);
    }

    #[test]
    fn parent_rule_covers_every_case() {
        use ProcessLookup::{Denied, Found, Missing};
        assert_eq!(verified_parent(0, None, |_| panic!("PID 0 is never looked up")), Found(0));
        assert_eq!(verified_parent(8, Some(200), |_| Found(Some(100))), Found(8));
        assert_eq!(verified_parent(8, Some(200), |_| Found(Some(200))), Found(8));
        assert_eq!(verified_parent(8, Some(200), |_| Found(Some(201))), Missing);
        assert_eq!(verified_parent(8, Some(200), |_| Found(None)), Missing);
        assert_eq!(verified_parent(8, None, |_| Found(Some(100))), Missing);
        assert_eq!(verified_parent(8, Some(200), |_| Missing), Missing);
        assert_eq!(verified_parent(8, Some(200), |_| Denied), Denied);
    }

    #[test]
    fn parent_that_exited_is_found_only_while_it_can_be_opened() {
        let (parent, running) = exited_parent_with_running_child();
        assert!(!is_process_alive(parent.id()));
        assert_eq!(parent_pid_checked(running.0), ProcessLookup::Found(parent.id()));
        drop(parent);
        let deadline = Instant::now() + Duration::from_secs(5);
        while parent_pid_checked(running.0) != ProcessLookup::Missing && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(parent_pid_checked(running.0), ProcessLookup::Missing);
        assert!(is_process_alive(running.0));
    }

    #[test]
    fn rounded_pid_is_never_accepted() {
        let mut child = std::process::Command::new("ping.exe")
            .args(["-n", "30", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let started_at = process_start(child.id());
        for pid in child.id() + 1..child.id() + 4 {
            assert_eq!(parent_pid_checked(pid), ProcessLookup::Missing);
            assert_eq!(process_exe_checked(pid), ProcessLookup::Missing);
            assert_eq!(process_start(pid), None);
            assert!(!is_process_alive(pid));
            assert!(terminate_checked_blocking(&[ProcessId { pid, started_at }], Duration::ZERO).is_empty());
        }
        assert!(child.try_wait().unwrap().is_none(), "a rounded PID must not kill the child");
        child.kill().unwrap();
        child.wait().unwrap();
    }

    pub(super) fn allow_only(child: &std::process::Child, access: &str) {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
        };
        use windows_sys::Win32::Security::{DACL_SECURITY_INFORMATION, SetKernelObjectSecurity};

        let sddl: Vec<u16> = format!("D:P{access}").encode_utf16().chain([0]).collect();
        let mut descriptor = std::ptr::null_mut();
        unsafe {
            let parsed = ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            );
            assert_ne!(parsed, 0);
            let applied = SetKernelObjectSecurity(child.as_raw_handle() as HANDLE, DACL_SECURITY_INFORMATION, descriptor);
            LocalFree(descriptor);
            assert_ne!(applied, 0);
        }
    }

    #[tokio::test]
    async fn a_process_that_refuses_to_be_stopped_is_reported_as_still_running() {
        let mut child = std::process::Command::new("ping.exe")
            .args(["-n", "30", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let started_at = process_start(pid);
        allow_only(&child, "(A;;0x101000;;;WD)");
        if matches!(open_process_checked(pid, PROCESS_TERMINATE), ProcessLookup::Found(_)) {
            eprintln!("skipped: this account can open any process");
        } else {
            let still_running = Termination { forced: Vec::new(), still_running: vec![pid] };
            assert_eq!(terminate_checked_blocking(&[ProcessId { pid, started_at }], Duration::ZERO), vec![pid]);
            assert_eq!(terminate_checked(&[ProcessId { pid, started_at }], Duration::ZERO).await, still_running);
            let reused = started_at.map(|started| started + 1);
            assert!(terminate_checked_blocking(&[ProcessId { pid, started_at: reused }], Duration::ZERO).is_empty());
            allow_only(&child, "");
            assert_eq!(terminate_checked_blocking(&[ProcessId { pid, started_at }], Duration::ZERO), vec![pid]);
            assert_eq!(terminate_checked(&[ProcessId { pid, started_at }], Duration::ZERO).await, still_running);
            assert_eq!(parent_pid_checked(pid), ProcessLookup::Denied);
            assert!(is_process_alive(pid));
        }
        child.kill().unwrap();
        child.wait().unwrap();
    }

    struct HeldExit {
        release: Option<mpsc::Sender<()>>,
        debugger: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for HeldExit {
        fn drop(&mut self) {
            drop(self.release.take());
            let _ = self.debugger.take().map(std::thread::JoinHandle::join);
        }
    }

    fn hold_the_exit_of(pid: u32, hold: Duration) -> HeldExit {
        use windows_sys::Win32::Foundation::DBG_CONTINUE;
        use windows_sys::Win32::System::Diagnostics::Debug::{
            CREATE_PROCESS_DEBUG_EVENT, ContinueDebugEvent, DEBUG_EVENT, DebugActiveProcess, EXIT_PROCESS_DEBUG_EVENT,
            LOAD_DLL_DEBUG_EVENT, WaitForDebugEvent,
        };

        let (attached, is_attached) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let debugger = std::thread::spawn(move || unsafe {
            attached.send(DebugActiveProcess(pid) != 0).unwrap();
            let mut event = DEBUG_EVENT::default();
            while WaitForDebugEvent(&mut event, 60_000) != 0 {
                match event.dwDebugEventCode {
                    CREATE_PROCESS_DEBUG_EVENT => drop(WinHandle(event.u.CreateProcessInfo.hFile)),
                    LOAD_DLL_DEBUG_EVENT => drop(WinHandle(event.u.LoadDll.hFile)),
                    EXIT_PROCESS_DEBUG_EVENT => drop(released.recv_timeout(hold)),
                    _ => {}
                }
                ContinueDebugEvent(event.dwProcessId, event.dwThreadId, DBG_CONTINUE);
                if event.dwDebugEventCode == EXIT_PROCESS_DEBUG_EVENT {
                    return;
                }
            }
        });
        let held = HeldExit { release: Some(release), debugger: Some(debugger) };
        assert!(is_attached.recv().unwrap(), "could not hold process {pid}");
        held
    }

    fn slow_to_end(hold: Duration) -> (std::process::Child, HeldExit, ProcessId) {
        let child = std::process::Command::new("ping.exe")
            .args(["-n", "60", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let target = ProcessId { pid: child.id(), started_at: process_start(child.id()) };
        let held = hold_the_exit_of(target.pid, hold);
        (child, held, target)
    }

    #[tokio::test]
    async fn a_process_that_needs_a_moment_to_end_is_not_reported_as_still_running() {
        let (moment, grace) = (Duration::from_millis(700), Duration::from_secs(20));
        let (_first, _held, target) = slow_to_end(moment);
        let started = Instant::now();
        assert!(terminate_checked_blocking(&[target], grace).is_empty());
        assert!((moment / 2..grace).contains(&started.elapsed()), "{:?}", started.elapsed());
        let (_second, _held, target) = slow_to_end(moment);
        let started = Instant::now();
        assert_eq!(terminate_checked(&[target], grace).await, Termination { forced: vec![target.pid], still_running: Vec::new() });
        assert!((moment / 2..grace).contains(&started.elapsed()), "{:?}", started.elapsed());
    }

    #[test]
    fn all_processes_share_one_deadline_of_at_least_200_ms() {
        let grace = Duration::from_secs(3);
        let slow = [(); 3].map(|()| slow_to_end(Duration::from_secs(60)));
        let targets: Vec<ProcessId> = slow.iter().map(|(_, _, target)| *target).collect();
        let mut pids: Vec<u32> = targets.iter().map(|target| target.pid).collect();
        pids.sort_unstable();
        for (grace, range) in [(grace, grace / 2..grace * 2), (Duration::ZERO, LEAST_GRACE / 2..grace / 2)] {
            let started = Instant::now();
            assert_eq!(terminate_checked_blocking(&targets, grace), pids);
            assert!(range.contains(&started.elapsed()), "{grace:?}: {:?}", started.elapsed());
        }
    }

    #[derive(Clone, Default)]
    struct WarnedPids(Arc<std::sync::Mutex<Vec<u64>>>);

    impl WarnedPids {
        fn take(&self) -> Vec<u64> {
            std::mem::take(&mut self.0.lock().unwrap())
        }
    }

    impl tracing::field::Visit for WarnedPids {
        fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
            if field.name() == "pid" {
                self.0.lock().unwrap().push(value);
            }
        }

        fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
    }

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for WarnedPids {
        fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
            if *event.metadata().level() == tracing::Level::WARN {
                event.record(&mut self.clone());
            }
        }
    }

    #[test]
    fn a_process_that_cannot_be_opened_is_logged_and_an_exited_one_is_not() {
        use tracing_subscriber::layer::SubscriberExt;

        thread_local! {
            static BLOCKING_LOGS: std::cell::RefCell<Option<tracing::dispatcher::DefaultGuard>> = const { std::cell::RefCell::new(None) };
        }

        let ping = || {
            let mut command = std::process::Command::new("ping.exe");
            command.args(["-n", "30", "127.0.0.1"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            command.spawn().unwrap()
        };
        let warned = WarnedPids::default();
        let dispatch = tracing::Dispatch::new(tracing_subscriber::registry().with(warned.clone()));
        let blocking_dispatch = dispatch.clone();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .on_thread_start(move || {
                let guard = tracing::dispatcher::set_default(&blocking_dispatch);
                BLOCKING_LOGS.with(|slot| *slot.borrow_mut() = Some(guard));
            })
            .on_thread_stop(|| {
                BLOCKING_LOGS.with(|slot| {
                    let _ = slot.borrow_mut().take();
                });
            })
            .build()
            .unwrap();
        let _logs = tracing::dispatcher::set_default(&dispatch);
        rt.block_on(async {
            tokio::task::spawn_blocking(|| {
                tracing::warn!(pid = 0u64, "blocking thread tracing check");
            })
            .await
            .unwrap();
            assert_eq!(warned.take(), vec![0]);

            let mut locked = ping();
            let pid = locked.id();
            let target = ProcessId { pid, started_at: process_start(pid) };
            assert!(target.can_be_stopped());
            assert_eq!(crate::platform::process::identify_processes([pid]), vec![target]);
            assert_eq!(warned.take(), Vec::<u64>::new());
            allow_only(&locked, "");
            if process_start_checked(pid) == ProcessLookup::Denied {
                assert!(!target.can_be_stopped());
                assert_eq!(warned.take(), vec![u64::from(pid)]);
                assert_eq!(crate::platform::process::identify_processes([pid]), vec![]);
                assert_eq!(warned.take(), vec![u64::from(pid)]);
                assert_eq!(crate::platform::process::process_trees(&[target.into()]).await, vec![]);
                assert_eq!(warned.take(), vec![u64::from(pid)]);
                assert!(locked.try_wait().unwrap().is_none());
            } else {
                eprintln!("skipped: this account can open any process");
            }
            locked.kill().unwrap();
            locked.wait().unwrap();

            let mut exited = ping();
            let pid = exited.id();
            let target = ProcessId { pid, started_at: process_start(pid) };
            exited.kill().unwrap();
            exited.wait().unwrap();
            drop(exited);
            let deadline = Instant::now() + Duration::from_secs(5);
            while process_start(pid).is_some() && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            assert!(!target.can_be_stopped());
            assert_eq!(crate::platform::process::identify_processes([pid]), vec![]);
            assert_eq!(crate::platform::process::process_trees(&[target.into()]).await, vec![]);
            assert_eq!(warned.take(), Vec::<u64>::new());
        });
    }

    #[tokio::test]
    async fn a_child_left_by_an_exited_root_is_killed_while_the_root_is_held() {
        let mut shell = tokio::process::Command::from(leave_a_running_child()).spawn().unwrap();
        let root = ProcessRoot::of(&shell).expect("shell identity");
        assert!(shell.wait().await.unwrap().success());
        drop(shell);
        let running = running_child_of(root.id.pid);
        let expected = ProcessId { pid: running.0, started_at: running.1 };
        assert!(!is_process_alive(root.id.pid));
        let trees = crate::platform::process::process_trees(&[root]).await;
        assert!(trees.contains(&expected));
        terminate_checked(&[expected], Duration::ZERO).await;
        assert!(wait_until_dead(running.0));
    }

    #[tokio::test]
    async fn a_strangers_child_survives_when_its_dead_parent_had_the_roots_pid() {
        let (parent, running) = exited_parent_with_running_child();
        let root = ProcessId { pid: parent.id(), started_at: process_start(parent.id()) };
        drop(parent);
        let deadline = Instant::now() + Duration::from_secs(5);
        while process_start(root.pid).is_some() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(snapshot_parents().unwrap().get(&running.0), Some(&root.pid));
        assert_eq!(parent_pid_checked(running.0), ProcessLookup::Missing);
        assert_eq!(process_parents().await.unwrap().get(&running.0), Some(&0));
        let trees = crate::platform::process::process_trees(&[root.into()]).await;
        assert_eq!(trees, vec![]);
        assert!(is_process_alive(running.0));
    }

    #[tokio::test]
    async fn children_do_nothing_until_they_are_in_the_job() {
        let quick = || {
            let mut command = std::process::Command::new("cmd.exe");
            command.args(["/C", "exit", "7"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            command
        };
        let mut std_child = spawn_suspended_std(&mut quick()).unwrap();
        let mut child = spawn_suspended(&mut quick().into()).unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
        let waited = (child.try_wait().unwrap(), std_child.try_wait().unwrap());
        let _guards = (
            attach_and_resume(child.raw_handle().expect("child handle") as HANDLE).unwrap(),
            attach_and_resume(std_child.as_raw_handle() as HANDLE).unwrap(),
        );
        let ended = (child.wait().await.unwrap().code(), std_child.wait().unwrap().code());
        assert_eq!(waited, (None, None));
        assert_eq!(ended, (Some(7), Some(7)));
    }

    #[test]
    fn a_process_that_cannot_be_opened_counts_as_alive() {
        assert!(alive_from_wait(ProcessLookup::Found(WAIT_TIMEOUT)));
        assert!(!alive_from_wait(ProcessLookup::Found(0)));
        assert!(alive_from_wait(ProcessLookup::Denied));
        assert!(!alive_from_wait(ProcessLookup::Missing));
    }

    #[test]
    fn birth_order_rejects_reused_parent_pid_and_accepts_real_child() {
        assert!(verify_parent_life_window(Some(100), Some(100), None));
        assert!(verify_parent_life_window(Some(200), Some(100), None));
        assert!(!verify_parent_life_window(Some(100), Some(200), None));
        assert!(!verify_parent_life_window(Some(100), None, None));
        assert!(!verify_parent_life_window(None, Some(100), None));
        assert!(!verify_parent_life_window(None, None, None));

        let me = std::process::id();
        let my_start = process_start(me).expect("self start");
        let mut child = std::process::Command::new("ping.exe")
            .args(["-n", "30", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let child_pid = child.id();
        let child_start = process_start(child_pid).expect("child start");
        assert!(my_start <= child_start);
        assert_eq!(parent_pid_checked(child_pid), ProcessLookup::Found(me));
        let _ = child.kill();
        let _ = child.wait();
    }

    #[tokio::test]
    async fn job_object_terminates_immediate_grandchild_on_force_and_drop() {
        let dir = std::env::temp_dir().join(format!("loka-job-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();

        let force_pid_file = dir.join("force.pid");
        let (mut child, guard) = spawn_immediate_grandchild(&force_pid_file);
        let child_pid = child.id().expect("child pid");
        let grandchild_pid = wait_for_pid_file(&force_pid_file);
        assert!(is_process_alive(child_pid));
        assert!(is_process_alive(grandchild_pid));
        guard.terminate_force();
        let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
        assert!(wait_until_dead(child_pid), "child survived terminate_force");
        assert!(wait_until_dead(grandchild_pid), "grandchild survived terminate_force");

        let drop_pid_file = dir.join("drop.pid");
        let (mut child2, guard2) = spawn_immediate_grandchild(&drop_pid_file);
        let child2_pid = child2.id().expect("child2 pid");
        let grandchild2_pid = wait_for_pid_file(&drop_pid_file);
        assert!(is_process_alive(child2_pid));
        assert!(is_process_alive(grandchild2_pid));
        drop(guard2);
        let _ = tokio::time::timeout(Duration::from_secs(5), child2.wait()).await;
        assert!(wait_until_dead(child2_pid), "child survived job close");
        assert!(wait_until_dead(grandchild2_pid), "grandchild survived job close");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn graceful_stdin_eof_exits_zero_before_job_guard_drop() {
        let mut cmd = tokio::process::Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", "$null = [Console]::In.ReadToEnd(); exit 0"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (mut child, guard) = ProcessTreeGuard::spawn_tokio(&mut cmd).unwrap();
        drop(child.stdin.take());
        let status = tokio::time::timeout(Duration::from_secs(15), child.wait())
            .await
            .expect("child exits on stdin EOF")
            .unwrap();
        assert_eq!(status.code(), Some(0));
        drop(guard);
    }

    #[test]
    fn process_inspection_is_safe_under_concurrent_threads() {
        let me = std::process::id();
        let handles: Vec<_> = (0..4)
            .map(|_| {
                std::thread::spawn(move || {
                    for _ in 0..25 {
                        assert!(matches!(parent_pid_checked(me), ProcessLookup::Found(_)));
                        assert!(matches!(process_exe_checked(me), ProcessLookup::Found(_)));
                        assert!(process_start(me).is_some_and(|t| t > 0));
                        assert!(is_process_alive(me));
                        assert!(physical_memory_bytes().is_some_and(|b| b >= 256 * 1024 * 1024));
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
    }

    pub(super) fn git_bash() -> Option<PathBuf> {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .filter(|dir| dir.join("git.exe").is_file())
            .flat_map(|dir| dir.ancestors().skip(1).take(2).map(Path::to_path_buf).collect::<Vec<_>>())
            .map(|root| root.join("bin").join("bash.exe"))
            .find(|bash| bash.is_file() && bash.parent().and_then(Path::parent).is_some_and(|root| root.join("usr").join("bin").join("bash.exe").is_file()))
    }

    #[tokio::test]
    async fn git_bash_child_dies_on_terminate_force() {
        let Some(bash) = git_bash() else {
            eprintln!("skipped: Git Bash is not installed");
            return;
        };
        let dir = std::env::temp_dir().join(format!("loka-git-bash-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("child.pid");
        let mut cmd = tokio::process::Command::new(bash);
        cmd.args(["-c", "sleep 30 & sleep 1; cat /proc/$!/winpid > \"$LOKA_CHILD_PID_FILE\"; wait"])
            .env("LOKA_CHILD_PID_FILE", &pid_file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (mut child, guard) = ProcessTreeGuard::spawn_tokio(&mut cmd).unwrap();
        let sleeper = wait_for_pid_file(&pid_file);
        let _cleanup = KillPidOnDrop(sleeper, process_start(sleeper));
        assert!(is_process_alive(sleeper));
        guard.terminate_force();
        let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
        assert!(wait_until_dead(sleeper), "a Git Bash child must not escape the job");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn select_verified_descendants_rejects_reused_newer_child_and_missing_parent() {
        let link = |pid, started, parent| {
            (pid, ObservedLink { id: ProcessId { pid, started_at: Some(started) }, exited_at: None, parent })
        };
        let root = ProcessId { pid: 100, started_at: Some(500) };
        let observed = BTreeMap::from([
            link(100, 500, 0),
            link(101, 550, 100),
            link(102, 560, 101),
            link(200, 900, 888),
            link(300, 400, 100),
            link(301, 600, 300),
            link(402, 700, 401),
        ]);
        let selected = select_verified_descendants(&[(root, None)], &observed);
        assert_eq!(
            selected,
            vec![
                ProcessId { pid: 100, started_at: Some(500) },
                ProcessId { pid: 101, started_at: Some(550) },
                ProcessId { pid: 102, started_at: Some(560) },
            ]
        );
    }

    #[test]
    fn select_verified_descendants_rejects_replaced_root_and_child_born_after_parent_exit() {
        let link = |pid, started, exited, parent| {
            (pid, ObservedLink { id: ProcessId { pid, started_at: Some(started) }, exited_at: exited, parent })
        };
        let stale_root = ProcessId { pid: 100, started_at: Some(50) };
        let replaced_obs = BTreeMap::from([
            link(100, 200, None, 999),
            link(300, 201, None, 100),
        ]);
        assert!(select_verified_descendants(&[(stale_root, None)], &replaced_obs).is_empty());

        let root = ProcessId { pid: 100, started_at: Some(50) };
        let exited_mid_obs = BTreeMap::from([
            link(100, 50, None, 0),
            link(200, 100, Some(150), 100),
            link(201, 120, None, 200),
            link(300, 201, None, 200),
        ]);
        let selected = select_verified_descendants(&[(root, None)], &exited_mid_obs);
        assert_eq!(
            selected,
            vec![
                ProcessId { pid: 100, started_at: Some(50) },
                ProcessId { pid: 200, started_at: Some(100) },
                ProcessId { pid: 201, started_at: Some(120) },
            ]
        );
    }

    #[tokio::test]
    async fn process_trees_ignores_unpinned_replaced_root_and_its_live_child() {
        let mut cmd = std::process::Command::new("cmd.exe");
        cmd.args(["/d", "/c", "ping -n 60 127.0.0.1 >nul"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (mut replacement, _guard) = ProcessTreeGuard::spawn_std_hidden(&mut cmd).unwrap();
        let pid = replacement.id();
        let deadline = Instant::now() + Duration::from_secs(10);
        let child_pid = loop {
            let found = process_parents()
                .await
                .unwrap_or_default()
                .into_iter()
                .find(|&(_, parent)| parent == pid)
                .map(|(child, _)| child);
            if let Some(child_pid) = found {
                break child_pid;
            }
            assert!(Instant::now() < deadline, "replacement child did not start");
            tokio::time::sleep(Duration::from_millis(25)).await;
        };
        let actual_start = process_start(pid).expect("replacement start");
        let stale_root = ProcessRoot::from(ProcessId { pid, started_at: Some(actual_start.saturating_sub(1)) });
        let selected = crate::platform::process::process_trees(&[stale_root]).await;
        assert!(selected.is_empty(), "stale unpinned root must not select replacement or its child: {selected:?}");
        assert!(replacement.try_wait().unwrap().is_none());
        assert!(is_process_alive(child_pid));
    }

    #[tokio::test]
    async fn a_process_that_ends_mid_check_does_not_link_its_child_to_the_root() {
        let me = std::process::id();
        let (mid, child) = exited_parent_with_running_child();
        let mid_pid = mid.id();
        let before = observe_all_links().expect("observe_all_links");
        assert_eq!(before.get(&child.0).map(|l| l.parent), Some(mid_pid));
        assert_eq!(before.get(&mid_pid).map(|l| l.parent), Some(me));
        drop(mid);
        let deadline = Instant::now() + Duration::from_secs(5);
        while process_start(mid_pid).is_some() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(process_start(mid_pid).is_none());
        let after = observe_all_links().expect("observe_all_links after drop");
        assert!(!after.contains_key(&mid_pid));
        let root = ProcessId { pid: me, started_at: process_start(me) };
        let found = select_verified_descendants(&[(root, None)], &after);
        assert!(!found.iter().any(|id| id.pid == mid_pid || id.pid == child.0));
        assert!(is_process_alive(child.0));
    }

    #[tokio::test]
    async fn carried_identity_prevents_killing_replacement_after_selection() {
        let mut cmd = std::process::Command::new("cmd.exe");
        cmd.args(["/d", "/c", "ping -n 60 127.0.0.1 >nul"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let (mut replacement, _guard) = ProcessTreeGuard::spawn_std_hidden(&mut cmd).unwrap();
        let pid = replacement.id();
        let actual_start = process_start(pid).expect("replacement start");
        let stale_selected = ProcessId { pid, started_at: Some(actual_start.saturating_sub(1)) };
        let root = ProcessId { pid: 100, started_at: Some(1) };
        let observed = BTreeMap::from([
            (100, ObservedLink { id: root, exited_at: None, parent: 0 }),
            (pid, ObservedLink { id: stale_selected, exited_at: None, parent: 100 }),
        ]);
        let targets = select_verified_descendants(&[(root, None)], &observed);
        assert!(targets.contains(&stale_selected));
        let result = terminate_checked(&targets, Duration::from_millis(50)).await;
        assert!(!result.forced.contains(&pid));
        assert!(replacement.try_wait().unwrap().is_none(), "replacement pid {pid} must not be killed by stale carried identity");
    }

    #[test]
    fn clearing_an_invalid_job_reports_an_error() {
        assert!(set_job_limits(&JobHandle(std::ptr::null_mut()), 0).is_err());
    }

    #[test]
    #[ignore]
    fn process_tree_guard_ctrl_c_helper() {
        extern "system" {
            fn GenerateConsoleCtrlEvent(ctrl_event: u32, process_group_id: u32) -> i32;
            fn SetConsoleCtrlHandler(handler: Option<extern "system" fn(u32) -> i32>, add: i32) -> i32;
        }
        extern "system" fn ignore_ctrl(_event: u32) -> i32 {
            1
        }
        let mut std_cmd = std::process::Command::new("ping.exe");
        std_cmd.args(["-n", "30", "127.0.0.1"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let (mut std_child, std_guard) = ProcessTreeGuard::spawn_std(&mut std_cmd).unwrap();

        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let (mut tokio_child, tokio_guard) = rt.block_on(async {
            let mut tokio_cmd = tokio::process::Command::new("ping.exe");
            tokio_cmd.args(["-n", "30", "127.0.0.1"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            ProcessTreeGuard::spawn_tokio(&mut tokio_cmd).unwrap()
        });

        std::thread::sleep(Duration::from_millis(150));
        unsafe {
            SetConsoleCtrlHandler(Some(ignore_ctrl), 1);
            assert_ne!(GenerateConsoleCtrlEvent(0, 0), 0, "GenerateConsoleCtrlEvent failed");
        }
        std::thread::sleep(Duration::from_millis(400));

        let std_status = std_child.try_wait().unwrap();
        let tokio_status = tokio_child.try_wait().unwrap();
        drop(std_guard);
        drop(tokio_guard);
        let _ = std_child.wait();
        let _ = rt.block_on(tokio_child.wait());
        assert!(std_status.is_none(), "spawn_std child died from parent Ctrl+C: {std_status:?}");
        assert!(tokio_status.is_none(), "spawn_tokio child died from parent Ctrl+C: {tokio_status:?}");
    }

    #[test]
    fn process_tree_guard_isolates_children_from_parent_ctrl_c() {
        use std::os::windows::process::CommandExt;
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "platform::process::windows::tests::process_tree_guard_ctrl_c_helper",
                "--ignored",
                "--nocapture",
            ])
            .creation_flags(0x0800_0000)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "stdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn process_job_handle_is_not_inheritable() {
        use windows_sys::Win32::Foundation::{GetHandleInformation, HANDLE_FLAG_INHERIT};

        let job = ProcessJob::new().unwrap();
        let mut flags: u32 = u32::MAX;
        let ok = unsafe { GetHandleInformation(job.job.0, &mut flags) };
        assert_ne!(ok, 0, "GetHandleInformation failed");
        assert_eq!(flags & HANDLE_FLAG_INHERIT, 0, "job handle must not be inheritable");
    }

    #[tokio::test]
    async fn spawn_into_jobs_kills_suspended_child_when_assignment_fails() {
        let dir = std::env::temp_dir().join(format!("loka-job-fail-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("ran.txt");
        let mut cmd = tokio::process::Command::new("cmd.exe");
        cmd.args(["/d", "/c", &format!("echo ran > \"{}\"", marker.display())])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let bad = JobHandle(INVALID_HANDLE_VALUE);
        let err = spawn_into_jobs(&mut cmd, &[&bad]).expect_err("invalid job must refuse start");
        assert!(err.to_string().contains("Windows job"), "unexpected error: {err}");
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!marker.exists(), "suspended process ran despite failed job assignment");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore]
    fn process_job_breakaway_helper() {
        use std::os::windows::process::CommandExt;

        let err = std::process::Command::new("ping.exe")
            .args(["-n", "5", "127.0.0.1"])
            .creation_flags(0x0100_0000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect_err("breakaway from ProcessJob must fail");
        assert_eq!(
            err.raw_os_error(),
            Some(ERROR_ACCESS_DENIED as i32),
            "expected ERROR_ACCESS_DENIED, got {err}"
        );
    }

    #[tokio::test]
    async fn process_job_blocks_breakaway() {
        let runner_job = ProcessJob::new().unwrap();
        let quest_job = ProcessJob::new().unwrap();
        let mut cmd = tokio::process::Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "platform::process::windows::tests::process_job_breakaway_helper",
            "--ignored",
            "--nocapture",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        let child = runner_job.spawn_tokio_nested(Some(&quest_job), &mut cmd).unwrap();
        let output = child.wait_with_output().await.unwrap();
        assert!(
            output.status.success(),
            "stdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[tokio::test]
    async fn process_job_nested_kills_spawn_patterns_and_isolates_peers() {
        let dir = std::env::temp_dir().join(format!("loka-job-nest-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let runner_job = ProcessJob::new().unwrap();
        let quest_one = ProcessJob::new().unwrap();
        let quest_two = ProcessJob::new().unwrap();

        let ps_pid_file = dir.join("ps.pid");
        let mut ps_cmd = tokio::process::Command::new("powershell.exe");
        ps_cmd
            .args([
                "-NoProfile",
                "-Command",
                &format!(
                    "$p = Start-Process -WindowStyle Hidden -PassThru ping.exe -ArgumentList '-n','60','127.0.0.1'; Set-Content -Path '{}' -Value $p.Id",
                    ps_pid_file.display()
                ),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut ps_parent = runner_job.spawn_tokio_nested(Some(&quest_one), &mut ps_cmd).unwrap();
        assert!(ps_parent.wait().await.unwrap().success());
        let ps_grandchild = wait_for_pid_file(&ps_pid_file);

        let mut second_in_same_quest = tokio::process::Command::new("ping.exe");
        second_in_same_quest
            .args(["-n", "60", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut second_child = runner_job.spawn_tokio_nested(Some(&quest_one), &mut second_in_same_quest).unwrap();
        let second_pid = second_child.id().unwrap();

        let mut peer_cmd = tokio::process::Command::new("ping.exe");
        peer_cmd
            .args(["-n", "60", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut peer_child = runner_job.spawn_tokio_nested(Some(&quest_two), &mut peer_cmd).unwrap();
        let peer_pid = peer_child.id().unwrap();

        let mut chat_cmd = tokio::process::Command::new("ping.exe");
        chat_cmd
            .args(["-n", "60", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut chat_child = runner_job.spawn_tokio_nested(None, &mut chat_cmd).unwrap();
        let chat_pid = chat_child.id().unwrap();

        let mut mcp_cmd = tokio::process::Command::new("ping.exe");
        mcp_cmd
            .args(["-n", "60", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (mut mcp_child, _mcp_guard) = runner_job.spawn_tree_guard_tokio(&mut mcp_cmd).unwrap();
        let mcp_pid = mcp_child.id().unwrap();

        assert!(is_process_alive(ps_grandchild));
        assert!(is_process_alive(second_pid));
        assert!(is_process_alive(peer_pid));
        assert!(is_process_alive(chat_pid));
        assert!(is_process_alive(mcp_pid));

        quest_one.terminate();
        drop(quest_one);
        let _ = second_child.wait().await;

        assert!(wait_until_dead(ps_grandchild), "Start-Process grandchild survived quest job termination");
        assert!(wait_until_dead(second_pid), "second process in same quest job survived termination");
        assert!(is_process_alive(peer_pid), "peer quest job was affected");
        assert!(is_process_alive(chat_pid), "runner-job chat process was affected");
        assert!(is_process_alive(mcp_pid), "runner-job MCP server was affected");

        runner_job.terminate();
        drop(runner_job);
        let _ = peer_child.wait().await;
        let _ = chat_child.wait().await;
        let _ = mcp_child.wait().await;

        assert!(wait_until_dead(peer_pid), "peer quest survived runner job termination");
        assert!(wait_until_dead(chat_pid), "chat process survived runner job termination");
        assert!(wait_until_dead(mcp_pid), "MCP server survived runner job termination");
        let _ = std::fs::remove_dir_all(&dir);
    }

    const HANDLE_LEAK_CHILD_ENV: &str = "LOKA_TEST_PROCESS_JOB_HANDLE_LEAK_CHILD";

    fn measure_process_job_handle_delta() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let runner_job = ProcessJob::new().unwrap();
            for _ in 0..5 {
                let quest_job = ProcessJob::new().unwrap();
                let mut cmd = tokio::process::Command::new("cmd.exe");
                cmd.args(["/d", "/c", "exit 0"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
                let mut child = runner_job.spawn_tokio_nested(Some(&quest_job), &mut cmd).unwrap();
                let _ = child.wait().await;
                quest_job.terminate();
                drop(quest_job);
            }
            let before = crate::platform::open_files().expect("open_files");
            for _ in 0..50 {
                let quest_job = ProcessJob::new().unwrap();
                let mut cmd = tokio::process::Command::new("cmd.exe");
                cmd.args(["/d", "/c", "exit 0"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
                let mut child = runner_job.spawn_tokio_nested(Some(&quest_job), &mut cmd).unwrap();
                let _ = child.wait().await;
                quest_job.terminate();
                drop(quest_job);
            }
            let after = crate::platform::open_files().expect("open_files");
            assert!(after <= before + 15, "handle count grew from {before} to {after}");
        });
    }

    struct RemoveFileOnDrop(PathBuf);

    impl Drop for RemoveFileOnDrop {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn wait_std_exit(child: &mut std::process::Child, limit: Duration) -> Option<std::process::ExitStatus> {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                return Some(status);
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn process_job_sequential_lifecycle_does_not_leak_handles() {
        if std::env::var_os(HANDLE_LEAK_CHILD_ENV).is_some() {
            measure_process_job_handle_delta();
            return;
        }
        let log_file = RemoveFileOnDrop(
            std::env::temp_dir().join(format!("loka-handle-leak-{}.log", Uuid::new_v4().simple())),
        );
        let log_out = std::fs::File::create(&log_file.0).unwrap();
        let log_err = log_out.try_clone().unwrap();
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "platform::process::windows::tests::process_job_sequential_lifecycle_does_not_leak_handles",
            "--nocapture",
        ])
        .env(HANDLE_LEAK_CHILD_ENV, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_out))
        .stderr(Stdio::from(log_err));
        let (mut child, guard) = ProcessTreeGuard::spawn_std(&mut cmd).unwrap();
        let status = wait_std_exit(&mut child, Duration::from_secs(60));
        if status.is_none() {
            guard.terminate_force();
            let _ = child.kill();
            let _ = wait_std_exit(&mut child, Duration::from_secs(5));
        }
        drop(guard);
        let output = std::fs::read_to_string(&log_file.0).unwrap_or_default();
        let status = status.unwrap_or_else(|| panic!("isolated handle-leak child timed out\n{output}"));
        assert!(status.success(), "isolated handle-leak child failed ({status:?})\n{output}");
    }
}
