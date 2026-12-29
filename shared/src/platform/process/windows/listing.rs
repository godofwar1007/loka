use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{
    HANDLE, NTSTATUS, STATUS_BUFFER_OVERFLOW, STATUS_BUFFER_TOO_SMALL, STATUS_INFO_LENGTH_MISMATCH, STATUS_PROCESS_IS_TERMINATING,
    UNICODE_STRING, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Threading::{PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject};

use super::{
    EXITED_PARENT_DEPTH, NtQueryInformationProcess, WinHandle, open_process_checked, pin_root_for_scan,
    process_start_from_handle, process_times_from_handle, recorded_parent, snapshot_parents, verify_parent_life_window,
};
use crate::platform::process::{ProcessId, ProcessList, ProcessLookup, ProcessRoot};

pub const CLEANS_UP_WITHOUT_PROCESS_LIST: bool = false;

const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
const COMMAND_LINE_TRIES: usize = 4;
const ORPHAN_PARENT: u32 = 1;
const TICKS_PER_SECOND: u64 = 10_000_000;
const SECONDS_FROM_1601_TO_1970: u64 = 11_644_473_600;

struct Row {
    pid: u32,
    parent: u32,
    started_at: Option<u64>,
    exited_at: Option<u64>,
    command: String,
}

fn text_in(buffer: &[u64], written: usize) -> Option<String> {
    let bytes = written.min(std::mem::size_of_val(buffer));
    if bytes < std::mem::size_of::<UNICODE_STRING>() {
        return None;
    }
    let header = unsafe { buffer.as_ptr().cast::<UNICODE_STRING>().read() };
    if header.Length == 0 {
        return Some(String::new());
    }
    let start = (header.Buffer as usize).checked_sub(buffer.as_ptr() as usize)?;
    let length = usize::from(header.Length);
    if start % 2 != 0 || start.checked_add(length)? > bytes {
        return None;
    }
    let units = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u16>().add(start / 2), length / 2) };
    Some(String::from_utf16_lossy(units))
}

#[derive(Debug, PartialEq, Eq)]
enum CommandLine {
    Text(String),
    Ending,
    Unreadable,
}

fn command_line(handle: HANDLE) -> CommandLine {
    let mut size = 1024usize;
    for _ in 0..COMMAND_LINE_TRIES {
        let mut buffer = vec![0u64; size.div_ceil(8)];
        let capacity = std::mem::size_of_val(buffer.as_slice());
        let mut needed = 0u32;
        let status = unsafe {
            NtQueryInformationProcess(
                handle,
                PROCESS_COMMAND_LINE_INFORMATION,
                buffer.as_mut_ptr().cast(),
                capacity as u32,
                &mut needed,
            )
        };
        if status >= 0 {
            return text_in(&buffer, needed as usize).map_or(CommandLine::Unreadable, CommandLine::Text);
        }
        if ![STATUS_INFO_LENGTH_MISMATCH, STATUS_BUFFER_TOO_SMALL, STATUS_BUFFER_OVERFLOW].contains(&status) {
            return refused(status);
        }
        size = (needed as usize).max(capacity * 2);
    }
    CommandLine::Unreadable
}

fn refused(status: NTSTATUS) -> CommandLine {
    if status == STATUS_PROCESS_IS_TERMINATING { CommandLine::Ending } else { CommandLine::Unreadable }
}

