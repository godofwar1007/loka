use loka_shared::platform::ipc::{connect_within, SyncIpcStream};
use loka_shared::platform::process::{identify_processes, is_process_alive, terminate_checked_blocking};
use loka_shared::platform::HOME_VAR;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard};
use std::time::{Duration, Instant};

const PATIENCE: Duration = Duration::from_secs(60);
static RUNNER_ACCESS: RwLock<()> = RwLock::new(());

fn an_api_without_work() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            std::thread::spawn(move || {
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let _ = stream.read(&mut [0; 16 * 1024]);
                let body = r#"{"status":"online","retry":false}"#;
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            });
        }
    });
    address
}

struct Place(PathBuf, #[allow(dead_code)] Option<RwLockReadGuard<'static, ()>>);

impl Place {
    fn new() -> Self {
        Self::create(Some(RUNNER_ACCESS.read().unwrap_or_else(|e| e.into_inner())))
    }

    #[cfg(windows)]
    fn exclusive() -> Self {
        Self::create(None)
    }

    fn create(access: Option<RwLockReadGuard<'static, ()>>) -> Self {
        let dir = std::env::temp_dir().join(format!("loka-run-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::create_dir_all(dir.join("temp")).unwrap();
        #[cfg(unix)]
        let dir = std::fs::canonicalize(&dir).unwrap();
        Self(dir, access)
    }

    fn root(&self) -> PathBuf {
        self.0.join("root")
    }

    fn agent(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_loka-agent"));
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy();
            if name.starts_with("WORLD_") || name.starts_with("LOKA_") || name == "PORT" {
                command.env_remove(name.as_ref());
            }
        }
        command.args(args).env(HOME_VAR, self.0.join("home")).env("GIT_CONFIG_GLOBAL", self.0.join("home").join("gitconfig"));
        for name in ["TMPDIR", "TEMP", "TMP"] {
            command.env(name, self.0.join("temp"));
        }
        command
    }

    fn quest_temp(&self, quest: &str) -> PathBuf {
        self.0.join("temp").join(format!("loka-q-{}", &quest.replace('-', "")[..12]))
    }

    fn runner(&self, api: &str) -> Runner {
        self.runner_with(api, uuid::Uuid::new_v4(), |_| {})
    }

    fn runner_with(&self, api: &str, id: uuid::Uuid, change: impl FnOnce(&mut Command)) -> Runner {
        self.spawn_runner(api, id, change)
    }

    fn spawn_runner(&self, api: &str, id: uuid::Uuid, change: impl FnOnce(&mut Command)) -> Runner {
        let mut command = self.agent(&["runner"]);
        command
            .env("WORLD_RUNNER_URL", api)
            .env("WORLD_RUNNER_ID", id.to_string())
            .env("WORLD_RUNNER_TOKEN", "test-token")
            .env("WORLD_RUNNER_ROOT", self.root())
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(self.0.join("log")).unwrap())
            .stderr(std::fs::File::create(self.0.join("errors")).unwrap());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0000_0200);
        change(&mut command);
        let child = command.spawn().unwrap();
        let socket = self.root().join("workers").join(format!("{}.sock", child.id()));
        let mut runner = Runner { child, socket, logs: self.0.clone() };
        let until = Instant::now() + PATIENCE;
        while runner.ask("status").is_none() {
            assert!(runner.child.try_wait().unwrap().is_none() && Instant::now() < until, "the runner did not start:\n{}", runner.text());
            std::thread::sleep(Duration::from_millis(50));
        }
        runner
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Runner {
    child: Child,
    socket: PathBuf,
    logs: PathBuf,
}

impl Runner {
    fn ask(&self, op: &str) -> Option<Value> {
        ask_worker(&self.socket, op)
    }

    fn text(&self) -> String {
        ["log", "errors"].map(|name| std::fs::read_to_string(self.logs.join(name)).unwrap_or_default()).join("\n")
    }

    fn ends(&mut self) -> ExitStatus {
        let until = Instant::now() + PATIENCE;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < until, "the runner still runs:\n{}", self.text());
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait_for(mut what: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + PATIENCE;
    while !what() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    what()
}

fn ask_worker(socket: &Path, op: &str) -> Option<Value> {
    let limit = Duration::from_secs(2);
    let mut stream: SyncIpcStream = connect_within(socket, limit).ok()?;
    stream.set_read_timeout(Some(limit)).unwrap();
    stream.write_all(format!("{}\n", json!({ "op": op })).as_bytes()).ok()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).ok()?;
    serde_json::from_str(&line).ok()
}

#[test]
fn a_running_worker_answers_status_and_ends_after_a_stop_or_a_drain() {
    let api = an_api_without_work();
    for op in ["stop", "drain"] {
        let place = Place::new();
        let mut runner = place.runner(&api);
        let status = runner.ask("status").unwrap();
        assert_eq!((status["pid"].as_u64(), status["state"].as_str()), (Some(runner.child.id() as u64), Some("running")), "{status}");
        assert_eq!(status["active_leases"], 0, "{status}");
        assert_eq!(runner.ask(op).unwrap()["state"], if op == "drain" { "draining" } else { "running" });
        assert!(runner.ends().success(), "{op}:\n{}", runner.text());
        assert!(!runner.socket.exists(), "{op} leaves no socket behind");
        assert_eq!(runner.ask("status"), None);
    }
}

#[test]
fn a_killed_worker_counts_as_not_running_and_the_next_one_starts() {
    let api = an_api_without_work();
    let place = Place::new();
    let mut killed = place.runner(&api);
    killed.child.kill().unwrap();
    killed.child.wait().unwrap();
    assert!(killed.socket.exists(), "nobody cleaned up after it");
    let asked = Instant::now();
    assert_eq!(killed.ask("status"), None);
    assert!(asked.elapsed() < Duration::from_secs(1), "{:?}", asked.elapsed());
    let next = place.runner(&api);
    assert_eq!(next.ask("status").unwrap()["state"], "running");
}

#[test]
fn a_program_outside_every_run_gets_no_tools_from_a_real_runner() {
    let api = an_api_without_work();
    let place = Place::new();
    let runner = place.runner(&api);
    let socket = place.root().join("leases").join(format!("mcp-{}.sock", runner.child.id()));
    assert!(wait_for(|| socket.exists()), "{}", runner.text());
    let mut relay = place.agent(&["mcp", "runner"]).env("WORLD_RUNNER_SOCKET", &socket).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = relay.stdin.take().unwrap();
    writeln!(input, "{}", json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).unwrap();
    let (answered, answer) = std::sync::mpsc::channel();
    let mut replies = BufReader::new(relay.stdout.take().unwrap());
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = answered.send(replies.read_line(&mut line).map(|_| line));
    });
    let line = answer.recv_timeout(PATIENCE);
    drop(input);
    let ended = wait_for(|| relay.try_wait().unwrap().is_some());
    let _ = relay.kill();
    let _ = relay.wait();
    let line = line.expect("the relay did not answer in time").unwrap();
    assert!(ended, "the relay ends once nobody talks to it");
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["error"]["code"], -32000, "{reply}");
    assert!(wait_for(|| runner.text().contains("not part of a running job")), "{reply}\n{}", runner.text());
}

