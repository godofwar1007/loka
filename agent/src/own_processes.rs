use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use loka_shared::platform::process::{ProcessId, identify_processes};

pub const SUBCOMMAND: &str = "stop";

pub fn launcher(temp_dir: &Path) -> Option<String> {
    let dir = temp_dir.to_str()?;
    if !dir.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c)) || owned_dir(temp_dir).is_none() {
        return None;
    }
    Some(format!("{} {SUBCOMMAND} {dir}", crate::cli::launcher_exe()?))
}

pub fn excluded_commands(launcher: &str) -> Vec<String> {
    vec![launcher.to_string(), format!("{launcher}:*"), format!("{launcher} *")]
}

pub fn note(launcher: &str) -> String {
    format!(
        "Stopping your own processes:\n\
- A process you started in an earlier command (a test database, dev server or watcher) cannot be stopped with kill or pkill from a later command, because each command runs in its own sandbox.\n\
- Stop it with `{launcher} <pid> ...` or `{launcher} --port <port>`, and run `{launcher}` with nothing after it to list the processes this session started. Write it out in full as a command on its own, with no pipe, `&&`, `;` or `cd`.\n\
- It only reaches processes this session started, never other sessions' or the person's own, so it needs no approval. Stop what you started once you no longer need it."
    )
}

pub(crate) fn owned_dir(dir: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let name = dir.file_name()?.to_str()?;
    let hex = name.strip_prefix(crate::cli::QUEST_TEMP_PREFIX).or_else(|| name.strip_prefix(crate::cli::SESSION_TEMP_PREFIX))?;
    if hex.len() != 12 || !hex.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()) {
        return None;
    }
    let meta = std::fs::symlink_metadata(dir).ok()?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } {
        return None;
    }
    crate::cli::private_temp_owner(dir)?;
    Some(dir.to_path_buf())
}

fn spellings(dir: &Path) -> Vec<String> {
    crate::cli::both_spellings(dir).iter().map(|path| path.to_string_lossy().into_owned()).collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    pid: u32,
    parent: u32,
    text: String,
}

fn rows(listing: &str) -> Vec<Row> {
    listing
        .lines()
        .filter_map(|line| {
            let (pid, rest) = line.trim_start().split_once(char::is_whitespace)?;
            let (parent, text) = rest.trim_start().split_once(char::is_whitespace).unwrap_or((rest.trim_start(), ""));
            Some(Row { pid: pid.parse().ok()?, parent: parent.parse().ok()?, text: text.to_string() })
        })
        .collect()
}

fn ancestors(rows: &[Row], from: u32) -> BTreeSet<u32> {
    let parents: BTreeMap<u32, u32> = rows.iter().map(|row| (row.pid, row.parent)).collect();
    let mut seen = BTreeSet::from([from]);
    let mut at = from;
    while let Some(&parent) = parents.get(&at) {
        if parent <= 1 || !seen.insert(parent) {
            break;
        }
        at = parent;
    }
    seen
}

fn owned(rows: &[Row], dirs: &[String], own: u32) -> BTreeSet<u32> {
    let protected = ancestors(rows, own);
    rows.iter()
        .filter(|row| row.pid > 1 && !protected.contains(&row.pid))
        .filter(|row| dirs.iter().any(|dir| crate::quest_storage::mentions(&row.text, dir)))
        .map(|row| row.pid)
        .collect()
}

fn with_descendants(rows: &[Row], picked: &BTreeSet<u32>, allowed: &BTreeSet<u32>) -> BTreeSet<u32> {
    let mut all = picked.clone();
    let mut pending: Vec<u32> = picked.iter().copied().collect();
    while let Some(parent) = pending.pop() {
        for row in rows.iter().filter(|row| row.parent == parent && allowed.contains(&row.pid)) {
            if all.insert(row.pid) {
                pending.push(row.pid);
            }
        }
    }
    all
}

enum Target {
    Pid(u32),
    Port(u16),
}

fn targets(args: &[String]) -> Result<Vec<Target>, String> {
    let mut found = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let port = match arg.strip_prefix("--port=") {
            Some(value) => Some(value.to_string()),
            None if arg == "--port" => Some(args.next().ok_or("--port needs a port number")?.clone()),
            None => None,
        };
        match port {
            Some(value) => found.push(Target::Port(value.parse().map_err(|_| format!("`{value}` is not a port number"))?)),
            None => found.push(Target::Pid(arg.parse().map_err(|_| format!("`{arg}` is not a process id; pass process ids or --port <port>"))?)),
        }
    }
    Ok(found)
}

