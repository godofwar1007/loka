#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use std::collections::BTreeMap;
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

impl ProcessId {
    pub fn still_matches(&self) -> bool {
        self.started_at.is_some() && process_start(self.pid) == self.started_at
    }

    pub fn can_be_stopped(&self) -> bool {
        let current = process_start_to_stop(self.pid);
        self.started_at.is_some() && current == self.started_at
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Termination {
    pub forced: Vec<u32>,
    pub still_running: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessList {
    pub complete: bool,
    pub text: String,
}

impl ProcessList {
    pub fn into_complete(self) -> Option<String> {
        (self.complete && !self.text.is_empty()).then_some(self.text)
    }
}

#[derive(Debug, Clone)]
pub struct ProcessRoot {
    pub id: ProcessId,
    #[cfg(windows)]
    _handle: Option<std::sync::Arc<std::os::windows::io::OwnedHandle>>,
}

impl ProcessRoot {
    pub fn of(child: &tokio::process::Child) -> Option<Self> {
        let pid = child.id()?;
        let root = identify_child(child, pid);
        if root.is_none() {
            tracing::warn!(pid, "Could not identify a process Loka started, so it will not be stopped by its process id");
        }
        root
    }
}

impl From<ProcessId> for ProcessRoot {
    fn from(id: ProcessId) -> Self {
        Self {
            id,
            #[cfg(windows)]
            _handle: None,
        }
    }
}

#[cfg(unix)]
use unix::{identify_child, process_start as process_start_to_stop};
#[cfg(windows)]
use windows::{identify_child, process_start_to_stop};
#[cfg(unix)]
pub use unix::{
    CLEANS_UP_WITHOUT_PROCESS_LIST,
    ProcessJob,
    ProcessTreeGuard,
    is_console_interrupt_exit,
    is_process_alive,
    isolate_console_group,
    list_commands,
    list_commands_with_age,
    list_commands_with_parent,
    list_commands_with_parent_blocking,
    mentions,
    parent_pid_checked,
    physical_memory_bytes,
    port_listeners,
    process_exe_checked,
    process_parents,
    process_start,
    terminate_checked,
    terminate_checked_blocking,
};
#[cfg(windows)]
pub use windows::{
    CLEANS_UP_WITHOUT_PROCESS_LIST,
    ProcessJob,
    ProcessTreeGuard,
    is_console_interrupt_exit,
    is_process_alive,
    isolate_console_group,
    list_commands,
    list_commands_with_age,
    list_commands_with_parent,
    list_commands_with_parent_blocking,
    mentions,
    parent_pid_checked,
    physical_memory_bytes,
    port_listeners,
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

pub fn identify_processes(pids: impl IntoIterator<Item = u32>) -> Vec<ProcessId> {
    pids.into_iter()
        .filter_map(|pid| process_start_to_stop(pid).map(|started| ProcessId { pid, started_at: Some(started) }))
        .collect()
}

fn descendants_of(roots: &[u32], parents: BTreeMap<u32, u32>) -> Vec<u32> {
    let mut children = BTreeMap::<u32, Vec<u32>>::new();
    for (pid, parent) in parents {
        children.entry(parent).or_default().push(pid);
    }
    let mut found = Vec::new();
    let mut pending = roots.to_vec();
    while let Some(parent) = pending.pop() {
        for child in children.remove(&parent).unwrap_or_default() {
            if !roots.contains(&child) {
                found.push(child);
                pending.push(child);
            }
        }
    }
    found
}

async fn process_trees_with<F, Fut>(roots: &[ProcessRoot], read_parents: F) -> Vec<ProcessId>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Option<BTreeMap<u32, u32>>>,
{
    let mut found: Vec<ProcessId> = roots.iter().map(|root| root.id).filter(ProcessId::can_be_stopped).collect();
    if found.is_empty() {
        return found;
    }
    if let Some(parents) = read_parents().await {
        let pids: Vec<u32> = found.iter().map(|root| root.pid).collect();
        found.extend(identify_processes(descendants_of(&pids, parents)));
    }
    found
}

pub async fn process_trees(roots: &[ProcessRoot]) -> Vec<ProcessId> {
    process_trees_with(roots, process_parents).await
}

#[cfg(unix)]
pub async fn leftover_trees(orphans: Vec<ProcessId>) -> Vec<ProcessId> {
    orphans
}

#[cfg(windows)]
pub async fn leftover_trees(orphans: Vec<ProcessId>) -> Vec<ProcessId> {
    if orphans.is_empty() {
        return orphans;
    }
    leftovers_in(orphans, process_parents().await, std::process::id())
}

#[cfg(windows)]
fn leftovers_in(orphans: Vec<ProcessId>, parents: Option<BTreeMap<u32, u32>>, own: u32) -> Vec<ProcessId> {
    let Some(parents) = parents else {
        return Vec::new();
    };
    let mut found: Vec<ProcessId> = orphans
        .into_iter()
        .filter(|orphan| orphan.pid != own && !descendants_of(&[orphan.pid], parents.clone()).contains(&own))
        .filter(ProcessId::can_be_stopped)
        .collect();
    let roots: Vec<u32> = found.iter().map(|orphan| orphan.pid).collect();
    found.extend(identify_processes(descendants_of(&roots, parents)));
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;
    use std::time::Duration;

    fn sleep_tokio_command() -> tokio::process::Command {
        #[cfg(unix)]
        let mut cmd = {
            let mut cmd = tokio::process::Command::new("sleep");
            cmd.arg("30");
            cmd
        };
        #[cfg(windows)]
        let mut cmd = {
            let mut cmd = tokio::process::Command::new("ping.exe");
            cmd.args(["-n", "30", "127.0.0.1"]);
            cmd
        };
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        cmd
    }

    fn sleep_std_command() -> std::process::Command {
        #[cfg(unix)]
        let mut cmd = {
            let mut cmd = std::process::Command::new("sleep");
            cmd.arg("30");
            cmd
        };
        #[cfg(windows)]
        let mut cmd = {
            let mut cmd = std::process::Command::new("ping.exe");
            cmd.args(["-n", "30", "127.0.0.1"]);
            cmd
        };
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        cmd
    }

    #[test]
    fn parent_pid_matches_current_process() {
        let me = std::process::id();
        #[cfg(unix)]
        let expected_ppid = unsafe { libc::getppid() } as u32;
        #[cfg(windows)]
        let expected_ppid = parent_pid(me).expect("parent_pid for self");

        assert!(expected_ppid > 0);
        assert_eq!(parent_pid_checked(me), ProcessLookup::Found(expected_ppid));
        assert_eq!(parent_pid(me), Some(expected_ppid));
        assert_eq!(parent_pid(0), None);
        assert_eq!(parent_pid(u32::MAX - 7), None);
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
        let expected_ppid = parent_pid(me).expect("parent_pid for self");
        let map = process_parents().await.expect("process_parents");
        assert_eq!(map.get(&me), Some(&expected_ppid));
    }

    #[test]
    fn only_unix_may_clean_up_without_a_process_list() {
        assert_eq!(CLEANS_UP_WITHOUT_PROCESS_LIST, cfg!(unix));
    }

    #[test]
    fn identify_processes_skips_unreadable() {
        let me = std::process::id();
        let started_at = process_start(me);
        assert!(started_at.is_some());
        assert_eq!(identify_processes([me, u32::MAX - 7]), vec![ProcessId { pid: me, started_at }]);
    }

    #[test]
    fn descendants_are_found_under_an_exited_root_and_never_include_a_root() {
        let parents = BTreeMap::from([(20, 10), (30, 20), (40, 30), (50, 1), (60, 50)]);
        let mut found = descendants_of(&[10, 30], parents);
        found.sort_unstable();
        assert_eq!(found, vec![20, 40]);
    }

    #[tokio::test]
    async fn process_trees_identify_every_process_they_return() {
        let me = std::process::id();
        let mut child = sleep_tokio_command().spawn().unwrap();
        let pid = child.id().expect("child pid");
        let root = ProcessId { pid: me, started_at: process_start(me) };
        let trees = process_trees(&[root.into()]).await;
        let expected = ProcessId { pid, started_at: process_start(pid) };
        child.kill().await.unwrap();
        assert!(expected.started_at.is_some());
        assert!(trees.contains(&expected));
        assert!(trees.iter().all(|process| process.started_at.is_some()));
    }

    #[tokio::test]
    async fn a_root_keeps_the_identity_of_the_child_it_was_made_from() {
        let mut child = sleep_tokio_command().spawn().unwrap();
        let pid = child.id().expect("child pid");
        let root = ProcessRoot::of(&child).expect("child identity");
        assert_eq!(root.id, ProcessId { pid, started_at: process_start(pid) });
        assert!(root.id.still_matches());
        child.kill().await.unwrap();
        assert!(ProcessRoot::of(&child).is_none());
    }

    #[tokio::test]
    async fn a_reused_or_unidentified_root_is_skipped_with_its_children() {
        let me = std::process::id();
        let mut child = sleep_tokio_command().spawn().unwrap();
        let reused = ProcessId { pid: me, started_at: process_start(me).map(|started| started + 1) };
        let unidentified = ProcessId { pid: me, started_at: None };
        let trees = process_trees(&[reused.into(), unidentified.into()]).await;
        child.kill().await.unwrap();
        assert_eq!(trees, vec![]);
    }

    #[tokio::test]
    async fn a_process_without_a_start_time_is_never_killed() {
        let mut child = sleep_tokio_command().spawn().unwrap();
        let target = ProcessId { pid: child.id().expect("child pid"), started_at: None };
        terminate_checked(&[target], Duration::from_millis(50)).await;
        terminate_checked_blocking(&[target], Duration::from_millis(50));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(child.try_wait().unwrap().is_none());
        child.kill().await.unwrap();
    }

    #[tokio::test]
    async fn process_tree_guard_spawns_and_terminates_tokio_and_std_children() {
        let mut tokio_cmd = sleep_tokio_command();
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

        let mut std_cmd = sleep_std_command();
        let (mut std_child, std_guard) = ProcessTreeGuard::spawn_std(&mut std_cmd).unwrap();
        let std_pid = std_child.id();
        assert!(is_process_alive(std_pid));
        std_guard.terminate_force();
        let status = std_child.wait().unwrap();
        assert!(!status.success());
        assert!(!is_process_alive(std_pid));
    }

    #[tokio::test]
    async fn release_leaves_the_child_running() {
        let (mut child, guard) = ProcessTreeGuard::spawn_tokio(&mut sleep_tokio_command()).unwrap();
        guard.release();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(child.try_wait().unwrap().is_none(), "a released child must keep running");
        child.kill().await.unwrap();
    }

    #[tokio::test]
    async fn terminate_checked_respects_started_at_and_never_kills_self() {
        let me = std::process::id();
        let protected = vec![
            ProcessId { pid: 0, started_at: None },
            ProcessId { pid: 1, started_at: None },
            #[cfg(windows)]
            ProcessId { pid: 4, started_at: None },
            ProcessId { pid: me, started_at: process_start(me) },
        ];
        let skipped = terminate_checked(&protected, Duration::from_millis(50)).await;
        assert_eq!(skipped, Termination::default());
        assert!(is_process_alive(me));

        let mut child = sleep_tokio_command().spawn().unwrap();
        let pid = child.id().expect("child pid");
        let started_at = process_start(pid).expect("child start");

        let mismatched = terminate_checked(
            &[ProcessId { pid, started_at: Some(started_at.wrapping_add(1)) }],
            Duration::from_millis(50),
        )
        .await;
        assert_eq!(mismatched, Termination::default());
        assert!(child.try_wait().unwrap().is_none(), "mismatched started_at must not kill child");
        child.kill().await.unwrap();

        let mut tries = 0;
        while !both_ways_to_stop_report_the_end().await {
            tries += 1;
            assert!(tries < 3, "a stopped process was never reported as ended");
        }
    }

    async fn both_ways_to_stop_report_the_end() -> bool {
        let mut child = sleep_tokio_command().spawn().unwrap();
        let pid = child.id().expect("child pid");
        let started_at = process_start(pid).expect("child start");
        let forced = terminate_checked(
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

        let mut std_child = sleep_std_command().spawn().unwrap();
        let std_pid = std_child.id();
        let std_started = process_start(std_pid).expect("std child start");
        let survivors = terminate_checked_blocking(
            &[ProcessId { pid: std_pid, started_at: Some(std_started) }],
            Duration::from_millis(50),
        );
        let status = std_child.wait().unwrap();
        assert!(!status.success());
        assert!(!is_process_alive(std_pid));
        cfg!(unix) || (forced.forced == [pid] && survivors.is_empty())
    }

    #[test]
    fn an_incomplete_or_empty_list_counts_as_no_list() {
        let list = |complete, text: &str| ProcessList { complete, text: text.to_string() }.into_complete();
        assert_eq!(list(true, "7 1 sleep").as_deref(), Some("7 1 sleep"));
        assert_eq!(list(false, "7 1 sleep"), None);
        assert_eq!(list(true, ""), None);
        assert_eq!(list(false, ""), None);
    }

    #[cfg(windows)]
    #[test]
    fn everything_below_an_orphan_is_left_over_but_never_what_is_above_us() {
        const OWN: u32 = 4_000_001;
        const BETWEEN: u32 = 4_000_005;
        let mut running: Vec<std::process::Child> = (0..4).map(|_| sleep_std_command().spawn().unwrap()).collect();
        let ids = identify_processes(running.iter().map(std::process::Child::id));
        let [orphan, below, further, other] = ids[..] else { panic!("four children") };
        let tree = [(orphan.pid, 0), (below.pid, orphan.pid), (further.pid, below.pid), (other.pid, 0)];
        let with = |more: &[(u32, u32)]| Some(tree.iter().chain(more).copied().collect::<BTreeMap<u32, u32>>());
        let found = |orphans: &[ProcessId], parents, own| {
            let mut found: Vec<u32> = leftovers_in(orphans.to_vec(), parents, own).iter().map(|id| id.pid).collect();
            found.sort_unstable();
            found
        };
        let mut all = vec![orphan.pid, below.pid, further.pid];
        all.sort_unstable();
        let reused = ProcessId { pid: orphan.pid, started_at: orphan.started_at.map(|started| started + 1) };
        let results = [
            found(&[orphan], with(&[(OWN, 0)]), OWN),
            found(&[orphan, other], with(&[(OWN, further.pid)]), OWN),
            found(&[orphan, other], with(&[(OWN, BETWEEN), (BETWEEN, orphan.pid)]), OWN),
            found(&[reused], with(&[(OWN, 0)]), OWN),
            found(&[orphan], with(&[]), orphan.pid),
            found(&[orphan], None, OWN),
        ];
        for child in &mut running {
            child.kill().unwrap();
            child.wait().unwrap();
        }
        assert_eq!(results, [all, vec![other.pid], vec![other.pid], vec![], vec![], vec![]]);
    }

    #[tokio::test]
    async fn process_trees_skips_parent_scan_when_no_root_can_be_stopped() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let missing = ProcessRoot::from(ProcessId { pid: u32::MAX - 7, started_at: Some(1) });
        let counter = calls.clone();
        let found = process_trees_with(&[missing], || {
            let counter = counter.clone();
            async move {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Some(BTreeMap::new())
            }
        })
        .await;
        assert!(found.is_empty());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn console_interrupt_exit_code_matches_only_windows_ctrl_c_status() {
        let ctrl_c = 0xC000_013Au32 as i32;
        assert_eq!(is_console_interrupt_exit(ctrl_c), cfg!(windows));
        assert!(!is_console_interrupt_exit(0));
        assert!(!is_console_interrupt_exit(1));
        assert!(!is_console_interrupt_exit(-1));
    }
}
