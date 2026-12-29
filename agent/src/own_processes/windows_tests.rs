use super::*;
use crate::cli::{kill_recent_descendants, ProcessRoot};
use crate::quest_storage::{dir_size, in_use, orphans_under, pids_under, process_listing, activate, quest_run_ended, spellings as folder_spellings, stop_processes_in, Layout};
use loka_shared::platform::process::{is_process_alive, parent_pid, terminate_checked_blocking, ProcessTreeGuard};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const NAME: &str = "own_processes::windows_tests::plays_its_part";
const PART: &str = "TEST_PROCESS_PART";
const REPORT_TO: &str = "TEST_REPORT_TO";
const LONG: Duration = Duration::from_secs(60);
const PATIENCE: Duration = Duration::from_secs(40);

#[test]
fn plays_its_part() {
    let Ok(part) = std::env::var(PART) else { return };
    let words: Vec<String> = std::env::args().skip_while(|arg| arg != "--nocapture").skip(1).collect();
    let report = |text: String| {
        let mut stream = TcpStream::connect(std::env::var(REPORT_TO).unwrap()).unwrap();
        writeln!(stream, "{text}").unwrap();
        stream
    };
    let me = std::process::id();
    match part.as_str() {
        "waits" => {
            let _open = report(format!("pid={me}"));
            std::thread::sleep(LONG);
        }
        "has a child" => {
            let child = command("quiet", &words).spawn().unwrap().id();
            let _open = report(format!("pid={me} pid={child}"));
            std::thread::sleep(LONG);
        }
        "leaves a child" => {
            let child = command("quiet", &words).spawn().unwrap().id();
            report(format!("pid={child}"));
        }
        "starts tool servers" => {
            let started: Vec<String> = words
                .iter()
                .map(|program| {
                    let mut server = Command::new(program);
                    server.args(["mcp", "--exact", NAME, "--nocapture"]).env(PART, "quiet");
                    format!("pid={}", server.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap().id())
                })
                .collect();
            let _open = report(format!("pid={me} {}", started.join(" ")));
            std::thread::sleep(LONG);
        }
        "listens" => {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let _open = report(format!("pid={me} port={}", listener.local_addr().unwrap().port()));
            std::thread::sleep(LONG);
        }
        "asks what it owns" => {
            let mine = owned(&rows(&listing(true).unwrap()), &spellings(Path::new(&words[0])), me);
            let mine: Vec<String> = mine.iter().map(|pid| format!("pid={pid}")).collect();
            report(format!("above={} {}", parent_pid(me).unwrap(), mine.join(" ")));
        }
        "asks from below" => {
            command("asks what it owns", &words).spawn().unwrap().wait().unwrap();
        }
        "interrupts a command" => {
            let log = Log::default();
            let writer = log.clone();
            tracing_subscriber::fmt().with_writer(move || writer.clone()).with_ansi(false).init();
            let mut server = Helper::start("has a child", &["interrupted".to_string()]);
            tokio::runtime::Runtime::new().unwrap().block_on(kill_recent_descendants(server.root(), LONG, &["no such program"]));
            assert!(!is_process_alive(server.pids[1]) && server.runs());
            let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
            report(text.replace('\n', " "));
        }
        "quiet" => std::thread::sleep(LONG),
        other => panic!("no such part: {other}"),
    }
}

fn command(part: &str, words: &[String]) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", NAME, "--nocapture"]).args(words).env(PART, part);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    command
}