fn on_one_line(command: &str) -> String {
    command.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Ancestor {
    running: bool,
    started_at: Option<u64>,
    parent: Option<u32>,
}

struct HeldAncestor {
    info: Ancestor,
    _handle: WinHandle,
}

fn ancestor(pid: u32) -> ProcessLookup<HeldAncestor> {
    match open_process_checked(pid, PROCESS_SYNCHRONIZE) {
        ProcessLookup::Found(handle) => {
            let info = Ancestor {
                running: unsafe { WaitForSingleObject(handle.0, 0) } != WAIT_OBJECT_0
                    && command_line(handle.0) != CommandLine::Ending,
                started_at: process_start_from_handle(handle.0),
                parent: recorded_parent(handle.0),
            };
            ProcessLookup::Found(HeldAncestor { info, _handle: handle })
        }
        ProcessLookup::Denied => ProcessLookup::Denied,
        ProcessLookup::Missing => ProcessLookup::Missing,
    }
}

fn shown_parent(
    recorded: u32,
    child_start: Option<u64>,
    own: u32,
    mut look_up: impl FnMut(u32) -> ProcessLookup<Ancestor>,
) -> u32 {
    if recorded == 0 {
        return 0;
    }
    let (mut pid, mut child_start) = (recorded, child_start);
    for _ in 0..EXITED_PARENT_DEPTH {
        let found = match look_up(pid) {
            ProcessLookup::Found(found) => found,
            ProcessLookup::Denied => return recorded,
            ProcessLookup::Missing => return ORPHAN_PARENT,
        };
        match (found.started_at, child_start) {
            (Some(parent_start), Some(child_start)) if parent_start > child_start => return ORPHAN_PARENT,
            (Some(_), Some(_)) => {}
            _ => return recorded,
        }
        if found.running {
            return if pid == own && pid != recorded { ORPHAN_PARENT } else { pid };
        }
        match found.parent {
            Some(0) => return ORPHAN_PARENT,
            Some(next) => (pid, child_start) = (next, found.started_at),
            None => return recorded,
        }
    }
    recorded
}

struct Listed {
    pid: u32,
    handle: WinHandle,
    command: String,
}

fn with_command_line(pid: u32) -> Option<Listed> {
    let ProcessLookup::Found(handle) = open_process_checked(pid, PROCESS_QUERY_LIMITED_INFORMATION) else {
        return None;
    };
    let CommandLine::Text(command) = command_line(handle.0) else {
        return None;
    };
    Some(Listed { pid, handle, command: on_one_line(&command) })
}

fn row(process: &Listed, ancestors: &mut BTreeMap<u32, ProcessLookup<HeldAncestor>>) -> Option<Row> {
    let times = process_times_from_handle(process.handle.0);
    let started_at = times.map(|(started, _)| started);
    let exited_at = times.and_then(|(_, exited)| exited);
    let recorded = recorded_parent(process.handle.0)?;
    let parent = shown_parent(recorded, started_at, std::process::id(), |pid| {
        match ancestors.entry(pid).or_insert_with(|| ancestor(pid)) {
            ProcessLookup::Found(held) => ProcessLookup::Found(held.info),
            ProcessLookup::Denied => ProcessLookup::Denied,
            ProcessLookup::Missing => ProcessLookup::Missing,
        }
    });
    Some(Row { pid: process.pid, parent, started_at, exited_at, command: process.command.clone() })
}

fn rows_with_handles() -> Option<Vec<(Row, WinHandle)>> {
    let listed: Vec<Listed> = snapshot_parents()?.into_keys().filter_map(with_command_line).collect();
    let mut ancestors = BTreeMap::new();
    let built: Vec<Option<Row>> = listed.iter().map(|process| row(process, &mut ancestors)).collect();
    drop(ancestors);
    Some(
        built
            .into_iter()
            .zip(listed)
            .filter_map(|(built_row, process)| built_row.map(|row| (row, process.handle)))
            .collect(),
    )
}

fn rows() -> Option<Vec<Row>> {
    Some(rows_with_handles()?.into_iter().map(|(row, _)| row).collect())
}

fn age(started_at: u64, now: u64) -> String {
    let seconds = now.saturating_sub(started_at) / TICKS_PER_SECOND;
    let (days, hours, minutes, seconds) = (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60, seconds % 60);
    match (days, hours) {
        (0, 0) => format!("{minutes:02}:{seconds:02}"),
        (0, _) => format!("{hours:02}:{minutes:02}:{seconds:02}"),
        _ => format!("{days}-{hours:02}:{minutes:02}:{seconds:02}"),
    }
}

fn now_ticks() -> Option<u64> {
    let since_1970 = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    Some(SECONDS_FROM_1601_TO_1970 * TICKS_PER_SECOND + (since_1970.as_nanos() / 100) as u64)
}

fn listed(rows: &[Row], line: impl Fn(&Row) -> Option<String>) -> ProcessList {
    ProcessList { complete: true, text: rows.iter().filter_map(line).map(|line| line + "\n").collect() }
}

fn with_command(rows: &[Row]) -> ProcessList {
    listed(rows, |row| Some(format!("{} {}", row.pid, row.command)))
}

fn with_parent(rows: &[Row]) -> ProcessList {
    listed(rows, |row| Some(format!("{} {} {}", row.pid, row.parent, row.command)))
}

fn with_age(rows: &[Row], now: u64) -> ProcessList {
    listed(rows, |row| Some(format!("{} {} {} {}", row.pid, row.parent, age(row.started_at?, now), row.command)))
}

async fn rows_in_background() -> Option<Vec<Row>> {
    tokio::task::spawn_blocking(rows).await.ok().flatten()
}

pub async fn list_commands() -> Option<ProcessList> {
    Some(with_command(&rows_in_background().await?))
}

pub async fn list_commands_with_age() -> Option<ProcessList> {
    let rows = rows_in_background().await?;
    Some(with_age(&rows, now_ticks()?))
}

fn select_recent_descendants(
    root: ProcessId,
    root_exited_at: Option<u64>,
    rows: &[Row],
    now: u64,
    within: Duration,
    skip: &[&str],
) -> Vec<ProcessId> {
    let Some(root_start) = root.started_at else {
        return Vec::new();
    };
    let mut by_pid: BTreeMap<u32, &Row> = BTreeMap::new();
    for row in rows {
        by_pid.insert(row.pid, row);
    }
    let root_exit = match by_pid.get(&root.pid) {
        Some(row) if row.started_at != Some(root_start) => return Vec::new(),
        Some(row) => root_exited_at.or(row.exited_at),
        None => root_exited_at,
    };
    let mut tree: BTreeMap<u32, ProcessId> = BTreeMap::new();
    let mut queue = vec![(root.pid, root_start, root_exit)];
    while let Some((parent_pid, parent_start, parent_exit)) = queue.pop() {
        for row in rows.iter().filter(|row| row.parent == parent_pid && row.pid != root.pid) {
            let Some(child_start) = row.started_at else {
                continue;
            };
            if !verify_parent_life_window(Some(child_start), Some(parent_start), parent_exit) {
                continue;
            }
            if tree.contains_key(&row.pid) {
                continue;
            }
            tree.insert(row.pid, ProcessId { pid: row.pid, started_at: Some(child_start) });
            queue.push((row.pid, child_start, row.exited_at));
        }
    }
    let within_secs = within.as_secs();
    let mut recent: BTreeSet<u32> = BTreeSet::new();
    for (&pid, id) in &tree {
        let Some(row) = by_pid.get(&pid) else {
            continue;
        };
        let Some(started) = id.started_at else {
            continue;
        };
        let age_secs = now.saturating_sub(started) / TICKS_PER_SECOND;
        let command = row.command.split_whitespace().collect::<Vec<_>>().join(" ");
        if age_secs <= within_secs && !skip.iter().any(|pattern| command.contains(pattern)) {
            recent.insert(pid);
        }
    }
    recent
        .iter()
        .copied()
        .filter(|pid| by_pid.get(pid).is_none_or(|row| !recent.contains(&row.parent)))
        .filter_map(|pid| tree.get(&pid).copied())
        .collect()
}

pub async fn recent_descendants(root: &ProcessRoot, within: Duration, skip: &[&str]) -> Vec<ProcessRoot> {
    let owned_root = root.clone();
    let patterns: Vec<String> = skip.iter().map(|pattern| (*pattern).to_string()).collect();
    tokio::task::spawn_blocking(move || {
        let mut held = Vec::new();
        let Some((root_id, root_exit)) = pin_root_for_scan(&owned_root, &mut held) else {
            return Vec::new();
        };
        let Some(entries) = rows_with_handles() else {
            return Vec::new();
        };
        let Some(now) = now_ticks() else {
            return Vec::new();
        };
        let mut rows = Vec::with_capacity(entries.len());
        let mut handles: BTreeMap<u32, WinHandle> = BTreeMap::new();
        for (row, handle) in entries {
            handles.insert(row.pid, handle);
            rows.push(row);
        }
        let skip_refs: Vec<&str> = patterns.iter().map(String::as_str).collect();
        let selected = select_recent_descendants(root_id, root_exit, &rows, now, within, &skip_refs);
        selected
            .into_iter()
            .filter_map(|id| {
                let handle = handles.remove(&id.pid)?;
                Some(ProcessRoot { id, _handle: Some(Arc::new(handle.into_owned_handle())) })
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

pub async fn list_commands_with_parent() -> Option<ProcessList> {
    Some(with_parent(&rows_in_background().await?))
}

pub fn list_commands_with_parent_blocking(_with_env: bool) -> Option<ProcessList> {
    Some(with_parent(&rows()?))
}

fn folded(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).map(|c| if c == '/' { '\\' } else { c }).collect()
}

pub fn mentions(command: &str, dir: &str) -> bool {
    let (command, dir) = (folded(command), folded(dir));
    command.match_indices(&dir).any(|(at, _)| {
        command[at + dir.len()..].chars().next().is_none_or(|next| next == '\\' || next == '"' || next == '\'' || next.is_whitespace())
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{allow_only, git_bash};
    use super::*;
    use std::process::{Child, Command, Stdio};
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle};
    use windows_sys::Win32::System::Threading::{CreateEventW, GetCurrentProcess, PROCESS_TERMINATE, TerminateProcess};

    const HELPER: &str = "platform::process::windows::listing::tests::a_helper_process_waits";
    const HELPER_ENV: &str = "LOKA_LISTING_HELPER";
    const SLOW_HELPER: &str = "platform::process::windows::listing::tests::a_helper_process_that_takes_long_to_close";
    const SLOW_HELPER_ENV: &str = "LOKA_SLOW_LISTING_HELPER";
    const HANDLES_TO_CLOSE: usize = 2_000_000;

    struct Helper(Child);

    impl Drop for Helper {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn helper(args: &[&str]) -> Helper {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", HELPER, "--ignored"]).args(args).env(HELPER_ENV, "1");
        Helper(command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap())
    }

    #[test]
    #[ignore]
    fn a_helper_process_waits() {
        if std::env::var_os(HELPER_ENV).is_some() {
            std::thread::sleep(Duration::from_secs(30));
        }
    }

    fn rows_of(list: &ProcessList, pid: u32) -> Vec<&str> {
        list.text.lines().filter(|line| line.split(' ').next() == Some(&pid.to_string())).collect()
    }

    struct Ping {
        mark: String,
        pid: u32,
    }

    impl Drop for Ping {
        fn drop(&mut self) {
            let targets = crate::platform::process::identify_processes([self.pid]);
            crate::platform::process::terminate_checked_blocking(&targets, Duration::ZERO);
        }
    }

    fn ping_under_cmd(before: &[&str]) -> (Helper, Ping) {
        let mark = format!("-w {}", 100_000 + uuid::Uuid::new_v4().as_u128() % 800_000);
        let mut command = Command::new("cmd.exe");
        command.args(["/D", "/C"]).args(before).args(["ping.exe", "-n", "30"]).args(mark.split(' ')).arg("127.0.0.1");
        let cmd = Helper(command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            let found = rows().unwrap().into_iter().find(|row| row.command.contains(&mark) && !row.command.contains("/C"));
            if let Some(row) = found {
                return (cmd, Ping { mark, pid: row.pid });
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("ping did not start in time");
    }

    #[tokio::test]
    async fn each_listing_has_its_own_columns_in_the_order_the_parsers_expect() {
        let child = helper(&[r"C:\quests\loka-q-abc"]);
        let (pid, me) = (child.0.id(), std::process::id());
        let command = format!("\"{}\" --exact {HELPER} --ignored C:\\quests\\loka-q-abc", std::env::current_exe().unwrap().display());
        let commands = list_commands().await.unwrap();
        assert!(commands.complete);
        assert_eq!(rows_of(&commands, pid), [format!("{pid} {command}")]);
        assert_eq!(rows_of(&commands, me).len(), 1);
        for with_env in [false, true] {
            assert_eq!(rows_of(&list_commands_with_parent_blocking(with_env).unwrap(), pid), [format!("{pid} {me} {command}")]);
        }
        assert_eq!(rows_of(&list_commands_with_parent().await.unwrap(), pid), [format!("{pid} {me} {command}")]);
        let aged = list_commands_with_age().await.unwrap();
        let [row] = rows_of(&aged, pid)[..] else { panic!("one row") };
        let seconds: u64 = row.strip_prefix(&format!("{pid} {me} 00:")).unwrap().strip_suffix(&format!(" {command}")).unwrap().parse().unwrap();
        assert!(seconds < 30, "{row}");
    }

    #[tokio::test]
    async fn line_breaks_in_a_command_line_never_make_a_second_row() {
        let child = helper(&["first\r\n4242 1 00:01 second\u{85}\tthird\u{1b}"]);
        let pid = child.0.id();
        for list in [
            list_commands().await.unwrap(),
            list_commands_with_parent().await.unwrap(),
            list_commands_with_age().await.unwrap(),
        ] {
            let [row] = rows_of(&list, pid)[..] else { panic!("one row") };
            assert!(row.contains("first  4242 1 00:01 second  third "), "{row}");
            assert!(!list.text.lines().any(|line| line.starts_with("4242 1 00:01 second")));
        }
    }

    #[test]
    fn a_long_command_line_is_read_completely() {
        let long = "x".repeat(20_000);
        let child = helper(&[&long, "end"]);
        let list = list_commands_with_parent_blocking(false).unwrap();
        let [row] = rows_of(&list, child.0.id())[..] else { panic!("one row") };
        assert!(row.ends_with(&format!(" {long} end")));
    }

    #[test]
    fn a_process_that_cannot_be_opened_is_left_out() {
        let child = helper(&[]);
        allow_only(&child.0, "(A;;0x100000;;;WD)");
        if matches!(open_process_checked(child.0.id(), PROCESS_QUERY_LIMITED_INFORMATION), ProcessLookup::Found(_)) {
            eprintln!("skipped: this user may open every process");
            return;
        }
        assert!(rows_of(&list_commands_with_parent_blocking(false).unwrap(), child.0.id()).is_empty());
    }

    #[test]
    fn a_child_is_an_orphan_only_after_its_parent_exits() {
        let (mut cmd, ping) = ping_under_cmd(&[]);
        let shown = |pid: u32| rows().unwrap().into_iter().find(|row| row.pid == pid).map(|row| row.parent);
        assert_eq!(shown(ping.pid), Some(cmd.0.id()), "{}", ping.mark);
        cmd.0.kill().unwrap();
        cmd.0.wait().unwrap();
        assert!(matches!(open_process_checked(cmd.0.id(), PROCESS_QUERY_LIMITED_INFORMATION), ProcessLookup::Found(_)));
        assert_eq!(shown(ping.pid), Some(ORPHAN_PARENT), "the parent exited while its handle is still open");
        let gone = cmd.0.id();
        drop(cmd);
        assert_ne!(shown(ping.pid), Some(gone));
        assert_eq!(shown(ping.pid), Some(ORPHAN_PARENT));
    }

    #[test]
    #[ignore]
    fn a_helper_process_that_takes_long_to_close() {
        let Some(mark) = std::env::var_os(SLOW_HELPER_ENV) else { return };
        let (own, mut copy) = (unsafe { GetCurrentProcess() }, std::ptr::null_mut());
        let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        for _ in 0..HANDLES_TO_CLOSE {
            assert_ne!(unsafe { DuplicateHandle(own, event, own, &mut copy, 0, 0, DUPLICATE_SAME_ACCESS) }, 0);
        }
        let _child = helper(&["below", mark.to_str().unwrap()]);
        std::thread::sleep(Duration::from_secs(30));
    }

    fn parents_while_the_middle_one_closes() -> Option<[Option<u32>; 3]> {
        let mark = format!("loka-{}", uuid::Uuid::new_v4().simple());
        let mut command = Command::new("cmd.exe");
        command.args(["/D", "/C"]).arg(std::env::current_exe().unwrap()).args(["--exact", SLOW_HELPER, "--ignored"]);
        command.env(SLOW_HELPER_ENV, &mark).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let outer = Helper(command.spawn().unwrap());
        let deadline = Instant::now() + Duration::from_secs(60);
        let below = loop {
            if let Some(row) = rows().unwrap().into_iter().find(|row| row.command.contains(&mark)) {
                break row;
            }
            assert!(Instant::now() < deadline, "the helpers did not start in time");
            std::thread::sleep(Duration::from_millis(25));
        };
        let _ping = Ping { mark, pid: below.pid };
        let ProcessLookup::Found(middle) = open_process_checked(below.parent, PROCESS_TERMINATE | PROCESS_SYNCHRONIZE) else {
            panic!("the middle one runs");
        };
        let shown = || {
            let rows = rows().unwrap();
            [below.pid, below.parent].map(|pid| rows.iter().find(|row| row.pid == pid).map(|row| row.parent))
        };
        assert_eq!(shown(), [Some(below.parent), Some(outer.0.id())]);
        assert_ne!(unsafe { TerminateProcess(middle.0, 1) }, 0);
        loop {
            let seen = (command_line(middle.0) == CommandLine::Ending).then(shown);
            if unsafe { WaitForSingleObject(middle.0, 0) } == WAIT_OBJECT_0 {
                return None;
            }
            if let Some([child, closing]) = seen {
                return Some([child, closing, Some(outer.0.id())]);
            }
        }
    }

    #[test]
    fn a_program_whose_parent_is_just_closing_belongs_to_the_next_one_above() {
        let until = Instant::now() + Duration::from_secs(180);
        let [child, closing, outer] = loop {
            if let Some(seen) = parents_while_the_middle_one_closes() {
                break seen;
            }
            assert!(Instant::now() < until, "the middle one always closed before it could be listed");
        };
        assert_eq!((child, closing), (outer, None));
    }

    #[test]
    fn only_the_answer_of_a_closing_process_counts_as_ended() {
        assert_eq!(refused(0xC000_010A_u32 as i32), CommandLine::Ending);
        for other in [0xC000_0022_u32, 0xC000_0008, 0xC000_0005, 0xC000_0001] {
            assert_eq!(refused(other as i32), CommandLine::Unreadable, "{other:#x}");
        }
    }

    #[test]
    fn a_child_of_a_parent_that_cannot_be_opened_is_not_an_orphan() {
        let (cmd, ping) = ping_under_cmd(&[]);
        allow_only(&cmd.0, "(A;;0x1;;;WD)");
        if matches!(open_process_checked(cmd.0.id(), PROCESS_SYNCHRONIZE), ProcessLookup::Found(_)) {
            eprintln!("skipped: this user may open every process");
            return;
        }
        let shown = rows().unwrap().into_iter().find(|row| row.pid == ping.pid).map(|row| row.parent);
        assert_eq!(shown, Some(cmd.0.id()));
    }

    #[test]
    fn the_shown_parent_covers_every_case() {
        use ProcessLookup::{Denied, Found, Missing};
        const OWN: u32 = 9;
        let running = |start| Found(Ancestor { running: true, started_at: start, parent: Some(40) });
        let exited = |start, parent| Found(Ancestor { running: false, started_at: start, parent });
        for (name, recorded, child, parent, above, shown) in [
            ("running", 50, Some(20), running(Some(10)), Missing, 50),
            ("running, same tick", 50, Some(20), running(Some(20)), Missing, 50),
            ("newer than the child", 50, Some(20), running(Some(21)), Missing, ORPHAN_PARENT),
            ("gone", 50, Some(20), Missing, Missing, ORPHAN_PARENT),
            ("gone, child unknown", 50, None, Missing, Missing, ORPHAN_PARENT),
            ("denied", 50, Some(20), Denied, Missing, 50),
            ("start unknown", 50, Some(20), running(None), Missing, 50),
            ("child unknown", 50, None, running(Some(10)), Missing, 50),
            ("no parent", 0, Some(20), Missing, Missing, 0),
            ("exited under a running one", 50, Some(20), exited(Some(10), Some(40)), running(Some(5)), 40),
            ("exited, the next is gone", 50, Some(20), exited(Some(10), Some(40)), Missing, ORPHAN_PARENT),
            ("exited, the next is newer", 50, Some(20), exited(Some(10), Some(40)), running(Some(11)), ORPHAN_PARENT),
            ("exited, the next is denied", 50, Some(20), exited(Some(10), Some(40)), Denied, 50),
            ("exited, the next start unknown", 50, Some(20), exited(Some(10), Some(40)), running(None), 50),
            ("exited, no parent above", 50, Some(20), exited(Some(10), Some(0)), Missing, ORPHAN_PARENT),
            ("exited, parent unknown", 50, Some(20), exited(Some(10), None), Missing, 50),
            ("exited, newer than the child", 50, Some(20), exited(Some(21), Some(40)), running(Some(5)), ORPHAN_PARENT),
            ("exited, start unknown", 50, Some(20), exited(None, Some(40)), running(Some(5)), 50),
            ("our own child", OWN, Some(20), running(Some(10)), Missing, OWN),
            ("only we are left above", 50, Some(20), exited(Some(10), Some(OWN)), running(Some(5)), ORPHAN_PARENT),
        ] {
            let look_up = |pid: u32| if pid == recorded { parent.clone() } else { above.clone() };
            assert_eq!(shown_parent(recorded, child, OWN, look_up), shown, "{name}");
        }
        let endless = |pid: u32| exited(Some(10), Some(pid + 1));
        assert_eq!(shown_parent(50, Some(20), OWN, endless), 50, "an endless chain");
    }

    struct Marked(String);

    impl Marked {
        fn rows(&self) -> Vec<Row> {
            rows().unwrap().into_iter().filter(|row| row.command.contains(&self.0)).collect()
        }
    }

    #[test]
    fn a_git_bash_program_belongs_to_the_nearest_shell_that_still_runs() {
        let Some(bash) = git_bash() else {
            eprintln!("skipped: Git Bash is not installed");
            return;
        };
        let marked = Marked(format!("30.{}", 100_000 + uuid::Uuid::new_v4().as_u128() % 800_000));
        let mut bystander_cmd = Command::new("cmd.exe");
        bystander_cmd
            .args(["/d", "/c", &format!("ping -n 60 127.0.0.1 >nul & rem {}", marked.0)])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (mut bystander, _bystander_guard) = crate::platform::process::ProcessTreeGuard::spawn_std(&mut bystander_cmd).unwrap();

        let script = format!("bash -c 'sleep {}; true'; true", marked.0);
        let mut command = Command::new(bash);
        command.args(["-c", &script]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let (shell_child, shell_guard) = crate::platform::process::ProcessTreeGuard::spawn_std(&mut command).unwrap();
        let shell = Helper(shell_child);
        let is_sleep = |row: &Row| !row.command.contains("true");
        let in_shell = |row: &Row| shell_guard.contains_pid(row.pid);
        let deadline = Instant::now() + Duration::from_secs(20);
        let sleep = loop {
            let found: Vec<Row> = marked.rows().into_iter().filter(|row| in_shell(row) && is_sleep(row)).collect();
            if let [row] = &found[..] {
                break row.pid;
            }
            assert!(Instant::now() < deadline, "sleep did not start in time");
            std::thread::sleep(Duration::from_millis(50));
        };
        let ProcessLookup::Found(handle) = open_process_checked(sleep, PROCESS_QUERY_LIMITED_INFORMATION) else {
            panic!("sleep must be readable");
        };
        let recorded = recorded_parent(handle.0).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while crate::platform::process::is_process_alive(recorded) {
            assert!(Instant::now() < deadline, "Git Bash left no exited process in between");
            std::thread::sleep(Duration::from_millis(20));
        }
        let family: Vec<Row> = marked.rows().into_iter().filter(in_shell).collect();
        let parent_of = |pid: u32| family.iter().find(|row| row.pid == pid).map(|row| row.parent);
        let mut chain = vec![sleep];
        while let Some(parent) = parent_of(chain[chain.len() - 1]).filter(|_| chain[chain.len() - 1] != shell.0.id()) {
            chain.push(parent);
        }
        assert_eq!(chain.last(), Some(&shell.0.id()), "{chain:?}");
        assert!(chain.len() >= 4, "sleep, the inner shell and the outer shells: {chain:?}");
        let shell_pids: Vec<u32> = family.iter().filter(|row| !is_sleep(row)).map(|row| row.pid).collect();
        let targets = crate::platform::process::identify_processes(shell_pids);
        crate::platform::process::terminate_checked_blocking(&targets, Duration::ZERO);
        let deadline = Instant::now() + Duration::from_secs(5);
        while marked.rows().into_iter().filter(in_shell).any(|row| row.parent != ORPHAN_PARENT) {
            assert!(Instant::now() < deadline, "sleep is an orphan once no shell runs");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(marked.rows().into_iter().filter(in_shell).map(|row| row.pid).collect::<Vec<_>>(), [sleep]);
        assert!(bystander.try_wait().unwrap().is_none(), "bystander sharing marker text must not be stopped");
        drop(shell_guard);
        drop(shell);
        assert!(bystander.try_wait().unwrap().is_none(), "bystander sharing marker text must survive guard drop");
    }

    #[test]
    fn a_git_bash_program_is_found_by_the_tmp_form_of_its_folder() {
        let Some(bash) = git_bash() else {
            eprintln!("skipped: Git Bash is not installed");
            return;
        };
        let name = format!("loka-q-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let dir = std::env::temp_dir().join(&name);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("log"), "").unwrap();
        let marked = Marked(name);
        let mut command = Command::new(bash);
        command
            .args(["-c", r#"tail -f "$(cygpath -u "$LOKA_DIR")/log"; true"#])
            .env("LOKA_DIR", &dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (shell_child, shell_guard) = crate::platform::process::ProcessTreeGuard::spawn_std(&mut command).unwrap();
        let shell = Helper(shell_child);
        let deadline = Instant::now() + Duration::from_secs(20);
        let seen = loop {
            let tails: Vec<Row> = marked
                .rows()
                .into_iter()
                .filter(|row| shell_guard.contains_pid(row.pid) && row.command.contains("-f "))
                .collect();
            if let [tail] = &tails[..] {
                break tail.command.clone();
            }
            assert!(Instant::now() < deadline, "tail did not start in time");
            std::thread::sleep(Duration::from_millis(50));
        };
        let forms = crate::platform::path_aliases(&dir);
        drop(marked);
        shell_guard.terminate_force();
        drop(shell_guard);
        drop(shell);
        let mut removed = false;
        for _ in 0..50 {
            if std::fs::remove_dir_all(&dir).is_ok() {
                removed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(removed, "failed to remove {}", dir.display());
        println!("Git Bash wrote: {seen}");
        assert!(forms.iter().any(|form| mentions(&seen, &form.display().to_string())), "{seen}: {forms:?}");
    }

    #[test]
    fn ages_are_written_the_way_ps_writes_them() {
        for (seconds, text) in [
            (0, "00:00"),
            (59, "00:59"),
            (61, "01:01"),
            (3_599, "59:59"),
            (3_600, "01:00:00"),
            (86_399, "23:59:59"),
            (86_400, "1-00:00:00"),
            (12 * 86_400 + 3_723, "12-01:02:03"),
        ] {
            assert_eq!(age(1_000, 1_000 + seconds * TICKS_PER_SECOND), text);
        }
        assert_eq!(age(2_000, 1_000), "00:00", "a clock that went back");
    }

    #[test]
    fn the_age_clock_and_process_start_times_count_from_the_same_moment() {
        let before = now_ticks().unwrap();
        let child = helper(&[]);
        let started = crate::platform::process::process_start(child.0.id()).unwrap();
        let after = now_ticks().unwrap();
        let slack = TICKS_PER_SECOND;
        assert!((before - slack..=after + slack).contains(&started), "{before} {started} {after}");
    }

    #[test]
    fn a_folder_is_recognised_with_either_slash_and_in_any_case() {
        let dir = r"C:\Users\Zoë Ünal\Temp\loka-q-0123456789ab";
        for command in [
            r"node C:\Users\Zoë Ünal\Temp\loka-q-0123456789ab\server.js",
            r"node C:/Users/Zoë Ünal/Temp/loka-q-0123456789ab/server.js",
            r"node c:\users\ZOË ünal\TEMP\LOKA-Q-0123456789AB",
            r#"node "C:\Users\Zoë Ünal\Temp\loka-q-0123456789ab" --port 1"#,
            r"node 'C:\Users/Zoë Ünal/Temp\loka-q-0123456789ab'",
            r"node --data=C:\Users\Zoë Ünal\Temp\loka-q-0123456789ab --port 1",
        ] {
            assert!(mentions(command, dir), "{command}");
            assert!(mentions(command, &dir.replace('\\', "/")), "{command}");
        }
        for command in [
            r"node C:\Users\Zoë Ünal\Temp\loka-q-0123456789abcd\server.js",
            r"node C:\Users\Zoë Ünal\Temp\loka-q-0123456789ab.old",
            r"node C:\Users\Zoë Ünal\Temp\loka-q-ffffffffffff",
            "node",
        ] {
            assert!(!mentions(command, dir), "{command}");
        }
    }

    #[test]
    fn a_running_program_is_found_by_every_spelling_of_its_folder() {
        let name = format!("loka-q-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let dir = std::env::temp_dir().join(&name);
        std::fs::create_dir(&dir).unwrap();
        let mut forms: Vec<String> = vec![dir.display().to_string(), dir.display().to_string().replace('\\', "/")];
        forms.extend(crate::platform::path_aliases(&dir).iter().map(|path| path.display().to_string()));
        forms.push(std::fs::canonicalize(&dir).unwrap().display().to_string());
        let running: Vec<Helper> = forms.iter().map(|form| helper(&[form])).collect();
        let neighbour = helper(&[&format!("{}cd", dir.display())]);
        let list = list_commands_with_parent_blocking(false).unwrap();
        let known = |pid: u32| {
            let [row] = rows_of(&list, pid)[..] else { panic!("one row") };
            forms.iter().any(|form| mentions(row, form))
        };
        let found: Vec<bool> = running.iter().map(|child| known(child.0.id())).collect();
        let neighbour_found = known(neighbour.0.id());
        drop((running, neighbour));
        std::fs::remove_dir(&dir).unwrap();
        assert!(forms.iter().any(|form| form.starts_with(r"\\?\")) && forms.iter().any(|form| form.starts_with("/c/")), "{forms:?}");
        assert!(found.iter().all(|found| *found), "{forms:?} {found:?}");
        assert!(!neighbour_found);
    }

    #[test]
    fn select_recent_descendants_binds_row_started_at_and_rejects_reused_links() {
        let now = 250 * TICKS_PER_SECOND;
        let root = ProcessId { pid: 100, started_at: Some(245 * TICKS_PER_SECOND) };
        let rows = vec![
            Row { pid: 101, parent: 100, started_at: Some(246 * TICKS_PER_SECOND), exited_at: None, command: "node build.js".into() },
            Row { pid: 102, parent: 101, started_at: Some(247 * TICKS_PER_SECOND), exited_at: None, command: "node worker.js".into() },
            Row { pid: 103, parent: 100, started_at: Some(248 * TICKS_PER_SECOND), exited_at: None, command: "loka-agent.exe  mcp".into() },
            Row { pid: 105, parent: 100, started_at: Some(243 * TICKS_PER_SECOND), exited_at: None, command: "older-than-root.exe".into() },
            Row { pid: 106, parent: 999, started_at: Some(249 * TICKS_PER_SECOND), exited_at: None, command: "unrelated-newer.exe".into() },
            Row { pid: 107, parent: 100, started_at: None, exited_at: None, command: "unknown-start.exe".into() },
        ];
        let picked = select_recent_descendants(
            root,
            None,
            &rows,
            now,
            Duration::from_secs(10),
            crate::platform::CODEX_INTERRUPT_KEEP,
        );
        assert_eq!(picked, vec![ProcessId { pid: 101, started_at: Some(246 * TICKS_PER_SECOND) }]);
        let aged_out = select_recent_descendants(
            root,
            None,
            &rows,
            300 * TICKS_PER_SECOND,
            Duration::from_secs(10),
            crate::platform::CODEX_INTERRUPT_KEEP,
        );
        assert!(aged_out.is_empty());

        let replaced_rows = vec![
            Row { pid: 100, parent: 999, started_at: Some(248 * TICKS_PER_SECOND), exited_at: None, command: "replacement.exe".into() },
            Row { pid: 300, parent: 100, started_at: Some(249 * TICKS_PER_SECOND), exited_at: None, command: "unrelated-child.exe".into() },
        ];
        assert!(select_recent_descendants(
            root,
            None,
            &replaced_rows,
            now,
            Duration::from_secs(10),
            crate::platform::CODEX_INTERRUPT_KEEP,
        )
        .is_empty());

        let exited_mid_rows = vec![
            Row { pid: 100, parent: 0, started_at: Some(245 * TICKS_PER_SECOND), exited_at: None, command: "root.exe".into() },
            Row { pid: 101, parent: 100, started_at: Some(246 * TICKS_PER_SECOND), exited_at: Some(247 * TICKS_PER_SECOND), command: "loka-agent.exe mcp".into() },
            Row { pid: 102, parent: 101, started_at: Some(247 * TICKS_PER_SECOND), exited_at: None, command: "valid-child.exe".into() },
            Row { pid: 300, parent: 101, started_at: Some(248 * TICKS_PER_SECOND), exited_at: None, command: "post-exit-unrelated.exe".into() },
        ];
        let after_exit = select_recent_descendants(
            root,
            None,
            &exited_mid_rows,
            now,
            Duration::from_secs(10),
            crate::platform::CODEX_INTERRUPT_KEEP,
        );
        assert_eq!(after_exit, vec![ProcessId { pid: 102, started_at: Some(247 * TICKS_PER_SECOND) }]);
    }

    #[test]
    fn listing_every_process_is_fast() {
        let limit = Duration::from_millis(100);
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut fastest = Duration::MAX;
        let mut count = 0;
        while fastest >= limit && Instant::now() < deadline {
            let started = Instant::now();
            count = rows().unwrap().len();
            fastest = fastest.min(started.elapsed());
        }
        eprintln!("listed {count} processes in {fastest:?}");
        assert!(fastest < limit, "{count} processes took {fastest:?}");
    }
}