fn listing(with_env: bool) -> Option<String> {
    let flags = if with_env { "axewwo" } else { "axwwo" };
    let output = Command::new("/bin/ps").args([flags, "pid=,ppid=,command="]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    (output.status.success() && !output.stdout.is_empty()).then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn listeners(port: u16) -> Vec<u32> {
    let lsof = ["/usr/sbin/lsof", "/usr/bin/lsof"].into_iter().find(|path| Path::new(path).is_file());
    let Some(lsof) = lsof else {
        return Vec::new();
    };
    let Ok(output) = Command::new(lsof).args(["-nP", "-t", &format!("-iTCP:{port}"), "-sTCP:LISTEN"]).stdin(Stdio::null()).stderr(Stdio::null()).output() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout).lines().filter_map(|line| line.trim().parse().ok()).collect()
}

fn alive(pid: u32) -> bool {
    loka_shared::platform::process::is_process_alive(pid)
}

fn signal(pids: &BTreeSet<u32>, known: &[ProcessId], wait: Duration) -> Vec<u32> {
    let targets: Vec<ProcessId> = known.iter().copied().filter(|process| pids.contains(&process.pid)).collect();
    let mut left = loka_shared::platform::process::terminate_checked_blocking(&targets, wait);
    left.extend(pids.iter().copied().filter(|pid| targets.iter().all(|process| process.pid != *pid) && alive(*pid)));
    left
}

pub fn gate(args: &[String]) -> i32 {
    match run(args) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("stop: {message}");
            2
        }
    }
}