fn first_line(server: &TcpListener) -> (String, TcpStream) {
    server.set_nonblocking(true).unwrap();
    let until = Instant::now() + PATIENCE;
    let stream = loop {
        match server.accept() {
            Ok((stream, _)) => break stream,
            Err(error) => assert!(error.kind() == ErrorKind::WouldBlock && Instant::now() < until, "the helper did not report: {error}"),
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(PATIENCE)).unwrap();
    let mut line = String::new();
    BufReader::new(stream.try_clone().unwrap()).read_line(&mut line).unwrap();
    (line, stream)
}

fn wait_until_ended(child: &mut Child) {
    let until = Instant::now() + PATIENCE;
    while child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < until, "process {} did not end", child.id());
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn numbers(line: &str, name: &str) -> Vec<u32> {
    line.split_whitespace().filter_map(|word| word.strip_prefix(name)?.parse().ok()).collect()
}

struct Helper {
    child: Child,
    pids: Vec<u32>,
    line: String,
    _open: TcpStream,
    _guard: ProcessTreeGuard,
}

impl Helper {
    fn start(part: &str, words: &[String]) -> Self {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut cmd = command(part, words);
        cmd.env(REPORT_TO, server.local_addr().unwrap().to_string());
        let (child, _guard) = ProcessTreeGuard::spawn_std(&mut cmd).unwrap();
        let (line, _open) = first_line(&server);
        Self { child, pids: numbers(&line, "pid="), line, _open, _guard }
    }

    fn runs(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }

    fn root(&self) -> ProcessRoot {
        identify_processes([self.child.id()])[0].into()
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        self._guard.terminate_force();
        let deadline = Instant::now() + Duration::from_secs(5);
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

struct Folder(PathBuf, uuid::Uuid);

impl Folder {
    fn new() -> Self {
        let id = uuid::Uuid::new_v4();
        let dir = std::env::temp_dir().join(crate::cli::quest_temp_name(id));
        std::fs::create_dir(&dir).unwrap();
        crate::cli::mark_private_temp_owner(&dir, id, &dir).unwrap();
        Self(dir, id)
    }

    fn text(&self) -> String {
        self.0.display().to_string()
    }

    fn slashed(&self) -> String {
        self.text().replace('\\', "/")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let until = Instant::now() + Duration::from_secs(10);
        while std::fs::remove_dir_all(&self.0).is_err() && self.0.exists() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

#[tokio::test]
async fn a_leftover_program_is_stopped_in_every_spelling_and_a_neighbour_is_not() {
    let folder = Folder::new();
    let mut forms = folder_spellings(&folder.0);
    forms.push(folder.slashed());
    assert!(forms.len() >= 4, "{forms:?}");
    let mut leftovers: Vec<Helper> = forms.iter().map(|form| Helper::start("waits", std::slice::from_ref(form))).collect();
    let mut neighbour = Helper::start("waits", &[format!("{}cd", folder.text())]);
    let listing = process_listing().await.unwrap();
    for (leftover, form) in leftovers.iter().zip(&forms) {
        assert!(pids_under(&listing, &folder_spellings(&folder.0), 0).contains(&leftover.child.id()), "{form}");
        let own_row: Vec<&str> = listing.lines().filter(|line| line.starts_with(&format!("{} ", leftover.child.id()))).collect();
        assert!(in_use(&own_row.join("\n"), &folder.0), "{form}");
    }
    stop_processes_in(&folder.0).await;
    assert!(leftovers.iter_mut().all(|leftover| !leftover.runs()));
    assert!(neighbour.runs());
}

#[tokio::test]
async fn a_program_whose_parent_ended_is_an_orphan_and_one_with_a_parent_is_not() {
    let folder = Folder::new();
    let mut ended = Helper::start("leaves a child", &[folder.text()]);
    wait_until_ended(&mut ended.child);
    let living = Helper::start("has a child", &[folder.text()]);
    let listing = super::listing(true).unwrap();
    assert_eq!(orphans_under(&listing, &folder_spellings(&folder.0), std::process::id()), ended.pids, "{:?} have a parent", living.pids);
}

#[test]
fn a_stop_command_never_owns_itself_or_the_programs_above_it() {
    let folder = Folder::new();
    let other = Helper::start("waits", &[folder.text()]);
    let asker = Helper::start("asks from below", &[folder.text()]);
    assert_eq!(numbers(&asker.line, "above="), [asker.child.id()]);
    assert_eq!(asker.pids, [other.child.id()], "{}", asker.line);
}

#[test]
fn stop_by_port_reaches_only_programs_of_this_folder() {
    let (mine, theirs) = (Folder::new(), Folder::new());
    let mut my_server = Helper::start("listens", &[mine.text()]);
    let mut their_server = Helper::start("listens", &[theirs.text()]);
    let stop = |server: &Helper| run(&[mine.text(), "--port".into(), numbers(&server.line, "port=")[0].to_string()]);
    assert_eq!(stop(&their_server), Ok(1));
    assert!(their_server.runs());
    assert_eq!(stop(&my_server), Ok(0));
    assert!(!my_server.runs());
}

#[test]
fn stop_by_process_id_reaches_only_programs_of_this_folder() {
    let (mine, theirs) = (Folder::new(), Folder::new());
    let mut my_program = Helper::start("waits", &[mine.text()]);
    let mut their_program = Helper::start("waits", &[theirs.text()]);
    let mut other_program = Helper::start("waits", &[]);
    for program in [&mut their_program, &mut other_program] {
        assert_eq!(run(&[mine.text(), program.child.id().to_string()]), Ok(1));
        assert!(program.runs());
    }
    assert_eq!(run(&[mine.text(), my_program.child.id().to_string(), their_program.child.id().to_string()]), Ok(1));
    assert!(!my_program.runs() && their_program.runs());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_run_left_behind_stays_until_the_last_run_of_its_quest_ends() {
    let folder = Folder::new();
    let layout = Layout::runner(&folder.0);
    let mut ended = Helper::start("leaves a child", &[folder.text()]);
    wait_until_ended(&mut ended.child);
    let [first, last] = [(); 2].map(|_| activate(&layout, uuid::Uuid::new_v4(), Some(folder.1)));
    drop(first);
    quest_run_ended(&layout, folder.1).await;
    assert!(is_process_alive(ended.pids[0]), "another run of the quest may still use it");
    drop(last);
    assert!(ends(ended.pids[0]));
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn stopping_an_interrupted_command_warns_about_no_other_program() {
    let asker = Helper::start("interrupts a command", &[]);
    assert!(asker.line.contains("Stopping interrupted commands") && !asker.line.contains("WARN"), "{}", asker.line);
}

#[tokio::test]
async fn an_interrupt_keeps_lokas_own_tool_server_and_stops_the_command_beside_it() {
    let folder = Folder::new();
    let programs = ["loka-agent.exe", "other-tool.exe"].map(|name| {
        let program = folder.0.join(name);
        let me = std::env::current_exe().unwrap();
        std::fs::hard_link(&me, &program).or_else(|_| std::fs::copy(&me, &program).map(|_| ())).unwrap();
        program.display().to_string()
    });
    let mut server = Helper::start("starts tool servers", &programs);
    let rows = rows(&listing(false).unwrap());
    let shown = rows.iter().find(|row| row.pid == server.pids[1]).unwrap();
    assert!(shown.text.contains("loka-agent.exe\" mcp"), "{}", shown.text);
    kill_recent_descendants(server.root(), LONG, crate::codex::app_server::KEPT_ON_INTERRUPT).await;
    assert!(server.runs() && is_process_alive(server.pids[1]), "Loka's own tool server was stopped");
    assert!(!is_process_alive(server.pids[2]), "the other program still runs");
}

#[test]
fn a_folder_size_counts_files_and_never_follows_a_link() {
    let (folder, elsewhere) = (Folder::new(), Folder::new());
    let before = dir_size(&folder.0);
    std::fs::create_dir(folder.0.join("sub")).unwrap();
    std::fs::write(folder.0.join("sub").join("file"), vec![1; 2_000_000]).unwrap();
    std::fs::write(elsewhere.0.join("file"), vec![1; 3_000_000]).unwrap();
    crate::cli::link_folder(&elsewhere.0, &folder.0.join("link"));
    let size = dir_size(&folder.0);
    std::fs::remove_dir(folder.0.join("link")).unwrap();
    assert_eq!(size - before, 2_000_000);
    assert_eq!(dir_size(&folder.0.join("missing")), 0);
}

struct Bash {
    child: Child,
    mark: String,
    _guard: ProcessTreeGuard,
}

impl Bash {
    fn run(script: &str, mark: &str, env: &[(&str, String)]) -> Option<Self> {
        let program = PathBuf::from(std::env::var_os("ProgramFiles")?).join("Git").join("bin").join("bash.exe");
        if !program.is_file() {
            eprintln!("skipped: Git Bash is not installed in {}", program.display());
            return None;
        }
        let mut command = Command::new(program);
        command.args(["-c", script]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        command.envs(env.iter().map(|(name, value)| (name, value)));
        let (child, _guard) = ProcessTreeGuard::spawn_std(&mut command).unwrap();
        Some(Self { child, mark: mark.to_string(), _guard })
    }

    fn rows(&self) -> Vec<Row> {
        rows(&listing(false).unwrap())
            .into_iter()
            .filter(|row| self._guard.contains_pid(row.pid) && row.text.contains(&self.mark))
            .collect()
    }

    fn find(&self, program: &str) -> Vec<u32> {
        self.rows().iter().filter(|row| row.text.split(" -").next().unwrap().contains(program)).map(|row| row.pid).collect()
    }

    fn wait_for(&self, program: &str) -> u32 {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            if let [one] = self.find(program)[..] {
                return one;
            }
            assert!(Instant::now() < until, "{program}: {:?}", self.rows());
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Bash {
    fn drop(&mut self) {
        self._guard.terminate_force();
        let deadline = Instant::now() + Duration::from_secs(5);
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn ends(pid: u32) -> bool {
    let until = Instant::now() + Duration::from_secs(5);
    while is_process_alive(pid) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    !is_process_alive(pid)
}

fn follow_a_log(folder: &Folder, before: &str) -> Option<(Bash, u32)> {
    std::fs::write(folder.0.join("log"), "").unwrap();
    let bash = Bash::run(&format!("{before}tail -f {}/log; true", folder.slashed()), &folder.slashed(), &[])?;
    let tail = bash.wait_for("tail.exe");
    Some((bash, tail))
}

#[tokio::test]
async fn an_interrupted_program_under_an_older_git_bash_shell_is_stopped() {
    let folder = Folder::new();
    let Some((bash, tail)) = follow_a_log(&folder, "sleep 9; ") else { return };
    kill_recent_descendants(identify_processes([bash.child.id()])[0].into(), Duration::from_secs(5), &["no such program"]).await;
    assert!(ends(tail), "{:?}", bash.rows());
}

#[test]
fn a_program_is_an_orphan_only_once_its_git_bash_shell_ended() {
    let folder = Folder::new();
    let Some((bash, tail)) = follow_a_log(&folder, "") else { return };
    let orphans = || orphans_under(&listing(true).unwrap(), &folder_spellings(&folder.0), 0);
    assert!(orphans().is_empty(), "its shell still runs: {:?}", bash.rows());
    let shells = bash.find("bash.exe");
    terminate_checked_blocking(&identify_processes(shells.iter().copied()), Duration::ZERO);
    assert!(shells.into_iter().all(ends));
    assert_eq!(orphans(), [tail]);
}

#[tokio::test]
async fn a_server_left_in_the_background_by_git_bash_stops_with_everything_below_it() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("skipped: node is not installed");
        return;
    }
    let (folder, neighbour) = (Folder::new(), Folder::new());
    let start = |folder: &Folder| {
        let place = folder.slashed();
        let server = "require('child_process').spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)', process.argv[2]], { stdio: 'ignore' }); setInterval(() => {}, 1000)";
        std::fs::write(folder.0.join("server.js"), server).unwrap();
        Bash::run(&format!("node {place}/server.js {place} & exit 0"), &place, &[])
    };
    let (Some(mut bash), Some(other)) = (start(&folder), start(&neighbour)) else { return };
    let servers = |bash: &Bash| {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let found = bash.find("node");
            if found.len() == 2 {
                return found;
            }
            assert!(Instant::now() < until, "{:?}", bash.rows());
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let (mine, theirs) = (servers(&bash), servers(&other));
    wait_until_ended(&mut bash.child);
    let orphans = orphans_under(&listing(true).unwrap(), &folder_spellings(&folder.0), std::process::id());
    assert!(!orphans.is_empty() && mine.iter().all(|pid| !orphans.contains(pid)), "Git Bash keeps a copy of itself above node: {:?}", bash.rows());
    quest_run_ended(&Layout::runner(&folder.0), folder.1).await;
    assert!(mine.into_iter().all(ends), "{:?}", bash.rows());
    assert!(theirs.into_iter().all(is_process_alive), "another quest's server was stopped");
}

#[test]
fn a_stop_command_never_owns_the_git_bash_shell_above_it() {
    let folder = Folder::new();
    let other = Helper::start("waits", &[folder.slashed()]);
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let program = std::env::current_exe().unwrap().display().to_string().replace('\\', "/");
    let script = format!("env LOKA_X=1 '{program}' --exact {NAME} --nocapture {} ; true", folder.slashed());
    let env = [(PART, "asks what it owns".to_string()), (REPORT_TO, server.local_addr().unwrap().to_string())];
    let Some(_bash) = Bash::run(&script, &folder.slashed(), &env) else { return };
    let (line, _) = first_line(&server);
    assert_eq!(numbers(&line, "pid="), [other.child.id()], "{line}");
}

#[test]
fn stopping_a_git_bash_shell_also_stops_its_program() {
    let folder = Folder::new();
    let Some((bash, tail)) = follow_a_log(&folder, "") else { return };
    assert_eq!(run(&[folder.text(), bash.child.id().to_string()]), Ok(0));
    assert!(ends(tail), "{:?}", bash.rows());
}

#[tokio::test]
async fn a_git_bash_program_is_stopped_by_its_tmp_name_even_after_its_folder_is_gone() {
    for deleted in [false, true] {
        let folder = Folder::new();
        let name = folder.0.file_name().unwrap().to_str().unwrap().to_string();
        let script = r#"bash -c 'sleep 30; true' "$(cygpath -u "$TEST_FOLDER")"; true"#;
        let Some(bash) = Bash::run(script, &name, &[("TEST_FOLDER", folder.text())]) else { return };
        let inner = bash.wait_for("bash.exe");
        if deleted {
            std::fs::remove_dir_all(&folder.0).unwrap();
        }
        stop_processes_in(&folder.0).await;
        assert!(ends(inner), "deleted {deleted}: {:?}", bash.rows());
    }
}

#[test]
fn helper_guard_cleans_up_grandchild_on_panic_without_touching_unrelated_helper() {
    let mut bystander = Helper::start("waits", &[]);
    let leaked_child = Arc::new(Mutex::new(None::<u32>));
    let leaked_slot = leaked_child.clone();
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let helper = Helper::start("has a child", &[]);
        *leaked_slot.lock().unwrap() = Some(helper.pids[1]);
        panic!("simulated assertion failure");
    }));
    assert!(panicked.is_err());
    let child_pid = leaked_child.lock().unwrap().expect("child pid recorded");
    assert!(ends(child_pid), "guarded grandchild {child_pid} survived panic");
    assert!(bystander.runs(), "unrelated helper was touched by panic cleanup");
}