struct Api {
    address: String,
    asked: Arc<Asked>,
}

#[derive(Default)]
struct Asked {
    jobs: Mutex<Vec<Value>>,
    polls: Mutex<Vec<Value>>,
    clear_caches: AtomicBool,
    new_rules: AtomicBool,
    finished: Mutex<Vec<(String, Value)>>,
}

impl Asked {
    fn answer(&self, path: &str, body: &Value) -> Value {
        if path.ends_with("/poll") {
            self.polls.lock().unwrap().push(body.clone());
            let mut jobs = self.jobs.lock().unwrap();
            let kinds = body["kinds"].as_array().cloned().unwrap_or_default();
            let next = jobs.iter().position(|job| kinds.contains(&job["kind"]));
            return json!({ "status": "online", "job": next.map(|at| jobs.remove(at)), "clean_caches": self.clear_caches.swap(false, Ordering::SeqCst) });
        }
        if let Some(lease) = path.strip_suffix("/complete") {
            self.finished.lock().unwrap().push((lease.rsplit('/').next().unwrap().to_string(), body.clone()));
        }
        if path.contains("/leases/") && path.ends_with("/heartbeat") && self.new_rules.load(Ordering::SeqCst) {
            return json!({ "steers": [], "command_rules": { "deny": [["rm"]] } });
        }
        json!({ "status": "online", "retry": false })
    }
}

impl Api {
    fn new() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api = Self { address: format!("http://{}", listener.local_addr().unwrap()), asked: Arc::default() };
        let asked = api.asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let asked = asked.clone();
                std::thread::spawn(move || {
                    let _ = serve(stream, &asked);
                });
            }
        });
        api
    }

    fn result_of(&self, lease: &str) -> Option<Value> {
        self.asked.finished.lock().unwrap().iter().find(|(finished, _)| finished == lease).map(|(_, result)| result.clone())
    }
}

fn serve(mut stream: std::net::TcpStream, asked: &Asked) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut head = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        head.push(line.trim().to_lowercase());
    }
    let header = |name: &str| head.iter().find_map(|line| line.strip_prefix(name)).map(|value| value.trim().to_string());
    let mut body = vec![0; header("content-length:").and_then(|length| length.parse().ok()).unwrap_or(0)];
    reader.read_exact(&mut body)?;
    let path = head.first().and_then(|line| line.split_whitespace().nth(1)).unwrap_or_default();
    if path.ends_with("/stream") {
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n")?;
        loop {
            write!(stream, "event: wake\n\n")?;
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let (status, reply) = match header("content-encoding:") {
        Some(_) => ("415 Unsupported Media Type", Value::Null),
        None => ("200 OK", asked.answer(path, &serde_json::from_slice(&body).unwrap_or_default())),
    };
    let reply = reply.to_string();
    write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len())
}

fn fake_opencode(folder: &Path) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("programs").join("opencode.rs");
    std::fs::create_dir_all(folder).unwrap();
    let program = folder.join(format!("opencode{}", std::env::consts::EXE_SUFFIX));
    let built = Command::new("rustc").args(["--edition", "2021", "-o"]).arg(&program).arg(source).output().unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
}

fn bash() -> Option<PathBuf> {
    if cfg!(unix) {
        return Some("bash".into());
    }
    let output = Command::new("git").arg("--exec-path").output().ok()?;
    let folder = PathBuf::from(String::from_utf8(output.stdout).ok()?.trim());
    folder.ancestors().map(|above| above.join("bin").join("bash.exe")).find(|bash| bash.is_file() && bash.with_file_name("git.exe").is_file())
}

fn a_repo(place: &Place) -> PathBuf {
    let repo = place.0.join("repo");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let output = Command::new("git").args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"]).args(args).current_dir(&repo).output().unwrap();
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "first"]);
    git(&["branch", "loka/test"]);
    repo
}