fn run(args: &[String]) -> Result<i32, String> {
    let [dir, rest @ ..] = args else {
        return Err("missing the session folder".into());
    };
    let dir = owned_dir(Path::new(dir)).ok_or("this is not a Loka session folder of this user")?;
    let dirs = spellings(&dir);
    let wanted = targets(rest)?;
    let env_rows = rows(&listing(true).ok_or("could not list processes")?);
    let mine = owned(&env_rows, &dirs, std::process::id());
    let known = identify_processes(mine.iter().copied());
    if wanted.is_empty() {
        let plain = rows(&listing(false).unwrap_or_default());
        if mine.is_empty() {
            println!("No processes of this session are running.");
        }
        for row in plain.iter().filter(|row| mine.contains(&row.pid)) {
            println!("{} {}", row.pid, row.text);
        }
        return Ok(0);
    }
    let mut picked = BTreeSet::new();
    let mut refused = false;
    for target in wanted {
        let (label, pids) = match target {
            Target::Pid(pid) => (format!("process {pid}"), vec![pid]),
            Target::Port(port) => (format!("port {port}"), listeners(port)),
        };
        if pids.is_empty() {
            println!("Nothing is running for {label}.");
            continue;
        }
        for pid in pids {
            if mine.contains(&pid) {
                picked.insert(pid);
            } else if alive(pid) {
                refused = true;
                println!("Left process {pid} alone: this session did not start it.");
            } else {
                println!("Nothing is running for {label}.");
            }
        }
    }
    if picked.is_empty() {
        return Ok(if refused { 1 } else { 0 });
    }
    let all = with_descendants(&env_rows, &picked, &mine);
    let left = signal(&all, &known, Duration::from_secs(3));
    for pid in &all {
        if !left.contains(pid) {
            println!("Stopped {pid}.");
        }
    }
    for pid in &left {
        println!("Could not stop {pid}.");
    }
    Ok(if refused || !left.is_empty() { 1 } else { 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = "/tmp/loka-q-0123456789ab";

    fn listing() -> Vec<Row> {
        rows(&[
            "  50     1 /usr/local/bin/claude -p TMPDIR=/tmp/loka-q-0123456789ab",
            "  60    50 /bin/zsh -c loka-agent stop TMPDIR=/tmp/loka-q-0123456789ab/claude-501",
            "  70    60 loka-agent stop /tmp/loka-q-0123456789ab TMPDIR=/tmp/loka-q-0123456789ab/claude-501",
            " 101     1 postgres -D /tmp/loka-q-0123456789ab/pg -p 55432",
            " 102   101 postgres: checkpointer TMPDIR=/tmp/loka-q-0123456789ab/claude-501",
            " 103   101 postgres: logger",
            " 201     1 node server.js TMPDIR=/tmp/loka-q-ffffffffffff/claude-501",
            " 202     1 node server.js TMPDIR=/tmp/loka-q-0123456789abcd",
            " 301     1 postgres -D /Users/a/pg TMPDIR=/var/folders/xy/T/",
            "   1     0 /sbin/launchd",
        ]
        .join("\n"))
    }

    #[test]
    fn only_this_sessions_processes_are_its_own_and_never_the_cli_running_the_stop() {
        let mine = owned(&listing(), &[DIR.to_string()], 70);
        assert_eq!(mine, BTreeSet::from([101, 102]), "never another session's, a longer folder name, the person's own or the claude and shell above this command");
    }

    #[test]
    fn stopping_a_server_takes_its_own_children_but_nothing_else() {
        let rows = listing();
        let mine = owned(&rows, &[DIR.to_string()], 70);
        assert_eq!(with_descendants(&rows, &BTreeSet::from([101]), &mine), BTreeSet::from([101, 102]));
    }

    #[test]
    fn stop_ends_a_process_this_session_started() {
        let id = uuid::Uuid::new_v4();
        let dir = std::env::temp_dir().join(crate::cli::quest_temp_name(id));
        std::fs::create_dir_all(&dir).unwrap();
        crate::cli::mark_private_temp_owner(&dir, id, &dir).unwrap();
        std::fs::write(dir.join("log"), "").unwrap();
        let mut child = Command::new("tail").arg("-f").arg(dir.join("log")).stdin(Stdio::null()).spawn().unwrap();
        let pid = child.id();
        let started = identify_processes([pid]);
        let ended = std::thread::spawn(move || child.wait().unwrap());
        let code = run(&[dir.to_string_lossy().into_owned(), pid.to_string()]);
        for _ in 0..40 {
            if ended.is_finished() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let stopped = ended.is_finished();
        loka_shared::platform::process::terminate_checked_blocking(&started, Duration::from_millis(100));
        ended.join().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(code, Ok(0));
        assert!(stopped);
    }

    #[test]
    fn stop_leaves_a_reused_pid_alone_and_reports_one_it_could_not_identify() {
        let mut child = Command::new("sleep").arg("30").stdin(Stdio::null()).spawn().unwrap();
        let pids = BTreeSet::from([child.id()]);
        let mut known = identify_processes([child.id()]);
        known[0].started_at = known[0].started_at.map(|started| started + 1);
        assert!(signal(&pids, &known, Duration::from_millis(50)).is_empty());
        assert!(child.try_wait().unwrap().is_none(), "another process now has this id");
        assert_eq!(signal(&pids, &[], Duration::from_millis(50)), vec![child.id()]);
        assert!(child.try_wait().unwrap().is_none());
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn targets_are_process_ids_or_ports() {
        let parsed = targets(&["42".into(), "--port".into(), "5432".into(), "--port=8080".into()]).unwrap();
        assert!(matches!(parsed[..], [Target::Pid(42), Target::Port(5432), Target::Port(8080)]));
        assert!(targets(&["node".into()]).is_err());
        assert!(targets(&["--port".into()]).is_err());
    }

    #[test]
    fn only_a_marked_session_folder_of_this_user_gets_a_stop_command() {
        let root = Root(std::env::temp_dir().join(format!("loka-stop-test-{}", uuid::Uuid::new_v4().simple())));
        std::fs::create_dir_all(root.path()).unwrap();
        let id = uuid::Uuid::new_v4();
        let dir = root.path().join(crate::cli::quest_temp_name(id));
        std::fs::create_dir(&dir).unwrap();
        assert!(owned_dir(&dir).is_none(), "an unmarked folder is not a session folder");
        crate::cli::mark_private_temp_owner(&dir, id, Path::new("/runner")).unwrap();
        assert_eq!(owned_dir(&dir), Some(dir.clone()));
        let other = root.path().join(crate::cli::quest_temp_name(uuid::Uuid::new_v4()));
        std::fs::create_dir(&other).unwrap();
        crate::cli::mark_private_temp_owner(&other, id, Path::new("/runner")).unwrap();
        assert!(owned_dir(&other).is_none(), "a marker naming another session does not count");
        assert!(owned_dir(&root.path().join("loka-q-short")).is_none());
        if let Some(launcher) = launcher(&dir) {
            assert!(launcher.ends_with(&format!(" stop {}", dir.display())));
        }
    }

    struct Root(PathBuf);

    impl Root {
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
