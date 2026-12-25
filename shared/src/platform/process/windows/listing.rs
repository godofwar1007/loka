use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{
    HANDLE, STATUS_BUFFER_OVERFLOW, STATUS_BUFFER_TOO_SMALL, STATUS_INFO_LENGTH_MISMATCH, UNICODE_STRING, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Threading::{PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject};

use super::{
    NtQueryInformationProcess, open_process_checked, process_start_from_handle, recorded_parent, snapshot_parents,
};
use crate::platform::process::{ProcessList, ProcessLookup};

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

fn command_line(handle: HANDLE) -> Option<String> {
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
            return text_in(&buffer, needed as usize);
        }
        if ![STATUS_INFO_LENGTH_MISMATCH, STATUS_BUFFER_TOO_SMALL, STATUS_BUFFER_OVERFLOW].contains(&status) {
            return None;
        }
        size = (needed as usize).max(capacity * 2);
    }
    None
}

fn on_one_line(command: &str) -> String {
    command.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

fn running_parent(pid: u32) -> ProcessLookup<Option<u64>> {
    match open_process_checked(pid, PROCESS_SYNCHRONIZE) {
        ProcessLookup::Found(handle) if unsafe { WaitForSingleObject(handle.0, 0) } == WAIT_OBJECT_0 => ProcessLookup::Missing,
        ProcessLookup::Found(handle) => ProcessLookup::Found(process_start_from_handle(handle.0)),
        ProcessLookup::Denied => ProcessLookup::Denied,
        ProcessLookup::Missing => ProcessLookup::Missing,
    }
}

fn shown_parent(recorded: u32, child_start: Option<u64>, parent: &ProcessLookup<Option<u64>>) -> u32 {
    match (parent, child_start) {
        _ if recorded == 0 => 0,
        (ProcessLookup::Missing, _) => ORPHAN_PARENT,
        (ProcessLookup::Found(Some(parent_start)), Some(child_start)) if *parent_start > child_start => ORPHAN_PARENT,
        _ => recorded,
    }
}

fn row(pid: u32, parents: &mut BTreeMap<u32, ProcessLookup<Option<u64>>>) -> Option<Row> {
    let ProcessLookup::Found(handle) = open_process_checked(pid, PROCESS_QUERY_LIMITED_INFORMATION) else {
        return None;
    };
    let command = on_one_line(&command_line(handle.0)?);
    let started_at = process_start_from_handle(handle.0);
    let recorded = recorded_parent(handle.0)?;
    let parent = parents.entry(recorded).or_insert_with(|| running_parent(recorded));
    Some(Row { pid, parent: shown_parent(recorded, started_at, parent), started_at, command })
}

fn rows() -> Option<Vec<Row>> {
    let mut parents = BTreeMap::new();
    Some(snapshot_parents()?.into_keys().filter_map(|pid| row(pid, &mut parents)).collect())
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
    use super::super::tests::allow_only;
    use super::*;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    const HELPER: &str = "platform::process::windows::listing::tests::a_helper_process_waits";
    const HELPER_ENV: &str = "LOKA_LISTING_HELPER";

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
        for (recorded, child, parent, shown) in [
            (50, Some(20), Found(Some(10)), 50),
            (50, Some(20), Found(Some(20)), 50),
            (50, Some(20), Found(Some(21)), ORPHAN_PARENT),
            (50, Some(20), Missing, ORPHAN_PARENT),
            (50, None, Missing, ORPHAN_PARENT),
            (50, Some(20), Denied, 50),
            (50, Some(20), Found(None), 50),
            (50, None, Found(Some(10)), 50),
            (0, Some(20), Missing, 0),
        ] {
            assert_eq!(shown_parent(recorded, child, &parent), shown, "{recorded} {child:?} {parent:?}");
        }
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
    fn listing_every_process_is_fast() {
        let mut fastest = Duration::MAX;
        let mut count = 0;
        for _ in 0..5 {
            let started = Instant::now();
            count = rows().unwrap().len();
            fastest = fastest.min(started.elapsed());
        }
        eprintln!("listed {count} processes in {fastest:?}");
        assert!(fastest < Duration::from_millis(100), "{count} processes took {fastest:?}");
    }
}
