#[cfg(unix)]
mod unix;

use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessLookup<T> {
    Found(T),
    Denied,
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessId {
    pub pid: u32,
    pub started_at: Option<u64>,
}

#[cfg(unix)]
pub use unix::{
    ProcessTreeGuard,
    is_process_alive,
    parent_of_with_birth_check,
    parent_pid_checked,
    physical_memory_bytes,
    process_exe_checked,
    process_parents,
    process_start,
    terminate_checked,
    terminate_checked_blocking,
};

pub fn parent_pid(pid: u32) -> Option<u32> {
    match parent_pid_checked(pid) {
        ProcessLookup::Found(ppid) => Some(ppid),
        ProcessLookup::Denied | ProcessLookup::Missing => None,
    }
}

pub fn process_exe(pid: u32) -> Option<PathBuf> {
    match process_exe_checked(pid) {
        ProcessLookup::Found(path) => Some(path),
        ProcessLookup::Denied | ProcessLookup::Missing => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn parent_pid_and_birth_check_match_current_process() {
        let me = std::process::id();
        let expected_ppid = unsafe { libc::getppid() } as u32;
        assert_eq!(parent_pid_checked(me), ProcessLookup::Found(expected_ppid));
        assert_eq!(parent_pid(me), Some(expected_ppid));
        assert_eq!(parent_pid_checked(0), ProcessLookup::Missing);
        assert_eq!(parent_pid(u32::MAX - 7), None);

        match parent_of_with_birth_check(me) {
            ProcessLookup::Found((ppid, _)) => assert_eq!(ppid, expected_ppid),
            other => panic!("expected parent lookup with birth check for self, got {other:?}"),
        }
    }

    #[test]
    fn process_exe_and_start_work_for_current_process() {
        let me = std::process::id();
        let found = process_exe(me).and_then(|exe| exe.canonicalize().ok());
        let expected = std::env::current_exe().ok().and_then(|exe| exe.canonicalize().ok());
        assert_eq!(found, expected);

        let first = process_start(me).expect("process_start for self");
        let second = process_start(me).expect("process_start second call");
        assert!(first > 0);
        assert_eq!(first, second);
        assert_eq!(process_start(u32::MAX - 7), None);
    }

    #[test]
    fn is_process_alive_checks_self_and_rejects_zero_and_missing() {
        assert!(is_process_alive(std::process::id()));
        assert!(!is_process_alive(0));
        assert!(!is_process_alive(u32::MAX - 7));
    }

    #[test]
    fn physical_memory_bytes_reports_reasonable_ram() {
        let bytes = physical_memory_bytes().expect("physical memory bytes");
        assert!(bytes >= 256 * 1024 * 1024, "unexpected RAM size: {bytes}");
    }

    #[tokio::test]
    async fn process_parents_includes_current_process() {
        let me = std::process::id();
        let expected_ppid = unsafe { libc::getppid() } as u32;
        let map = process_parents().await.expect("process_parents");
        assert_eq!(map.get(&me), Some(&expected_ppid));
    }

    #[tokio::test]
    async fn process_tree_guard_spawns_and_terminates_tokio_and_std_children() {
        let mut tokio_cmd = tokio::process::Command::new("sleep");
        tokio_cmd.arg("30");
        let (mut tokio_child, tokio_guard) = ProcessTreeGuard::spawn_tokio(&mut tokio_cmd).unwrap();
        let tokio_pid = tokio_child.id().expect("tokio child pid");
        assert!(is_process_alive(tokio_pid));
        tokio_guard.terminate_force();
        let status = tokio::time::timeout(Duration::from_secs(5), tokio_child.wait())
            .await
            .expect("tokio child exits")
            .unwrap();
        assert!(!status.success());
        assert!(!is_process_alive(tokio_pid));

        let mut std_cmd = std::process::Command::new("sleep");
        std_cmd.arg("30");
        let (mut std_child, std_guard) = ProcessTreeGuard::spawn_std(&mut std_cmd).unwrap();
        let std_pid = std_child.id();
        assert!(is_process_alive(std_pid));
        std_guard.terminate_force();
        let status = std_child.wait().unwrap();
        assert!(!status.success());
        assert!(!is_process_alive(std_pid));
    }

    #[tokio::test]
    async fn terminate_checked_respects_started_at_and_never_kills_self() {
        let me = std::process::id();
        let skipped = terminate_checked(
            &[
                ProcessId { pid: 0, started_at: None },
                ProcessId { pid: 1, started_at: None },
                ProcessId { pid: me, started_at: process_start(me) },
            ],
            Duration::from_millis(50),
        )
        .await;
        assert!(skipped.is_empty());
        assert!(is_process_alive(me));

        let mut child = tokio::process::Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id().expect("child pid");
        let started_at = process_start(pid).expect("child start");

        terminate_checked(
            &[ProcessId { pid, started_at: Some(started_at.wrapping_add(1)) }],
            Duration::from_millis(50),
        )
        .await;
        assert!(child.try_wait().unwrap().is_none(), "mismatched started_at must not kill child");

        let _ = terminate_checked(
            &[ProcessId { pid, started_at: Some(started_at) }],
            Duration::from_millis(50),
        )
        .await;
        let status = tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .expect("child exits after matching terminate_checked")
            .unwrap();
        assert!(!status.success());
        assert!(!is_process_alive(pid));

        let mut std_child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let std_pid = std_child.id();
        let std_started = process_start(std_pid).expect("std child start");
        let _ = terminate_checked_blocking(
            &[ProcessId { pid: std_pid, started_at: Some(std_started) }],
            Duration::from_millis(50),
        );
        let status = std_child.wait().unwrap();
        assert!(!status.success());
        assert!(!is_process_alive(std_pid));
    }
}
