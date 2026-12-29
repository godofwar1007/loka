use super::*;
use crate::cli::{kill_recent_descendants, ProcessRoot};
use crate::quest_storage::{dir_size, in_use, orphans_under, pids_under, process_listing, activate, quest_run_ended, remove_temp_dir, spellings as folder_spellings, stop_processes_in, Layout};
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
fn standalone_stop_refuses_on_windows_without_killing_anything() {
    let folder = Folder::new();
    let mut server = Helper::start("listens", &[folder.text()]);
    let port = numbers(&server.line, "port=")[0].to_string();
    let pid = server.child.id().to_string();
    for args in [
        vec![folder.text()],
        vec![folder.text(), pid],
        vec![folder.text(), "--port".into(), port],
    ] {
        let err = run(&args).expect_err("standalone stop must refuse on Windows");
        assert!(err.contains("not supported on Windows"), "{err}");
        assert_eq!(gate(&args), 2);
    }
    assert!(server.runs(), "refused standalone stop must never kill any process");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn last_run_cleanup_and_folder_removal_never_stop_outside_bystander_with_matching_temp_path() {
    let folder = Folder::new();
    let layout = Layout::runner(&folder.0);
    let mut orphaned_bystander = Helper::start("leaves a child", &[folder.text()]);
    wait_until_ended(&mut orphaned_bystander.child);
    let orphan_pid = orphaned_bystander.pids[0];
    let mut live_bystander = Helper::start("waits", &[folder.text()]);
    let suffix_match = format!(r"D:\archive\tmp\{}\log", folder.0.file_name().unwrap().to_string_lossy());
    let mut suffix_bystander = Helper::start("waits", &[suffix_match]);

    let listing = process_listing().await.unwrap();
    assert!(pids_under(&listing, &folder_spellings(&folder.0), 0).contains(&live_bystander.child.id()));
    assert!(in_use(&listing, &folder.0));

    let active = activate(&layout, uuid::Uuid::new_v4(), Some(folder.1));
    drop(active);
    quest_run_ended(&layout, folder.1).await;
    stop_processes_in(&folder.0).await;
    let deferred = remove_temp_dir(folder.0.clone()).await;
    assert_eq!(deferred, None, "remove_temp_dir must defer when a process references the folder");
    assert!(folder.0.is_dir(), "deferred folder must remain on disk");
    assert!(is_process_alive(orphan_pid), "orphaned outside bystander must survive cleanup");
    assert!(live_bystander.runs(), "live outside bystander must survive cleanup");
    assert!(suffix_bystander.runs(), "suffix-matching outside bystander must survive cleanup");

    drop(orphaned_bystander);
    drop(live_bystander);
    drop(suffix_bystander);
    assert!(ends(orphan_pid));
    let removed = remove_temp_dir(folder.0.clone()).await;
    assert!(removed.is_some(), "idle folder with no referencing processes should be removed");
    assert!(!folder.0.exists());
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
    std::fs::write(folder.0.join("log"), "").unwrap();
    let ready = folder.0.join("ready");
    let script = format!("sleep 6; : > {}/ready; tail -f {}/log; true", folder.slashed(), folder.slashed());
    let Some(bash) = Bash::run(&script, &folder.slashed(), &[]) else { return };
    let until = Instant::now() + Duration::from_secs(20);
    while !ready.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(ready.exists(), "git bash did not reach tail launch: {:?}", bash.rows());
    let tail = bash.wait_for("tail.exe");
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