fn with_the_fake_cli(place: &Place, command: &mut Command) {
    let paths = std::env::join_paths(std::iter::once(place.0.join("bin")).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap();
    command.env("PATH", paths).env("WORLD_ENABLE_OPENCODE", "1").env("LOKA_PRIVATE_TEMP_ROOT", place.0.join("temp"));
}

fn quest(runner: uuid::Uuid, repo: Option<&str>, prompt: &str) -> Value {
    let id = uuid::Uuid::new_v4();
    let new = uuid::Uuid::new_v4;
    json!({
        "lease_id": new(), "run_id": new(), "session_id": new(), "agent_id": new(), "runner_id": runner, "task_id": id,
        "kind": "task", "cli": "opencode", "model": "fake/model", "prompt": prompt, "system_prompt": null,
        "workspace": { "key": format!("tasks/{id}/world"), "repo": repo, "branch": repo.map(|_| "loka/test"), "base_branch": repo.map(|_| "main"), "create": false },
        "cli_session_id": null, "resume": false, "fork": false, "lean": false, "max_turns": 0, "timeout_secs": 60,
        "effort": null, "fast": false, "mcp_token": "t", "publish": null, "omp_models": null,
    })
}

fn nothing_is_left_behind(root: impl Fn(&Place) -> PathBuf) {
    let Some(bash) = bash().filter(|_| Command::new("node").arg("--version").output().is_ok()) else {
        eprintln!("skipped: node or Git Bash is not installed");
        return;
    };
    let (api, place) = (Api::new(), Place::new());
    fake_opencode(&place.0.join("bin"));
    let repo = a_repo(&place);
    let id = uuid::Uuid::new_v4();
    let server = "require('fs').writeFileSync('server.pid', String(process.pid)); setTimeout(() => {}, 120000)";
    let script = format!(r#"cd "{{temp}}"; mkdir node_modules; head -c 2000000 /dev/zero > node_modules/big; echo "{server}" > server.js; node server.js & while [ ! -s "{{temp}}/server.pid" ]; do sleep 0.1; done"#);
    let prompt = format!("bash: {}\nscript: {script}\n", bash.display());
    let quests = [quest(id, None, &prompt), quest(id, Some("test/world"), &prompt)];
    let temps: Vec<PathBuf> = quests.iter().map(|quest| place.quest_temp(quest["task_id"].as_str().unwrap())).collect();
    api.asked.jobs.lock().unwrap().extend(quests.clone());
    std::fs::create_dir_all(place.root()).unwrap();
    let runner = place.runner_with(&api.address, id, |command| {
        with_the_fake_cli(&place, command);
        command
            .env("WORLD_RUNNER_ROOT", root(&place))
            .env("WORLD_RUNNER_REPOSITORIES", json!({ "test/world": repo }).to_string())
            .env("WORLD_TASK_SANDBOX", "off");
    });
    let mut left = Vec::new();
    for (quest, temp) in quests.iter().zip(&temps) {
        let lease = quest["lease_id"].as_str().unwrap();
        assert!(wait_for(|| api.result_of(lease).is_some()), "{:?}\n{}", api.asked.finished.lock().unwrap(), runner.text());
        let result = api.result_of(lease).unwrap();
        assert_eq!((result["output"].as_str(), result["exit_code"].as_i64()), (Some("the shell ended with 0"), Some(0)), "{result}\n{}", runner.text());
        let server: u32 = std::fs::read_to_string(temp.join("server.pid")).unwrap().parse().unwrap();
        left.push(Leftover(server));
    }
    let until = Instant::now() + Duration::from_secs(20);
    while left.iter().any(Leftover::runs) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    let running: Vec<bool> = left.iter().map(Leftover::runs).collect();
    let builds = || temps.iter().map(|temp| temp.join("node_modules").exists()).collect::<Vec<_>>();
    assert_eq!(builds(), [true, true]);
    api.asked.clear_caches.store(true, Ordering::SeqCst);
    let until = Instant::now() + Duration::from_secs(20);
    while builds() != [false, false] && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!((running, builds()), (vec![false; 2], vec![false; 2]), "servers still running and build output still there, without and with a repo\n{}", runner.text());
}

#[test]
fn a_server_left_running_and_build_output_are_cleaned_up_after_a_run() {
    nothing_is_left_behind(Place::root);
}

#[test]
fn runner_heartbeat_reports_honest_capabilities_and_terminal_demand() {
    let (api, place) = (Api::new(), Place::new());
    let mut runner = place.runner(&api.address);
    assert!(
        wait_for(|| api.asked.polls.lock().unwrap().iter().any(|p| p.get("heartbeat").is_some_and(Value::is_object))),
        "no heartbeat poll received:\n{}",
        runner.text()
    );
    let poll = api
        .asked
        .polls
        .lock()
        .unwrap()
        .iter()
        .find(|p| p.get("heartbeat").is_some_and(Value::is_object))
        .unwrap()
        .clone();
    let caps = &poll["heartbeat"]["capabilities"];
    let expected = !cfg!(windows);
    assert_eq!(caps["terminal"].as_bool(), Some(expected), "{caps}");
    assert_eq!(caps["script_schedules"].as_bool(), Some(expected), "{caps}");
    assert_eq!(caps["conditional_schedules"].as_bool(), Some(expected), "{caps}");
    assert_eq!(poll["terminal"].as_bool(), Some(expected), "{poll}");
    assert_eq!(poll["views"].as_bool(), Some(true), "{poll}");
    let kinds: Vec<&str> = poll["kinds"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert_eq!(kinds.contains(&"script"), expected, "{poll}");
    assert_eq!(kinds.contains(&"check"), expected, "{poll}");
    assert_eq!(runner.ask("stop").unwrap()["state"], "running");
    assert!(runner.ends().success(), "{}", runner.text());
}

struct Leftover(u32);

impl Leftover {
    fn runs(&self) -> bool {
        is_process_alive(self.0)
    }
}

impl Drop for Leftover {
    fn drop(&mut self) {
        terminate_checked_blocking(&identify_processes([self.0]), Duration::ZERO);
    }
}

#[cfg(windows)]
mod windows {
    use super::*;

    #[test]
    fn rules_that_arrive_during_a_run_stop_it_and_the_owner_reads_why() {
        let Some(bash) = bash() else {
            eprintln!("skipped: Git Bash is not installed");
            return;
        };
        let (api, place) = (Api::new(), Place::new());
        fake_opencode(&place.0.join("bin"));
        let id = uuid::Uuid::new_v4();
        let script = r#"cat /proc/$$/winpid > "{temp}/pid"; sleep 50; true"#;
        let job = quest(id, None, &format!("bash: {}\nscript: {script}\n", bash.display()));
        let (lease, started) = (job["lease_id"].as_str().unwrap(), place.quest_temp(job["task_id"].as_str().unwrap()).join("pid"));
        api.asked.jobs.lock().unwrap().push(job.clone());
        let runner = place.runner_with(&api.address, id, |command| {
            with_the_fake_cli(&place, command);
            command.env("WORLD_TASK_SANDBOX", "off");
        });
        let shell = || std::fs::read_to_string(&started).ok()?.trim().parse::<u32>().ok();
        assert!(wait_for(|| shell().is_some()), "{}", runner.text());
        let shell = Leftover(shell().unwrap());
        let shell_id = identify_processes([shell.0]);
        api.asked.new_rules.store(true, Ordering::SeqCst);
        assert!(wait_for(|| api.result_of(lease).is_some()), "{}", runner.text());
        let result = api.result_of(lease).unwrap();
        assert!(result["error"].as_str().is_some_and(|error| error.contains("stopped when rules were added")), "{result}");
        if shell.runs() {
            let started_at = Instant::now();
            while shell.runs() && started_at.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(20));
            }
            let same_process = shell_id.first().is_some_and(|id| id.still_matches());
            panic!(
                "the shell of the stopped run still ran right after the report (lived_ms={}, still_running={}, same_process={same_process})\n{}",
                started_at.elapsed().as_millis(),
                shell.runs(),
                runner.text()
            );
        }
    }

    #[test]
    fn no_cli_works_without_a_sandbox_unless_the_owner_switched_it_off() {
        let (api, place) = (Api::new(), Place::new());
        fake_opencode(&place.0.join("bin"));
        for mode in [None, Some("auto"), Some("strict")] {
            let id = uuid::Uuid::new_v4();
            let mut jobs: Vec<Value> = ["claude", "codex", "cursor", "omp", "opencode"]
                .iter()
                .map(|cli| {
                    let mut job = quest(id, None, "work");
                    job["cli"] = json!(cli);
                    job
                })
                .collect();
            let mut chat = quest(id, None, "talk");
            (chat["kind"], chat["lean"]) = (json!("turn"), json!(true));
            jobs.push(chat);
            api.asked.jobs.lock().unwrap().extend(jobs.clone());
            let runner = place.runner_with(&api.address, id, |command| {
                with_the_fake_cli(&place, command);
                if let Some(mode) = mode {
                    command.env("WORLD_TASK_SANDBOX", mode);
                }
            });
            for job in &jobs {
                let lease = job["lease_id"].as_str().unwrap();
                assert!(wait_for(|| api.result_of(lease).is_some()), "{job}\n{}", runner.text());
                let error = api.result_of(lease).unwrap()["error"].as_str().unwrap_or_default().to_string();
                let refused = error.contains("no sandbox on Windows") && error.contains("WORLD_TASK_SANDBOX=off");
                assert_eq!(refused, job["lean"] == false, "{mode:?} {}: {error}", job["cli"]);
                let folder = place.root().join("workspaces").join(job["workspace"]["key"].as_str().unwrap());
                assert_eq!(folder.exists(), !refused, "refused before anything was prepared");
            }
        }
    }

    #[test]
    fn leftovers_are_cleaned_up_when_the_runner_folder_is_written_in_another_case() {
        nothing_is_left_behind(|place| place.root().to_str().unwrap().to_uppercase().into());
    }

    #[test]
    fn only_this_user_and_the_system_may_open_the_folder_with_the_pipes() {
        let api = an_api_without_work();
        let place = Place::new();
        let _runner = place.runner(&api);
        for folder in ["leases", "workers"] {
            let folder = place.root().join(folder);
            let output = Command::new("icacls").arg(&folder).output().unwrap();
            let text = String::from_utf8_lossy(&output.stdout).replace(&folder.display().to_string(), "");
            let rules: Vec<&str> = text.lines().map(str::trim).filter(|line| line.contains(":(")).collect();
            assert_eq!(rules.len(), 2, "{text}");
            assert!(rules.iter().all(|rule| !rule.contains("(I)")), "{text}");
            let user = std::env::var("USERNAME").unwrap().to_lowercase();
            assert!(rules.iter().any(|rule| rule.to_lowercase().contains(&format!("\\{user}:"))), "{text}");
        }
    }

    #[test]
    fn ctrl_break_stops_the_runner_the_way_a_stop_request_does() {
        let api = an_api_without_work();
        let place = Place::new();
        let mut runner = place.runner(&api);
        let script = format!(
            "$kernel = Add-Type -PassThru -Name Kernel -Namespace Loka -MemberDefinition '[DllImport(\"kernel32.dll\", SetLastError = true)] public static extern bool GenerateConsoleCtrlEvent(uint kind, uint group);'; if (-not $kernel::GenerateConsoleCtrlEvent(1, {})) {{ exit 7 }}",
            runner.child.id()
        );
        let sent = Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]).output().unwrap();
        assert!(sent.status.success(), "{}", String::from_utf8_lossy(&sent.stderr));
        assert!(runner.ends().success(), "{}", runner.text());
        assert!(runner.text().contains("Ctrl+Break"), "{}", runner.text());
        assert!(!runner.socket.exists());
    }

    #[test]
    fn nothing_starts_without_a_home_folder() {
        let place = Place::new();
        for args in [&["runner"][..], &["mcp"], &["mcp", "runner"], &["mcp-launch", "{}"]] {
            let output = place.agent(args).env(HOME_VAR, "not-a-full-path").env("WORLD_RUNNER_ROOT", place.root()).stdin(Stdio::null()).output().unwrap();
            let text = String::from_utf8_lossy(&output.stderr);
            assert!(!output.status.success() && text.contains("Set USERPROFILE to your user folder"), "{args:?}: {text}");
        }
        assert!(!place.root().exists());
    }

    fn fake_ctrl_c_host(folder: &Path) -> PathBuf {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("programs").join("ctrl_c_host.rs");
        std::fs::create_dir_all(folder).unwrap();
        let program = folder.join("ctrl_c_host.exe");
        let built = Command::new("rustc").args(["--edition", "2021", "-o"]).arg(&program).arg(source).output().unwrap();
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        program
    }

    #[test]
    fn repeated_ctrl_c_and_ctrl_break_still_stop_cleanly_in_hidden_console() {
        let bin_dir = std::env::temp_dir().join(format!("loka-ctrl-twice-bin-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
        let host = fake_ctrl_c_host(&bin_dir);
        for events in ["0,0", "1,1", "0,0,0,0,0", "1,1,1,1,1", "0,1,0,1,0"] {
            let (api, place) = (Api::new(), Place::new());
            fake_opencode(&place.0.join("bin"));
            let id = uuid::Uuid::new_v4();
            let marker = place.0.join("pids");
            let job = quest(id, None, &format!("hold_child: {}\n", marker.display()));
            let lease = job["lease_id"].as_str().unwrap().to_string();
            api.asked.jobs.lock().unwrap().push(job);
            let log_file = place.0.join("log");
            let err_file = place.0.join("errors");
            let mut cmd = Command::new(&host);
            for (name, _) in std::env::vars_os() {
                let name = name.to_string_lossy();
                if name.starts_with("WORLD_") || name.starts_with("LOKA_") || name == "PORT" {
                    cmd.env_remove(name.as_ref());
                }
            }
            with_the_fake_cli(&place, &mut cmd);
            cmd.args([
                Path::new(env!("CARGO_BIN_EXE_loka-agent")).as_os_str(),
                marker.as_os_str(),
                std::ffi::OsStr::new(events),
                log_file.as_os_str(),
                err_file.as_os_str(),
                std::ffi::OsStr::new("50"),
                std::ffi::OsStr::new("40"),
            ])
            .env(HOME_VAR, place.0.join("home"))
            .env("GIT_CONFIG_GLOBAL", place.0.join("home").join("gitconfig"))
            .env("TMPDIR", place.0.join("temp"))
            .env("TEMP", place.0.join("temp"))
            .env("TMP", place.0.join("temp"))
            .env("WORLD_RUNNER_URL", &api.address)
            .env("WORLD_RUNNER_ID", id.to_string())
            .env("WORLD_RUNNER_TOKEN", "test-token")
            .env("WORLD_RUNNER_ROOT", place.root())
            .env("WORLD_TASK_SANDBOX", "off")
            .env("WORLD_RUNNER_DRAIN_SECS", "1")
            .stdin(Stdio::null());
            std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000);
            let output = cmd.output().unwrap();
            let pids_text = std::fs::read_to_string(&marker).unwrap_or_default();
            let spawned: Vec<Leftover> = pids_text.split_whitespace().filter_map(|p| p.parse::<u32>().ok()).map(Leftover).collect();
            let logs = format!(
                "{}\n{}\n{}",
                std::fs::read_to_string(&log_file).unwrap_or_default(),
                std::fs::read_to_string(&err_file).unwrap_or_default(),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(output.status.success(), "events={events} status={:?}\n{logs}", output.status);
            assert!(logs.contains("ignoring repeated stop signal"), "events={events} missing repeated signal log\n{logs}");
            let result = api.result_of(&lease).unwrap_or_else(|| panic!("events={events} no completion reported\n{logs}"));
            assert_eq!(result["error"].as_str(), Some(loka_shared::runners::RUNNER_INTERRUPTED_ERROR), "events={events} result={result}\n{logs}");
            assert_eq!(result["retryable"].as_bool(), Some(true), "events={events} result={result}\n{logs}");
            assert_eq!(spawned.len(), 2, "events={events} pids={pids_text:?}\n{logs}");
            for child in &spawned {
                assert!(!child.runs(), "events={events} leaked pid {}\n{logs}", child.0);
            }
        }
        let _ = std::fs::remove_dir_all(&bin_dir);
    }

    fn git_bash_hold_pids(runner_pid: u32) -> (Option<u32>, Option<u32>) {
        let Some(list) = loka_shared::platform::process::list_commands_with_parent_blocking(false) else {
            return (None, None);
        };
        let rows: Vec<(u32, u32, String)> = list
            .text
            .lines()
            .filter_map(|line| {
                let (pid, rest) = line.trim_start().split_once(char::is_whitespace)?;
                let (parent, cmd) = rest.trim_start().split_once(char::is_whitespace)?;
                Some((pid.parse().ok()?, parent.parse().ok()?, cmd.to_lowercase()))
            })
            .collect();
        let starter = rows
            .iter()
            .find(|(_, parent, cmd)| *parent == runner_pid && cmd.contains("bash.exe") && cmd.contains("read _"))
            .map(|(pid, _, _)| *pid);
        let inner = starter.and_then(|parent_pid| {
            rows.iter()
                .find(|(_, parent, cmd)| *parent == parent_pid && cmd.contains("bash.exe"))
                .map(|(pid, _, _)| *pid)
        });
        (starter, inner)
    }

    fn wait_for_no_git_msys_processes(bash: &Path) {
        let usr_bin = bash
            .parent()
            .and_then(Path::parent)
            .map(|root| root.join("usr").join("bin").to_string_lossy().to_lowercase());
        let until = Instant::now() + Duration::from_secs(45);
        while Instant::now() < until {
            let Some(list) = loka_shared::platform::process::list_commands_with_parent_blocking(false) else {
                return;
            };
            let busy = list.text.lines().any(|line| {
                let lower = line.to_lowercase();
                usr_bin.as_deref().is_some_and(|dir| lower.contains(dir))
                    || lower.contains("bash.exe")
                    || lower.contains("sleep.exe")
            });
            if !busy {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn wait_within(limit: Duration, mut what: impl FnMut() -> bool) -> bool {
        let until = Instant::now() + limit;
        while !what() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        what()
    }

    #[test]
    fn git_bash_hold_pins_tmp_survives_cleanup_and_ends_with_runner() {
        let Some(bash) = bash() else {
            eprintln!("skipped: Git Bash is not installed");
            return;
        };
        let _exclusive = RUNNER_ACCESS.write().unwrap_or_else(|e| e.into_inner());
        wait_for_no_git_msys_processes(&bash);
        let (api, place) = (Api::new(), Place::exclusive());
        fake_opencode(&place.0.join("bin"));
        let normal_temp = loka_shared::platform::normal_path(std::fs::canonicalize(place.0.join("temp")).unwrap());
        let id = uuid::Uuid::new_v4();
        let mut runner = place.runner_with(&api.address, id, |command| {
            with_the_fake_cli(&place, command);
            command
                .env("CLAUDE_CODE_GIT_BASH_PATH", &bash)
                .env("WORLD_RUNNER_TOKEN", "secret-a2-token-value")
                .env("WORLD_TASK_SANDBOX", "off");
        });
        let runner_pid = runner.child.id();
        let mut hold = (None, None);
        assert!(
            wait_within(Duration::from_secs(5), || {
                hold = git_bash_hold_pids(runner_pid);
                hold.0.is_some() && hold.1.is_some()
            }),
            "runner did not hold both Git Bash processes immediately: {hold:?}\n{}",
            runner.text()
        );
        let (starter_pid, inner_pid) = (hold.0.unwrap(), hold.1.unwrap());

        let q1 = quest(id, None, &format!("bash: {}\nscript: cygpath -w /tmp > \"{{temp}}/seen_tmp\" && touch /tmp/loka-a2-1\n", bash.display()));
        let q1_lease = q1["lease_id"].as_str().unwrap().to_string();
        let q1_temp = place.quest_temp(q1["task_id"].as_str().unwrap());
        api.asked.jobs.lock().unwrap().push(q1);
        assert!(wait_for(|| api.result_of(&q1_lease).is_some()), "{}", runner.text());
        let r1 = api.result_of(&q1_lease).unwrap();
        assert_eq!(r1["exit_code"].as_i64(), Some(0), "{r1}\n{}", runner.text());
        let seen1 = std::fs::read_to_string(q1_temp.join("seen_tmp")).unwrap();
        let seen1 = loka_shared::platform::normal_path(std::fs::canonicalize(seen1.trim()).unwrap());
        assert_eq!(seen1, normal_temp, "quest 1 /tmp must be runner temp, not quest temp");

        assert!(is_process_alive(starter_pid), "starter Git Bash died after quest cleanup");
        assert!(is_process_alive(inner_pid), "inner Git Bash died after quest cleanup");

        let stop_out = place
            .agent(&["stop", q1_temp.to_str().unwrap(), &starter_pid.to_string(), &inner_pid.to_string()])
            .output()
            .unwrap();
        let stop_stdout = String::from_utf8_lossy(&stop_out.stdout);
        assert!(!stop_out.status.success(), "loka-agent stop must refuse runner Git Bash: {stop_stdout}");
        assert!(stop_stdout.contains(&format!("Left process {starter_pid} alone")), "{stop_stdout}");
        assert!(stop_stdout.contains(&format!("Left process {inner_pid} alone")), "{stop_stdout}");
        assert!(is_process_alive(starter_pid), "loka-agent stop killed starter Git Bash");
        assert!(is_process_alive(inner_pid), "loka-agent stop killed inner Git Bash");

        std::fs::remove_dir_all(&q1_temp).unwrap();

        let q2 = quest(id, None, &format!("bash: {}\nscript: cygpath -w /tmp > \"{{temp}}/seen_tmp\" && echo ok > /tmp/loka-a2-2 && cat /tmp/loka-a2-2 > \"{{temp}}/read_back\"\n", bash.display()));
        let q2_lease = q2["lease_id"].as_str().unwrap().to_string();
        let q2_temp = place.quest_temp(q2["task_id"].as_str().unwrap());
        api.asked.jobs.lock().unwrap().push(q2);
        assert!(wait_for(|| api.result_of(&q2_lease).is_some()), "{}", runner.text());
        let r2 = api.result_of(&q2_lease).unwrap();
        assert_eq!(r2["exit_code"].as_i64(), Some(0), "{r2}\n{}", runner.text());
        let seen2 = std::fs::read_to_string(q2_temp.join("seen_tmp")).unwrap();
        let seen2 = loka_shared::platform::normal_path(std::fs::canonicalize(seen2.trim()).unwrap());
        assert_eq!(seen2, normal_temp, "quest 2 /tmp must still be runner temp after quest 1 temp removal");
        assert_eq!(std::fs::read_to_string(q2_temp.join("read_back")).unwrap().trim(), "ok");

        assert_eq!(runner.ask("stop").unwrap()["state"], "running");
        assert!(runner.ends().success(), "{}", runner.text());
        assert!(wait_for(|| !is_process_alive(starter_pid) && !is_process_alive(inner_pid)), "Git Bash survived clean runner stop");

        let mut killed = place.runner_with(&api.address, uuid::Uuid::new_v4(), |command| {
            command.env("CLAUDE_CODE_GIT_BASH_PATH", &bash);
        });
        let killed_pid = killed.child.id();
        let mut hold2 = (None, None);
        assert!(
            wait_for(|| {
                hold2 = git_bash_hold_pids(killed_pid);
                hold2.0.is_some() && hold2.1.is_some()
            }),
            "second runner did not hold both Git Bash processes: {hold2:?}\n{}",
            killed.text()
        );
        let (starter2, inner2) = (hold2.0.unwrap(), hold2.1.unwrap());
        killed.child.kill().unwrap();
        killed.child.wait().unwrap();
        assert!(wait_for(|| !is_process_alive(starter2) && !is_process_alive(inner2)), "Git Bash survived runner kill");
    }

    #[test]
    fn runner_starts_with_a_warning_when_git_bash_is_missing() {
        let api = an_api_without_work();
        let place = Place::new();
        let empty = place.0.join("empty-programs");
        std::fs::create_dir_all(&empty).unwrap();
        let mut runner = place.runner_with(&api, uuid::Uuid::new_v4(), |command| {
            command
                .env_remove("CLAUDE_CODE_GIT_BASH_PATH")
                .env("PATH", &empty)
                .env("ProgramFiles", &empty)
                .env("ProgramW6432", &empty);
        });
        assert_eq!(runner.ask("status").unwrap()["state"], "running");
        assert_eq!(git_bash_hold_pids(runner.child.id()), (None, None));
        assert!(runner.text().contains("Git Bash was not found"), "{}", runner.text());
        assert_eq!(runner.ask("stop").unwrap()["state"], "running");
        assert!(runner.ends().success(), "{}", runner.text());
    }

    fn compile_ctrl_c_host(folder: &Path) -> PathBuf {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("programs").join("ctrl_c_host.rs");
        std::fs::create_dir_all(folder).unwrap();
        let program = folder.join("ctrl_c_host.exe");
        let built = Command::new("rustc").args(["--edition", "2021", "-o"]).arg(&program).arg(source).output().unwrap();
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        program
    }

    fn assert_interrupted_completion(result: &Value, expected_session: &str, context: &str) {
        assert_eq!(
            result["error"].as_str(),
            Some(loka_shared::runners::RUNNER_INTERRUPTED_ERROR),
            "{context}: {result}"
        );
        assert_eq!(result["retryable"].as_bool(), Some(true), "{context}: {result}");
        assert_eq!(result["session_id"].as_str(), Some(expected_session), "{context}: {result}");
        let raw_cp = result["checkpoint"].as_str().unwrap_or_else(|| panic!("{context}: missing checkpoint: {result}"));
        let cp = loka_shared::runners::RunCheckpoint::parse(raw_cp)
            .unwrap_or_else(|| panic!("{context}: invalid checkpoint {raw_cp}: {result}"));
        assert!(cp.interrupted, "{context}: checkpoint not interrupted: {cp:?}");
        assert_eq!(cp.cli_session_id.as_deref(), Some(expected_session), "{context}: {cp:?}");
    }

    fn run_ctrl_event_round(
        host_bin: &Path,
        fake_bin_dir: &Path,
        event: u32,
        drain_secs: &str,
        delay_ms: &str,
        prompt_body: &str,
    ) -> (ExitStatus, Value, Option<u32>, String) {
        let (api, place) = (Api::new(), Place::new());
        std::fs::create_dir_all(place.0.join("bin")).unwrap();
        std::fs::copy(fake_bin_dir.join("opencode.exe"), place.0.join("bin").join("opencode.exe")).unwrap();
        let marker = place.0.join("cli.pid");
        let id = uuid::Uuid::new_v4();
        let prompt = format!("marker: {}\n{prompt_body}", marker.display());
        let job = quest(id, None, &prompt);
        let lease = job["lease_id"].as_str().unwrap().to_string();
        api.asked.jobs.lock().unwrap().push(job);
        let log_file = place.0.join("log");
        let err_file = place.0.join("errors");
        let mut command = Command::new(host_bin);
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy();
            if name.starts_with("WORLD_") || name.starts_with("LOKA_") || name == "PORT" {
                command.env_remove(name.as_ref());
            }
        }
        with_the_fake_cli(&place, &mut command);
        command
            .arg(env!("CARGO_BIN_EXE_loka-agent"))
            .arg(&marker)
            .arg(event.to_string())
            .arg(&log_file)
            .arg(&err_file)
            .arg(delay_ms)
            .env(HOME_VAR, place.0.join("home"))
            .env("GIT_CONFIG_GLOBAL", place.0.join("home").join("gitconfig"))
            .env("TMPDIR", place.0.join("temp"))
            .env("TEMP", place.0.join("temp"))
            .env("TMP", place.0.join("temp"))
            .env("WORLD_RUNNER_URL", &api.address)
            .env("WORLD_RUNNER_ID", id.to_string())
            .env("WORLD_RUNNER_TOKEN", "test-token")
            .env("WORLD_RUNNER_ROOT", place.root())
            .env("WORLD_RUNNER_DRAIN_SECS", drain_secs)
            .env("WORLD_TASK_SANDBOX", "off")
            .stdin(Stdio::null());
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
        let output = command.output().unwrap();
        let status = output.status;
        let logs = format!(
            "{}\n{}\n{}",
            std::fs::read_to_string(&log_file).unwrap_or_default(),
            std::fs::read_to_string(&err_file).unwrap_or_default(),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(wait_for(|| api.result_of(&lease).is_some()), "no completion after ctrl event {event} (host status={status:?}):\n{logs}");
        let result = api.result_of(&lease).unwrap();
        let cli_pid = std::fs::read_to_string(&marker).ok().and_then(|s| s.trim().parse::<u32>().ok());
        (status, result, cli_pid, logs)
    }

    #[test]
    fn ctrl_c_mid_run_reports_interrupted_with_checkpoint_ten_times() {
        let dir = std::env::temp_dir().join(format!("loka-ctrlc-host-{}", uuid::Uuid::new_v4().simple()));
        let host = compile_ctrl_c_host(&dir);
        fake_opencode(&dir);
        for round in 0..10 {
            let (status, result, cli_pid, logs) =
                run_ctrl_event_round(&host, &dir, 0, "1", "150", "sleep_ms: 60000\nsession: ses_ctrl_c\n");
            assert!(status.success(), "ctrl+c round {round} failed ({status:?}):\n{logs}");
            assert_interrupted_completion(&result, "ses_ctrl_c", &format!("ctrl+c round {round}\n{logs}"));
            let pid = cli_pid.expect("fake cli recorded pid");
            assert!(wait_for(|| !is_process_alive(pid)), "ctrl+c round {round}: fake cli {pid} still alive");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ctrl_break_mid_run_reports_interrupted_with_checkpoint_ten_times() {
        let dir = std::env::temp_dir().join(format!("loka-ctrlb-host-{}", uuid::Uuid::new_v4().simple()));
        let host = compile_ctrl_c_host(&dir);
        fake_opencode(&dir);
        for round in 0..10 {
            let (status, result, cli_pid, logs) =
                run_ctrl_event_round(&host, &dir, 1, "1", "150", "sleep_ms: 60000\nsession: ses_ctrl_break\n");
            assert!(status.success(), "ctrl+break round {round} failed ({status:?}):\n{logs}");
            assert_interrupted_completion(&result, "ses_ctrl_break", &format!("ctrl+break round {round}\n{logs}"));
            let pid = cli_pid.expect("fake cli recorded pid");
            assert!(wait_for(|| !is_process_alive(pid)), "ctrl+break round {round}: fake cli {pid} still alive");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn control_pipe_stop_mid_run_reports_interrupted_with_checkpoint_twenty_times() {
        let shared_bin = std::env::temp_dir().join(format!("loka-stop-bin-{}", uuid::Uuid::new_v4().simple()));
        fake_opencode(&shared_bin);
        for round in 0..20 {
            let (api, place) = (Api::new(), Place::new());
            std::fs::create_dir_all(place.0.join("bin")).unwrap();
            std::fs::copy(shared_bin.join("opencode.exe"), place.0.join("bin").join("opencode.exe")).unwrap();
            let repo = a_repo(&place);
            let marker = place.0.join("cli.pid");
            let id = uuid::Uuid::new_v4();
            let prompt = format!("marker: {}\nsleep_ms: 60000\nsession: ses_stop\n", marker.display());
            let job = quest(id, Some("test/world"), &prompt);
            let lease = job["lease_id"].as_str().unwrap().to_string();
            api.asked.jobs.lock().unwrap().push(job);
            let mut runner = place.runner_with(&api.address, id, |command| {
                with_the_fake_cli(&place, command);
                command
                    .env("WORLD_RUNNER_REPOSITORIES", json!({ "test/world": repo }).to_string())
                    .env("WORLD_RUNNER_DRAIN_SECS", "0")
                    .env("WORLD_TASK_SANDBOX", "off");
            });
            assert!(
                wait_for(|| std::fs::read_to_string(&marker).is_ok_and(|s| !s.trim().is_empty())),
                "stop round {round}: fake cli did not start:\n{}",
                runner.text()
            );
            std::thread::sleep(Duration::from_millis(150));
            let cli_pid: u32 = std::fs::read_to_string(&marker).unwrap().trim().parse().unwrap();
            assert_eq!(runner.ask("stop").unwrap()["state"], "running");
            assert!(runner.ends().success(), "stop round {round}:\n{}", runner.text());
            assert!(wait_for(|| api.result_of(&lease).is_some()), "stop round {round}:\n{}", runner.text());
            let result = api.result_of(&lease).unwrap();
            assert_interrupted_completion(&result, "ses_stop", &format!("stop round {round}\n{}", runner.text()));
            assert!(wait_for(|| !is_process_alive(cli_pid)), "stop round {round}: fake cli {cli_pid} still alive");
        }
        let _ = std::fs::remove_dir_all(&shared_bin);
    }

    #[test]
    fn good_end_and_real_failure_during_shutdown_keep_their_own_outcome() {
        let dir = std::env::temp_dir().join(format!("loka-shutdown-outcomes-{}", uuid::Uuid::new_v4().simple()));
        let host = compile_ctrl_c_host(&dir);
        fake_opencode(&dir);
        let (status, result, _, logs) = run_ctrl_event_round(
            &host,
            &dir,
            0,
            "5",
            "50",
            "sleep_ms: 600\nsession: ses_good\noutput: finished cleanly\n",
        );
        assert!(status.success(), "good end during ctrl+c failed ({status:?}):\n{logs}");
        assert_eq!(result["exit_code"].as_i64(), Some(0), "good end lost during ctrl+c: {result}\n{logs}");
        assert!(result["error"].is_null(), "good end got error: {result}\n{logs}");
        assert_eq!(result["output"].as_str(), Some("finished cleanly"), "{result}\n{logs}");
        let _ = std::fs::remove_dir_all(&dir);

        let (api, place) = (Api::new(), Place::new());
        fake_opencode(&place.0.join("bin"));
        let marker = place.0.join("cli.pid");
        let id = uuid::Uuid::new_v4();
        let prompt = format!(
            "marker: {}\nsleep_ms: 500\nsession: ses_real_err\nstderr: usage limit reached\nexit_code: 1\n",
            marker.display()
        );
        let job = quest(id, None, &prompt);
        let lease = job["lease_id"].as_str().unwrap().to_string();
        api.asked.jobs.lock().unwrap().push(job);
        let mut runner = place.runner_with(&api.address, id, |command| {
            with_the_fake_cli(&place, command);
            command
                .env("WORLD_RUNNER_DRAIN_SECS", "5")
                .env("WORLD_TASK_SANDBOX", "off");
        });
        assert!(
            wait_for(|| std::fs::read_to_string(&marker).is_ok_and(|s| !s.trim().is_empty())),
            "fake cli did not start:\n{}",
            runner.text()
        );
        assert_eq!(runner.ask("stop").unwrap()["state"], "running");
        assert!(runner.ends().success(), "{}", runner.text());
        assert!(wait_for(|| api.result_of(&lease).is_some()), "{}", runner.text());
        let result = api.result_of(&lease).unwrap();
        let error = result["error"].as_str().unwrap_or_default();
        assert!(error.contains("usage limit reached"), "real failure was overwritten: {result}");
        assert_ne!(error, loka_shared::runners::RUNNER_INTERRUPTED_ERROR, "{result}");
    }
}
