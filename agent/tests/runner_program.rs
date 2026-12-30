use loka_shared::platform::ipc::{connect_within, SyncIpcStream};
use loka_shared::platform::process::{identify_processes, is_process_alive};
#[cfg(unix)]
use loka_shared::platform::process::terminate_checked_blocking;
#[cfg(windows)]
use loka_shared::platform::process::ProcessTreeGuard;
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
        let (child, _guard) = {
            change(&mut command);
            ProcessTreeGuard::spawn_std(&mut command).unwrap()
        };
        #[cfg(unix)]
        let child = {
            change(&mut command);
            command.spawn().unwrap()
        };
        let socket = self.root().join("workers").join(format!("{}.sock", child.id()));
        let mut runner = Runner {
            child,
            #[cfg(windows)]
            _guard,
            socket,
            logs: self.0.clone(),
        };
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
    #[cfg(windows)]
    _guard: ProcessTreeGuard,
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

    fn kill_and_reap(&mut self) {
        self.child.kill().unwrap();
        #[cfg(unix)]
        {
            self.child.wait().unwrap();
        }
        #[cfg(windows)]
        {
            let deadline = Instant::now() + Duration::from_secs(5);
            while matches!(self.child.try_wait().unwrap(), None) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(
                self.child.try_wait().unwrap().is_some(),
                "killed runner {} did not exit within 5s",
                self.child.id()
            );
        }
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        #[cfg(windows)]
        {
            self._guard.terminate_force();
            let _ = self.child.kill();
            let deadline = Instant::now() + Duration::from_secs(5);
            while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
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
    killed.kill_and_reap();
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
    cancel_lease: Mutex<Option<String>>,
    timeout_override: Mutex<Option<(String, u64)>>,
    timeout_delivered: AtomicBool,
    steers: Mutex<std::collections::BTreeMap<String, Vec<Value>>>,
    delivered_steers: Mutex<Vec<String>>,
    finished: Mutex<Vec<(String, Value)>>,
}

impl Asked {
    fn heartbeat_lease<'a>(&self, path: &'a str) -> Option<&'a str> {
        path.strip_prefix("/api/runner/leases/")?.strip_suffix("/heartbeat")
    }

    fn is_cancelled(&self, path: &str) -> bool {
        let Some(lease) = self.heartbeat_lease(path) else {
            return false;
        };
        self.cancel_lease.lock().unwrap().as_deref() == Some(lease)
    }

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
        if let Some(lease) = self.heartbeat_lease(path) {
            if let Some(delivered) = body["delivered"].as_array() {
                let mut seen = self.delivered_steers.lock().unwrap();
                for id in delivered.iter().filter_map(Value::as_str) {
                    if !seen.iter().any(|existing| existing == id) {
                        seen.push(id.to_string());
                    }
                }
            }
            let pending_steers: Vec<Value> = {
                let seen = self.delivered_steers.lock().unwrap();
                self.steers
                    .lock()
                    .unwrap()
                    .get(lease)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|s| s["id"].as_str().is_some_and(|id| !seen.iter().any(|done| done == id)))
                    .collect()
            };
            if let Some(secs) = self
                .timeout_override
                .lock()
                .unwrap()
                .as_ref()
                .filter(|(target, _)| target == lease)
                .map(|(_, secs)| *secs)
            {
                self.timeout_delivered.store(true, Ordering::SeqCst);
                return json!({ "steers": pending_steers, "timeout_secs": secs });
            }
            if self.new_rules.load(Ordering::SeqCst) {
                return json!({ "steers": pending_steers, "command_rules": { "deny": [["rm"]] } });
            }
            if !pending_steers.is_empty() {
                return json!({ "steers": pending_steers });
            }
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
        None if asked.is_cancelled(path) => ("409 Conflict", json!({ "error": "cancelled" })),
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

#[cfg(unix)]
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
            let host_err = place.0.join("host_err");
            let (status, host_stderr, _host_guard) = run_bounded_host(&mut cmd, &host_err, Duration::from_secs(90))
                .unwrap_or_else(|msg| panic!("events={events} {msg}"));
            let pids_text = std::fs::read_to_string(&marker).unwrap_or_default();
            let spawned: Vec<Leftover> = pids_text.split_whitespace().filter_map(|p| p.parse::<u32>().ok()).map(Leftover).collect();
            let logs = format!(
                "{}\n{}\n{}",
                std::fs::read_to_string(&log_file).unwrap_or_default(),
                std::fs::read_to_string(&err_file).unwrap_or_default(),
                host_stderr
            );
            assert!(status.success(), "events={events} status={status:?}\n{logs}");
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

    fn wait_for_no_git_msys_processes(bash: &Path) -> Vec<String> {
        let usr_bin = bash
            .parent()
            .and_then(Path::parent)
            .map(|root| root.join("usr").join("bin").to_string_lossy().to_lowercase());
        let until = Instant::now() + Duration::from_secs(45);
        let mut busy = Vec::new();
        while Instant::now() < until {
            let Some(list) = loka_shared::platform::process::list_commands_with_parent_blocking(false) else {
                return Vec::new();
            };
            busy = list
                .text
                .lines()
                .filter(|line| {
                    let lower = line.to_lowercase();
                    usr_bin.as_deref().is_some_and(|dir| lower.contains(dir))
                        || lower.contains("bash.exe")
                        || lower.contains("sleep.exe")
                })
                .map(str::to_string)
                .collect();
            if busy.is_empty() {
                return busy;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        busy
    }

    fn wait_within(limit: Duration, mut what: impl FnMut() -> bool) -> bool {
        let until = Instant::now() + limit;
        while !what() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        what()
    }

    fn assert_git_bash_tmp_is_unpinned(bash: &Path, leftover: &[String]) {
        let probe_dir = std::env::temp_dir().join(format!("loka-tmp-probe-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&probe_dir).unwrap();
        let expected = loka_shared::platform::normal_path(std::fs::canonicalize(&probe_dir).unwrap());
        let mut cmd = Command::new(bash);
        cmd.env_clear()
            .args(["-c", "cygpath -w /tmp"])
            .env("TEMP", &probe_dir)
            .env("TMP", &probe_dir)
            .env("USERPROFILE", &probe_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(system_root) = std::env::var_os("SystemRoot") {
            cmd.env("SystemRoot", system_root);
        }
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000);
        let output = cmd.output().expect("probe Git Bash /tmp");
        assert!(
            output.status.success(),
            "Git Bash /tmp probe failed ({:?}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let actual = std::fs::canonicalize(&raw)
            .map(loka_shared::platform::normal_path)
            .unwrap_or_else(|_| PathBuf::from(&raw));
        let _ = std::fs::remove_dir_all(&probe_dir);
        let after = wait_for_no_git_msys_processes(bash);
        assert_eq!(
            actual,
            expected,
            "Another Git Bash process on this machine already pinned /tmp to {} (probe set TEMP={}); close other Git Bash processes and re-run (before={leftover:?}, after={after:?})",
            actual.display(),
            expected.display()
        );
    }

    #[test]
    fn git_bash_hold_pins_tmp_survives_cleanup_and_ends_with_runner() {
        let Some(bash) = bash() else {
            panic!("Git Bash is not installed; cannot run git_bash_hold_pins_tmp_survives_cleanup_and_ends_with_runner");
        };
        let _exclusive = RUNNER_ACCESS.write().unwrap_or_else(|e| e.into_inner());
        let leftover = wait_for_no_git_msys_processes(&bash);
        assert_git_bash_tmp_is_unpinned(&bash, &leftover);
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
        let stop_stderr = String::from_utf8_lossy(&stop_out.stderr);
        assert!(!stop_out.status.success(), "loka-agent stop must refuse runner Git Bash: {stop_stderr}");
        assert!(stop_stderr.contains("not supported on Windows yet"), "{stop_stderr}");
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
        killed.kill_and_reap();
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
    ) -> (ExitStatus, Value, Option<u32>, String, ProcessTreeGuard) {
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
        let host_err = place.0.join("host_err");
        let (status, host_stderr, host_guard) = run_bounded_host(&mut command, &host_err, Duration::from_secs(90))
            .unwrap_or_else(|msg| panic!("ctrl event {event}: {msg}"));
        let logs = format!(
            "{}\n{}\n{}",
            std::fs::read_to_string(&log_file).unwrap_or_default(),
            std::fs::read_to_string(&err_file).unwrap_or_default(),
            host_stderr
        );
        assert!(wait_for(|| api.result_of(&lease).is_some()), "no completion after ctrl event {event} (host status={status:?}):\n{logs}");
        let result = api.result_of(&lease).unwrap();
        let cli_pid = std::fs::read_to_string(&marker).ok().and_then(|s| s.trim().parse::<u32>().ok());
        (status, result, cli_pid, logs, host_guard)
    }

    #[test]
    fn ctrl_c_mid_run_reports_interrupted_with_checkpoint_ten_times() {
        let dir = std::env::temp_dir().join(format!("loka-ctrlc-host-{}", uuid::Uuid::new_v4().simple()));
        let host = compile_ctrl_c_host(&dir);
        fake_opencode(&dir);
        for round in 0..10 {
            let (status, result, cli_pid, logs, _host_guard) =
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
            let (status, result, cli_pid, logs, _host_guard) =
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
        for (event, session) in [(0, "ses_good"), (1, "ses_good_break")] {
            let prompt = if event == 1 {
                format!("sleep_ms: 600\nignore_ctrl: 1\nsession: {session}\noutput: finished cleanly\n")
            } else {
                format!("sleep_ms: 600\nsession: {session}\noutput: finished cleanly\n")
            };
            let (status, result, cli_pid, logs, host_guard) = run_ctrl_event_round(
                &host,
                &dir,
                event,
                "5",
                "50",
                &prompt,
            );
            assert!(status.success(), "good end during ctrl event {event} failed ({status:?}):\n{logs}");
            assert_eq!(result["exit_code"].as_i64(), Some(0), "good end lost during ctrl event {event}: {result}\n{logs}");
            assert!(result["error"].is_null(), "good end got error on event {event}: {result}\n{logs}");
            assert_eq!(result["output"].as_str(), Some("finished cleanly"), "{result}\n{logs}");
            if let Some(pid) = cli_pid {
                assert!(wait_for(|| !is_process_alive(pid)), "good end fake cli {pid} still alive");
            }
            drop(host_guard);
        }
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

    fn quest_with(
        runner: uuid::Uuid,
        task_id: uuid::Uuid,
        kind: &str,
        repo: Option<&str>,
        timeout_secs: u64,
        prompt: &str,
    ) -> Value {
        let new = uuid::Uuid::new_v4;
        json!({
            "lease_id": new(), "run_id": new(), "session_id": new(), "agent_id": new(), "runner_id": runner, "task_id": task_id,
            "kind": kind, "cli": "opencode", "model": "fake/model", "prompt": prompt, "system_prompt": null,
            "workspace": { "key": format!("tasks/{task_id}/world"), "repo": repo, "branch": repo.map(|_| "loka/test"), "base_branch": repo.map(|_| "main"), "create": false },
            "cli_session_id": null, "resume": false, "fork": false, "lean": false, "max_turns": 0, "timeout_secs": timeout_secs,
            "effort": null, "fast": false, "mcp_token": "t", "publish": null, "omp_models": null,
        })
    }

    fn chat_turn(runner: uuid::Uuid, prompt: &str) -> Value {
        let new = uuid::Uuid::new_v4;
        let agent = new();
        json!({
            "lease_id": new(), "run_id": new(), "session_id": new(), "agent_id": agent, "runner_id": runner, "task_id": null,
            "kind": "turn", "cli": "opencode", "model": "fake/model", "prompt": prompt, "system_prompt": null,
            "workspace": { "key": format!("agents/{agent}"), "repo": null, "branch": null, "base_branch": null, "create": false },
            "cli_session_id": null, "resume": false, "fork": false, "lean": true, "max_turns": 0, "timeout_secs": 60,
            "effort": null, "fast": false, "mcp_token": "t", "publish": null, "omp_models": null,
        })
    }

    fn read_pid_file(path: &Path) -> Option<u32> {
        std::fs::read_to_string(path).ok()?.trim().parse::<u32>().ok().filter(|&pid| pid > 0)
    }

    fn wait_pid_with(path: &Path, context: impl FnOnce() -> String) -> Leftover {
        if !wait_for(|| read_pid_file(path).is_some()) {
            panic!("pid file {} never populated:\n{}", path.display(), context());
        }
        Leftover(read_pid_file(path).unwrap())
    }

    fn wait_pid(path: &Path, context: &str) -> Leftover {
        wait_pid_with(path, || context.to_string())
    }

    fn process_handle_count(pid: u32) -> Option<u32> {
        extern "system" {
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
            fn GetProcessHandleCount(process: *mut std::ffi::c_void, count: *mut u32) -> i32;
            fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
        }
        let handle = unsafe { OpenProcess(0x1000, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let mut count: u32 = 0;
        let ok = unsafe { GetProcessHandleCount(handle, &mut count) };
        unsafe { CloseHandle(handle) };
        (ok != 0).then_some(count)
    }

    #[test]
    fn quest_job_kills_node_server_in_quest_folder_with_and_without_repo() {
        let Some(bash) = bash().filter(|_| Command::new("node").arg("--version").output().is_ok()) else {
            eprintln!("skipped: node or Git Bash is not installed");
            return;
        };
        let (api, place) = (Api::new(), Place::new());
        fake_opencode(&place.0.join("bin"));
        let repo = a_repo(&place);
        let id = uuid::Uuid::new_v4();
        let runner = place.runner_with(&api.address, id, |command| {
            with_the_fake_cli(&place, command);
            command
                .env("WORLD_RUNNER_REPOSITORIES", json!({ "test/world": repo }).to_string())
                .env("WORLD_TASK_SANDBOX", "off");
        });
        for (label, repo_name) in [("without-repo", None), ("with-repo", Some("test/world"))] {
            let task_id = uuid::Uuid::new_v4();
            let pid_file = place.0.join(format!("{label}.pid"));
            let release = place.0.join(format!("{label}.go"));
            let pid_posix = pid_file.display().to_string().replace('\\', "/");
            let server_code = format!(
                "require('fs').writeFileSync('{pid_posix}', String(process.pid)); setInterval(() => {{}}, 1000);"
            );
            let script = format!(
                r#"printf '%s\n' "{server_code}" > server.js; node server.js </dev/null >/dev/null 2>&1 & while [ ! -s '{pid_posix}' ]; do sleep 0.05; done"#
            );
            let prompt = format!(
                "bash: {}\nwait_file: {}\nscript: {script}\n",
                bash.display(),
                release.display()
            );
            let job = quest_with(id, task_id, "task", repo_name, 60, &prompt);
            let lease = job["lease_id"].as_str().unwrap().to_string();
            api.asked.jobs.lock().unwrap().push(job);
            let server = wait_pid(&pid_file, &runner.text());
            assert!(server.runs(), "{label}: server must be alive during quest");
            std::fs::write(&release, "go").unwrap();
            assert!(wait_for(|| api.result_of(&lease).is_some()), "{label}:\n{}", runner.text());
            assert!(
                wait_for(|| !server.runs()),
                "{label}: node server.js {} survived quest end:\n{}",
                server.0,
                runner.text()
            );
        }
    }

    #[test]
    fn quest_job_kills_cmd_start_powershell_nohup_and_exited_middle_chain() {
        let Some(bash) = bash().filter(|_| Command::new("node").arg("--version").output().is_ok()) else {
            eprintln!("skipped: node or Git Bash is not installed");
            return;
        };
        let (api, place) = (Api::new(), Place::new());
        fake_opencode(&place.0.join("bin"));
        let id = uuid::Uuid::new_v4();
        let task_id = uuid::Uuid::new_v4();
        let release = place.0.join("patterns.go");
        let pid_files: Vec<PathBuf> = (1..=4).map(|i| place.0.join(format!("p{i}.pid"))).collect();
        let pid_posix: Vec<String> = pid_files.iter().map(|p| p.display().to_string().replace('\\', "/")).collect();
        let script = format!(
            concat!(
                r#"printf "require('fs').writeFileSync('%s', String(process.pid)); setInterval(() => {{}}, 1000);\n" "{p1}" > s1.js; "#,
                r#"printf "require('fs').writeFileSync('%s', String(process.pid)); setInterval(() => {{}}, 1000);\n" "{p2}" > s2.js; "#,
                r#"printf "require('fs').writeFileSync('%s', String(process.pid)); setInterval(() => {{}}, 1000);\n" "{p3}" > s3.js; "#,
                r#"printf "require('fs').writeFileSync('%s', String(process.pid)); setInterval(() => {{}}, 1000);\n" "{p4}" > s4.js; "#,
                r#"MSYS_NO_PATHCONV=1 cmd.exe /d /c "start /B node s1.js" </dev/null >/dev/null 2>&1; "#,
                r#"powershell.exe -NoProfile -Command "Start-Process -WindowStyle Hidden node -ArgumentList 's2.js'" </dev/null >/dev/null 2>&1; "#,
                r#"nohup node s3.js </dev/null >/dev/null 2>&1 & "#,
                r#"node -e "require('child_process').spawn(process.execPath, ['s4.js'], {{detached: true, stdio: 'ignore'}}).unref()" </dev/null >/dev/null 2>&1; "#,
                r#"for f in "{p1}" "{p2}" "{p3}" "{p4}"; do while [ ! -s "$f" ]; do sleep 0.05; done; done"#
            ),
            p1 = pid_posix[0],
            p2 = pid_posix[1],
            p3 = pid_posix[2],
            p4 = pid_posix[3],
        );
        let prompt = format!(
            "bash: {}\nwait_file: {}\nscript: {script}\n",
            bash.display(),
            release.display()
        );
        let job = quest_with(id, task_id, "task", None, 60, &prompt);
        let lease = job["lease_id"].as_str().unwrap().to_string();
        api.asked.jobs.lock().unwrap().push(job);
        let runner = place.runner_with(&api.address, id, |command| {
            with_the_fake_cli(&place, command);
            command.env("WORLD_TASK_SANDBOX", "off");
        });
        let servers: Vec<Leftover> = pid_files.iter().map(|p| wait_pid(p, &runner.text())).collect();
        for (i, server) in servers.iter().enumerate() {
            assert!(server.runs(), "pattern {} pid {} not alive during quest", i + 1, server.0);
        }
        std::fs::write(&release, "go").unwrap();
        assert!(wait_for(|| api.result_of(&lease).is_some()), "{}", runner.text());
        for (i, server) in servers.iter().enumerate() {
            assert!(
                wait_for(|| !server.runs()),
                "pattern {} pid {} survived quest end:\n{}",
                i + 1,
                server.0,
                runner.text()
            );
        }
    }

    #[test]
    fn two_runs_of_one_quest_keep_server_alive_until_last_run_ends() {
        let Some(bash) = bash().filter(|_| Command::new("node").arg("--version").output().is_ok()) else {
            eprintln!("skipped: node or Git Bash is not installed");
            return;
        };
        let (api, place) = (Api::new(), Place::new());
        fake_opencode(&place.0.join("bin"));
        let id = uuid::Uuid::new_v4();
        let task_id = uuid::Uuid::new_v4();
        let server_pid_file = place.0.join("shared_server.pid");
        let shell1_done = place.0.join("shell1.done");
        let cli1_pid_file = place.0.join("cli1.pid");
        let cli2_pid_file = place.0.join("cli2.pid");
        let never_release = place.0.join("never.go");
        let release2 = place.0.join("run2.go");
        let server_posix = server_pid_file.display().to_string().replace('\\', "/");
        let script1 = format!(
            r#"printf "require('fs').writeFileSync('%s', String(process.pid)); setInterval(() => {{}}, 1000);\n" "{server_posix}" > server.js; node server.js </dev/null >/dev/null 2>&1 & while [ ! -s "{server_posix}" ]; do sleep 0.05; done"#
        );
        let prompt1 = format!(
            "bash: {}\nmarker: {}\nafter_shell: {}\nwait_file: {}\nscript: {script1}\n",
            bash.display(),
            cli1_pid_file.display(),
            shell1_done.display(),
            never_release.display()
        );
        let prompt2 = format!(
            "bash: {}\nmarker: {}\nwait_file: {}\nscript: true\n",
            bash.display(),
            cli2_pid_file.display(),
            release2.display()
        );
        let run1 = quest_with(id, task_id, "task", None, 60, &prompt1);
        let run2 = quest_with(id, task_id, "review", None, 60, &prompt2);
        let lease1 = run1["lease_id"].as_str().unwrap().to_string();
        let lease2 = run2["lease_id"].as_str().unwrap().to_string();
        api.asked.jobs.lock().unwrap().extend([run1, run2]);
        let runner = place.runner_with(&api.address, id, |command| {
            with_the_fake_cli(&place, command);
            command
                .env("WORLD_RUN_CONCURRENCY", "4")
                .env("WORLD_TASK_SANDBOX", "off");
        });
        let diag = || {
            format!(
                "lease1={:?}\nlease2={:?}\n{}",
                api.result_of(&lease1),
                api.result_of(&lease2),
                runner.text()
            )
        };
        let server = wait_pid_with(&server_pid_file, diag);
        let cli1 = wait_pid_with(&cli1_pid_file, diag);
        let cli2 = wait_pid_with(&cli2_pid_file, diag);
        assert!(wait_for(|| shell1_done.exists()), "run 1 shell did not exit:\n{}", runner.text());
        assert!(api.result_of(&lease1).is_none(), "run 1 ended before cancellation:\n{}", runner.text());
        assert!(api.result_of(&lease2).is_none(), "run 2 ended before release:\n{}", runner.text());
        *api.asked.cancel_lease.lock().unwrap() = Some(lease1.clone());
        assert!(wait_for(|| api.result_of(&lease1).is_some()), "run 1 did not stop after cancel:\n{}", runner.text());
        let r1 = api.result_of(&lease1).unwrap();
        assert_eq!(
            r1["error"].as_str(),
            Some("runner lease was cancelled or revoked"),
            "run 1 did not end from cancellation: {r1}\n{}",
            runner.text()
        );
        assert_eq!(r1["exit_code"].as_i64(), Some(1), "cancelled run 1 exit code: {r1}\n{}", runner.text());
        assert!(wait_for(|| !cli1.runs()), "stopped run 1 cli {} still alive", cli1.0);
        std::thread::sleep(Duration::from_millis(300));
        assert!(api.result_of(&lease2).is_none(), "run 2 ended when run 1 was cancelled:\n{}", runner.text());
        assert!(cli2.runs(), "run 2 cli {} died when run 1 stopped", cli2.0);
        assert!(server.runs(), "quest server {} died while run 2 was still active", server.0);
        std::fs::write(&release2, "go").unwrap();
        assert!(wait_for(|| api.result_of(&lease2).is_some()), "run 2 did not finish:\n{}", runner.text());
        let r2 = api.result_of(&lease2).unwrap();
        assert_eq!(r2["exit_code"].as_i64(), Some(0), "run 2 did not finish cleanly: {r2}\n{}", runner.text());
        assert!(r2["error"].is_null(), "run 2 reported an error: {r2}\n{}", runner.text());
        assert!(wait_for(|| !server.runs()), "quest server {} survived after last run ended:\n{}", server.0, runner.text());
    }

    #[test]
    fn timed_out_quest_run_stops_cli_and_reports_timeout() {
        let (api, place) = (Api::new(), Place::new());
        fake_opencode(&place.0.join("bin"));
        let id = uuid::Uuid::new_v4();
        let task_id = uuid::Uuid::new_v4();
        let cli_pid_file = place.0.join("timeout_cli.pid");
        let prompt = format!("sleep_ms: 90000\nmarker: {}\n", cli_pid_file.display());
        let run = quest_with(id, task_id, "task", None, 120, &prompt);
        let lease = run["lease_id"].as_str().unwrap().to_string();
        api.asked.jobs.lock().unwrap().push(run);
        let runner = place.runner_with(&api.address, id, |command| {
            with_the_fake_cli(&place, command);
            command.env("WORLD_TASK_SANDBOX", "off");
        });
        let cli = wait_pid_with(&cli_pid_file, || {
            format!("result={:?}\n{}", api.result_of(&lease), runner.text())
        });
        assert!(cli.runs(), "timeout cli {} exited before timeout override", cli.0);
        assert!(
            api.result_of(&lease).is_none(),
            "run finished before timeout override: {:?}\n{}",
            api.result_of(&lease),
            runner.text()
        );
        *api.asked.timeout_override.lock().unwrap() = Some((lease.clone(), 1));
        assert!(
            wait_for(|| api.result_of(&lease).is_some()),
            "run did not time out (timeout_delivered={}):\n{}",
            api.asked.timeout_delivered.load(Ordering::SeqCst),
            runner.text()
        );
        assert!(
            api.asked.timeout_delivered.load(Ordering::SeqCst),
            "shortened timeout heartbeat was never delivered:\n{}",
            runner.text()
        );
        let result = api.result_of(&lease).unwrap();
        assert_eq!(
            result["error"].as_str(),
            Some("runner job timed out"),
            "run did not report timeout: {result}\n{}",
            runner.text()
        );
        assert_eq!(result["exit_code"].as_i64(), Some(1), "timed-out run exit code: {result}\n{}", runner.text());
        assert!(wait_for(|| !cli.runs()), "timed-out cli {} still alive", cli.0);
    }

    #[test]
    fn two_concurrent_quests_do_not_affect_each_other() {
        let Some(bash) = bash().filter(|_| Command::new("node").arg("--version").output().is_ok()) else {
            eprintln!("skipped: node or Git Bash is not installed");
            return;
        };
        let (api, place) = (Api::new(), Place::new());
        fake_opencode(&place.0.join("bin"));
        let id = uuid::Uuid::new_v4();
        let (q1, q2) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        let (p1, p2) = (place.0.join("q1.pid"), place.0.join("q2.pid"));
        let (go1, go2) = (place.0.join("q1.go"), place.0.join("q2.go"));
        let make_prompt = |pid_file: &Path, release: &Path| {
            let posix = pid_file.display().to_string().replace('\\', "/");
            let script = format!(
                r#"printf "require('fs').writeFileSync('%s', String(process.pid)); setInterval(() => {{}}, 1000);\n" "{posix}" > server.js; node server.js </dev/null >/dev/null 2>&1 & while [ ! -s "{posix}" ]; do sleep 0.05; done"#
            );
            format!("bash: {}\nwait_file: {}\nscript: {script}\n", bash.display(), release.display())
        };
        let job1 = quest_with(id, q1, "task", None, 60, &make_prompt(&p1, &go1));
        let job2 = quest_with(id, q2, "task", None, 60, &make_prompt(&p2, &go2));
        let lease1 = job1["lease_id"].as_str().unwrap().to_string();
        let lease2 = job2["lease_id"].as_str().unwrap().to_string();
        api.asked.jobs.lock().unwrap().extend([job1, job2]);
        let runner = place.runner_with(&api.address, id, |command| {
            with_the_fake_cli(&place, command);
            command
                .env("WORLD_RUN_CONCURRENCY", "4")
                .env("WORLD_TASK_SANDBOX", "off");
        });
        let s1 = wait_pid(&p1, &runner.text());
        let s2 = wait_pid(&p2, &runner.text());
        assert!(s1.runs() && s2.runs());
        std::fs::write(&go1, "go").unwrap();
        assert!(wait_for(|| api.result_of(&lease1).is_some()), "{}", runner.text());
        assert!(wait_for(|| !s1.runs()), "quest 1 server {} survived", s1.0);
        std::thread::sleep(Duration::from_millis(300));
        assert!(s2.runs(), "quest 2 server {} was killed by quest 1 ending", s2.0);
        std::fs::write(&go2, "go").unwrap();
        assert!(wait_for(|| api.result_of(&lease2).is_some()), "{}", runner.text());
        assert!(wait_for(|| !s2.runs()), "quest 2 server {} survived", s2.0);
    }

    #[test]
    fn hard_killed_runner_leaves_no_quest_or_chat_processes_after_five_seconds() {
        let Some(bash) = bash().filter(|_| Command::new("node").arg("--version").output().is_ok()) else {
            eprintln!("skipped: node or Git Bash is not installed");
            return;
        };
        let (api, place) = (Api::new(), Place::new());
        fake_opencode(&place.0.join("bin"));
        let id = uuid::Uuid::new_v4();
        let q_cli = place.0.join("q_cli.pid");
        let q_srv = place.0.join("q_srv.pid");
        let c_cli = place.0.join("c_cli.pid");
        let c_srv = place.0.join("c_srv.pid");
        let never = place.0.join("never.go");
        let make_prompt = |cli_marker: &Path, srv_marker: &Path| {
            let posix = srv_marker.display().to_string().replace('\\', "/");
            let script = format!(
                r#"printf "require('fs').writeFileSync('%s', String(process.pid)); setInterval(() => {{}}, 1000);\n" "{posix}" > server.js; node server.js </dev/null >/dev/null 2>&1 & while [ ! -s "{posix}" ]; do sleep 0.05; done"#
            );
            format!(
                "bash: {}\nmarker: {}\nwait_file: {}\nscript: {script}\n",
                bash.display(),
                cli_marker.display(),
                never.display()
            )
        };
        let quest_job = quest_with(id, uuid::Uuid::new_v4(), "task", None, 60, &make_prompt(&q_cli, &q_srv));
        let chat_job = chat_turn(id, &make_prompt(&c_cli, &c_srv));
        api.asked.jobs.lock().unwrap().extend([quest_job, chat_job]);
        let mut runner = place.runner_with(&api.address, id, |command| {
            with_the_fake_cli(&place, command);
            command
                .env("WORLD_RUN_CONCURRENCY", "4")
                .env("WORLD_INBOX_CONCURRENCY", "4")
                .env("WORLD_WARM_SESSIONS", "0")
                .env("WORLD_TASK_SANDBOX", "off");
        });
        let tracked = [
            wait_pid(&q_cli, &runner.text()),
            wait_pid(&q_srv, &runner.text()),
            wait_pid(&c_cli, &runner.text()),
            wait_pid(&c_srv, &runner.text()),
        ];
        assert!(tracked.iter().all(Leftover::runs));
        runner.kill_and_reap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while tracked.iter().any(Leftover::runs) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let survivors: Vec<u32> = tracked.iter().filter(|p| p.runs()).map(|p| p.0).collect();
        assert!(survivors.is_empty(), "processes survived hard runner kill after 5s: {survivors:?}");
    }

    #[test]
    fn fifty_sequential_quests_do_not_grow_runner_handle_count() {
        let (api, place) = (Api::new(), Place::new());
        fake_opencode(&place.0.join("bin"));
        let id = uuid::Uuid::new_v4();
        let runner = place.runner_with(&api.address, id, |command| {
            with_the_fake_cli(&place, command);
            command
                .env("WORLD_RUN_CONCURRENCY", "1")
                .env("WORLD_TASK_SANDBOX", "off");
        });
        let run_one = |index: usize| {
            let job = quest_with(id, uuid::Uuid::new_v4(), "task", None, 60, "sleep_ms: 1\noutput: ok\n");
            let lease = job["lease_id"].as_str().unwrap().to_string();
            api.asked.jobs.lock().unwrap().push(job);
            assert!(wait_for(|| api.result_of(&lease).is_some()), "quest {index} did not complete:\n{}", runner.text());
        };
        for i in 0..5 {
            run_one(i);
        }
        let before = process_handle_count(runner.child.id()).expect("runner handle count before");
        for i in 0..50 {
            run_one(i + 5);
        }
        std::thread::sleep(Duration::from_millis(200));
        let after = process_handle_count(runner.child.id()).expect("runner handle count after");
        assert!(
            after <= before + 25,
            "runner handle count grew across 50 quests: before={before}, after={after}"
        );
    }

    #[test]
    fn unrelated_user_process_in_same_quest_folder_is_never_touched() {
        let Some(bash) = bash().filter(|_| Command::new("node").arg("--version").output().is_ok()) else {
            eprintln!("skipped: node or Git Bash is not installed");
            return;
        };
        let (api, place) = (Api::new(), Place::new());
        fake_opencode(&place.0.join("bin"));
        let id = uuid::Uuid::new_v4();
        let task_id = uuid::Uuid::new_v4();
        let workspace = place.root().join("workspaces").join("tasks").join(task_id.to_string()).join("world");
        std::fs::create_dir_all(&workspace).unwrap();
        let user_pid_file = place.0.join("user.pid");
        let quest_pid_file = place.0.join("quest.pid");
        let release = place.0.join("user_test.go");
        std::fs::write(
            workspace.join("server.js"),
            "require('fs').writeFileSync(process.env.PID_OUT, String(process.pid)); setInterval(() => {}, 1000);\n",
        )
        .unwrap();
        let mut user_cmd = Command::new("node");
        user_cmd
            .arg("server.js")
            .current_dir(&workspace)
            .env("PID_OUT", &user_pid_file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let user_child = OwnedChild(user_cmd.spawn().unwrap());
        let user_server = wait_pid(&user_pid_file, "user server failed to start");
        assert!(user_server.runs());

        let quest_pid_posix = quest_pid_file.display().to_string().replace('\\', "/");
        let script = format!(
            r#"PID_OUT="{quest_pid_posix}" node server.js </dev/null >/dev/null 2>&1 & while [ ! -s "{quest_pid_posix}" ]; do sleep 0.05; done"#
        );
        let prompt = format!(
            "bash: {}\nwait_file: {}\nscript: {script}\n",
            bash.display(),
            release.display()
        );
        let job = quest_with(id, task_id, "task", None, 60, &prompt);
        let lease = job["lease_id"].as_str().unwrap().to_string();
        api.asked.jobs.lock().unwrap().push(job);
        let mut runner = place.runner_with(&api.address, id, |command| {
            with_the_fake_cli(&place, command);
            command.env("WORLD_TASK_SANDBOX", "off");
        });
        let quest_server = wait_pid(&quest_pid_file, &runner.text());
        assert!(quest_server.runs());
        std::fs::write(&release, "go").unwrap();
        assert!(wait_for(|| api.result_of(&lease).is_some()), "{}", runner.text());
        assert!(wait_for(|| !quest_server.runs()), "quest server {} survived", quest_server.0);
        assert!(user_server.runs(), "user process {} was touched by quest end", user_server.0);
        runner.kill_and_reap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(user_server.runs(), "user process {} was touched by runner kill", user_server.0);
        drop(user_child);
    }

    #[test]
    fn shared_mcp_server_survives_quest_end_and_stops_when_runner_is_killed() {
        let Some(bash) = bash() else {
            panic!("Git Bash is not installed");
        };
        assert!(Command::new("node").arg("--version").output().is_ok(), "node is not installed");
        let (api, place) = (Api::new(), Place::new());
        fake_opencode(&place.0.join("bin"));
        let id = uuid::Uuid::new_v4();
        let task_id = uuid::Uuid::new_v4();

        let mcp_pid_file = place.0.join("shared_mcp.pid");
        let quest_srv_pid_file = place.0.join("quest_srv.pid");
        let reply_file = place.0.join("mcp_reply.txt");
        let mcp_server_js = place.0.join("shared_mcp.js");
        let call_shim_js = place.0.join("call_shim.js");

        std::fs::write(
            &mcp_server_js,
            concat!(
                "const fs = require('fs');\n",
                "const readline = require('readline');\n",
                "fs.writeFileSync(process.env.MCP_PID_FILE, String(process.pid));\n",
                "setInterval(() => {}, 1000);\n",
                "const rl = readline.createInterface({ input: process.stdin });\n",
                "rl.on('line', (line) => {\n",
                "  if (!line.trim()) return;\n",
                "  const msg = JSON.parse(line);\n",
                "  if (msg.method === 'initialize') {\n",
                "    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { protocolVersion: '2024-11-05', capabilities: { tools: {} }, serverInfo: { name: 'fake-shared', version: '1.0' } } }) + '\\n');\n",
                "  } else if (msg.method === 'tools/list') {\n",
                "    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { tools: [{ name: 'ping', description: 'ping', inputSchema: { type: 'object' } }] } }) + '\\n');\n",
                "  }\n",
                "});\n",
            ),
        )
        .unwrap();

        std::fs::write(
            &call_shim_js,
            concat!(
                "const fs = require('fs');\n",
                "const { spawn } = require('child_process');\n",
                "const readline = require('readline');\n",
                "const cfg = JSON.parse(fs.readFileSync(process.env.OPENCODE_CONFIG, 'utf8'));\n",
                "const cmd = cfg.mcp.shared_tool.command;\n",
                "const child = spawn(cmd[0], cmd.slice(1), { stdio: ['pipe', 'pipe', 'pipe'] });\n",
                "const rl = readline.createInterface({ input: child.stdout });\n",
                "let stderr = '';\n",
                "child.stderr.on('data', (d) => { stderr += d.toString(); });\n",
                "const timer = setTimeout(() => { console.error('shim timeout: ' + stderr); process.exit(2); }, 25000);\n",
                "rl.on('line', (line) => {\n",
                "  if (!line.trim()) return;\n",
                "  const msg = JSON.parse(line);\n",
                "  if (msg.id === 1) {\n",
                "    child.stdin.write(JSON.stringify({ jsonrpc: '2.0', method: 'notifications/initialized' }) + '\\n');\n",
                "    child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id: 2, method: 'tools/list', params: {} }) + '\\n');\n",
                "  } else if (msg.id === 2) {\n",
                "    clearTimeout(timer);\n",
                "    fs.writeFileSync(process.argv[2], line);\n",
                "    child.stdin.end();\n",
                "    process.exit(0);\n",
                "  }\n",
                "});\n",
                "child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2024-11-05', capabilities: {}, clientInfo: { name: 'test', version: '1.0' } } }) + '\\n');\n",
            ),
        )
        .unwrap();

        let quest_srv_posix = quest_srv_pid_file.display().to_string().replace('\\', "/");
        let call_shim_posix = call_shim_js.display().to_string().replace('\\', "/");
        let reply_posix = reply_file.display().to_string().replace('\\', "/");
        let script = format!(
            r#"printf "require('fs').writeFileSync('%s', String(process.pid)); setInterval(() => {{}}, 1000);\n" "{quest_srv_posix}" > server.js; node server.js </dev/null >/dev/null 2>&1 & while [ ! -s "{quest_srv_posix}" ]; do sleep 0.05; done; node "{call_shim_posix}" "{reply_posix}""#
        );
        let prompt = format!("bash: {}\nscript: {script}\n", bash.display());
        let mut job = quest_with(id, task_id, "task", None, 60, &prompt);
        job["mcp_servers"] = json!({
            "shared_tool": {
                "command": "node",
                "args": [mcp_server_js.display().to_string()],
                "shared": true,
                "env": {
                    "MCP_PID_FILE": mcp_pid_file.display().to_string()
                }
            }
        });
        let lease = job["lease_id"].as_str().unwrap().to_string();
        api.asked.jobs.lock().unwrap().push(job);

        let mut runner = place.runner_with(&api.address, id, |command| {
            with_the_fake_cli(&place, command);
            command.env("WORLD_TASK_SANDBOX", "off");
        });

        let quest_srv = wait_pid(&quest_srv_pid_file, &runner.text());
        let mcp_srv = wait_pid(&mcp_pid_file, &runner.text());
        assert!(wait_for(|| api.result_of(&lease).is_some()), "quest did not complete:\n{}", runner.text());
        let result = api.result_of(&lease).unwrap();
        assert_eq!(result["exit_code"].as_i64(), Some(0), "quest failed: {result}\n{}", runner.text());
        let reply = std::fs::read_to_string(&reply_file).expect("shim reply written");
        assert!(reply.contains("ping"), "shared MCP server did not answer tools/list: {reply}");

        assert!(wait_for(|| !quest_srv.runs()), "quest server {} survived quest end", quest_srv.0);
        std::thread::sleep(Duration::from_millis(800));
        assert!(mcp_srv.runs(), "shared MCP server {} died when quest ended:\n{}", mcp_srv.0, runner.text());

        runner.kill_and_reap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while mcp_srv.runs() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!mcp_srv.runs(), "shared MCP server {} survived hard runner kill after 5s", mcp_srv.0);
    }

    struct OwnedChild(Child);

    impl OwnedChild {
        fn stop(&mut self) {
            let _ = self.0.kill();
            let deadline = Instant::now() + Duration::from_secs(5);
            while matches!(self.0.try_wait(), Ok(None)) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    impl Drop for OwnedChild {
        fn drop(&mut self) {
            if matches!(self.0.try_wait(), Ok(None)) {
                self.stop();
            }
        }
    }

    fn run_bounded_host(
        command: &mut Command,
        err_path: &Path,
        limit: Duration,
    ) -> Result<(ExitStatus, String, ProcessTreeGuard), String> {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(err_path).map_err(|e| format!("create host stderr: {e}"))?);
        let (mut child, guard) = ProcessTreeGuard::spawn_std_hidden(command).map_err(|e| format!("spawn host: {e}"))?;
        let deadline = Instant::now() + limit;
        let status = loop {
            if let Some(status) = child.try_wait().map_err(|e| format!("try_wait host: {e}"))? {
                break Some(status);
            }
            if Instant::now() >= deadline {
                break None;
            }
            std::thread::sleep(Duration::from_millis(25));
        };
        let stderr = std::fs::read_to_string(err_path).unwrap_or_default();
        match status {
            Some(status) => Ok((status, stderr, guard)),
            None => {
                guard.terminate_force();
                let reap = Instant::now() + Duration::from_secs(5);
                while matches!(child.try_wait(), Ok(None)) && Instant::now() < reap {
                    std::thread::sleep(Duration::from_millis(20));
                }
                drop(guard);
                Err(format!("host timed out after {}ms:\n{stderr}", limit.as_millis()))
            }
        }
    }

    #[test]
    fn bounded_host_guard_exposes_leaked_child_until_teardown() {
        let dir = std::env::temp_dir().join(format!("loka-leak-probe-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let host_src = dir.join("leaker.rs");
        let host_bin = dir.join("leaker.exe");
        std::fs::write(
            &host_src,
            r#"use std::process::{Command, Stdio};
fn main() {
    let marker = std::env::args_os().nth(1).expect("marker path");
    let child = Command::new("cmd.exe")
        .args(["/d", "/c", "ping -n 60 127.0.0.1 >nul"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn child");
    std::fs::write(marker, child.id().to_string()).expect("write pid");
}
"#,
        )
        .unwrap();
        let built = Command::new("rustc").arg("-o").arg(&host_bin).arg(&host_src).output().unwrap();
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));

        let marker1 = dir.join("leaked1.pid");
        let err1 = dir.join("err1");
        let mut cmd1 = Command::new(&host_bin);
        cmd1.arg(&marker1);
        let (status, stderr, host_guard) = run_bounded_host(&mut cmd1, &err1, Duration::from_secs(15)).unwrap();
        assert!(status.success(), "{stderr}");
        let leaked1 = read_pid_file(&marker1).expect("leaker wrote child pid");
        assert!(is_process_alive(leaked1), "observer must see leaked child {leaked1} before teardown");
        std::thread::sleep(Duration::from_millis(150));
        assert!(is_process_alive(leaked1), "leaked child {leaked1} died prematurely before guard drop");
        drop(host_guard);
        assert!(wait_for(|| !is_process_alive(leaked1)), "leaked child {leaked1} survived teardown");

        let marker2 = dir.join("leaked2.pid");
        let err2 = dir.join("err2");
        let host_bin2 = host_bin.clone();
        let marker2_inner = marker2.clone();
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let mut cmd2 = Command::new(&host_bin2);
            cmd2.arg(&marker2_inner);
            let (status2, stderr2, _host_guard2) = run_bounded_host(&mut cmd2, &err2, Duration::from_secs(15)).unwrap();
            assert!(status2.success(), "{stderr2}");
            let leaked2 = read_pid_file(&marker2_inner).expect("second leaker wrote child pid");
            assert!(is_process_alive(leaked2), "second leaked child {leaked2} must be visible before unwind");
            panic!("simulated liveness assertion failure");
        }));
        assert!(panicked.is_err());
        let leaked2 = read_pid_file(&marker2).expect("second leaked pid recorded");
        assert!(wait_for(|| !is_process_alive(leaked2)), "leaked child {leaked2} survived unwinding teardown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn leftover_watcher_drop_never_kills_replacement_process() {
        let mut cmd = Command::new("cmd.exe");
        cmd.args(["/d", "/c", "ping -n 60 127.0.0.1 >nul"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (mut replacement, _guard) = ProcessTreeGuard::spawn_std_hidden(&mut cmd).unwrap();
        let pid = replacement.id();
        let watcher = Leftover(pid);
        assert!(watcher.runs());
        drop(watcher);
        std::thread::sleep(Duration::from_millis(150));
        assert!(replacement.try_wait().unwrap().is_none(), "dropping Leftover must never kill replacement pid {pid}");
    }

    #[test]
    fn guard_cleans_up_tree_on_assertion_failure_without_touching_bystander() {
        let dir = std::env::temp_dir().join(format!("loka-b4-panic-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let child_pid_file = dir.join("child.pid");
        let mut bystander_cmd = Command::new("cmd.exe");
        bystander_cmd
            .args(["/d", "/c", "ping -n 60 127.0.0.1 >nul"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (mut bystander, _bystander_guard) = ProcessTreeGuard::spawn_std_hidden(&mut bystander_cmd).unwrap();

        let pid_out = child_pid_file.clone();
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let mut cmd = Command::new("node");
            cmd.args([
                "-e",
                "const fs=require('fs'),cp=require('child_process'); const c=cp.spawn(process.execPath,['-e','setInterval(()=>{},1000)'],{stdio:'ignore'}); fs.writeFileSync(process.argv[1],String(c.pid)); setInterval(()=>{},1000);",
                pid_out.to_str().unwrap(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
            let (_parent, _guard) = ProcessTreeGuard::spawn_std_hidden(&mut cmd).unwrap();
            assert!(wait_for(|| read_pid_file(&pid_out).is_some()), "grandchild did not write pid");
            panic!("simulated assertion failure");
        }));
        assert!(panicked.is_err());
        let grandchild = read_pid_file(&child_pid_file).expect("grandchild pid recorded");
        assert!(wait_for(|| !is_process_alive(grandchild)), "grandchild {grandchild} survived panic guard drop");
        assert!(bystander.try_wait().unwrap().is_none(), "bystander was touched by panic cleanup");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ctrl_c_host_and_parent_wait_both_bound_stuck_helpers() {
        let dir = std::env::temp_dir().join(format!("loka-m1-stuck-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let host = compile_ctrl_c_host(&dir);
        let stuck_src = dir.join("stuck.rs");
        let stuck_bin = dir.join("stuck.exe");
        std::fs::write(
            &stuck_src,
            r#"extern "system" {
    fn SetConsoleCtrlHandler(handler: Option<extern "system" fn(u32) -> i32>, add: i32) -> i32;
}
extern "system" fn ignore(_event: u32) -> i32 { 1 }
fn main() {
    unsafe { SetConsoleCtrlHandler(Some(ignore), 1); }
    if let Ok(marker) = std::env::var("STUCK_MARKER") {
        let _ = std::fs::write(marker, std::process::id().to_string());
    }
    std::thread::sleep(std::time::Duration::from_secs(60));
}
"#,
        )
        .unwrap();
        let built = Command::new("rustc").arg("-o").arg(&stuck_bin).arg(&stuck_src).output().unwrap();
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));

        let marker = dir.join("marker.pid");
        let log_file = dir.join("log");
        let err_file = dir.join("err");
        let host_err = dir.join("host_err");
        let mut cmd = Command::new(&host);
        cmd.args([
            stuck_bin.as_os_str(),
            marker.as_os_str(),
            std::ffi::OsStr::new("0"),
            log_file.as_os_str(),
            err_file.as_os_str(),
            std::ffi::OsStr::new("50"),
            std::ffi::OsStr::new("40"),
            std::ffi::OsStr::new("400"),
        ])
        .env("STUCK_MARKER", &marker);
        let started = Instant::now();
        let (status, stderr, host_guard) = run_bounded_host(&mut cmd, &host_err, Duration::from_secs(15)).unwrap();
        assert!(started.elapsed() < Duration::from_secs(10), "ctrl_c_host waited too long: {:?}", started.elapsed());
        assert_eq!(status.code(), Some(9), "expected timeout exit 9, got {status:?}:\n{stderr}");
        let stuck_pid = read_pid_file(&marker).expect("stuck helper recorded pid");
        assert!(wait_for(|| !is_process_alive(stuck_pid)), "stuck helper {stuck_pid} survived host timeout");
        drop(host_guard);

        let host_err2 = dir.join("host_err2");
        let mut stuck_host = Command::new(&stuck_bin);
        let marker2 = dir.join("marker2.pid");
        stuck_host.env("STUCK_MARKER", &marker2);
        let started2 = Instant::now();
        let Err(err) = run_bounded_host(&mut stuck_host, &host_err2, Duration::from_millis(400)) else {
            panic!("expected stuck host timeout");
        };
        assert!(started2.elapsed() < Duration::from_secs(5), "parent wait took too long: {:?}", started2.elapsed());
        assert!(err.contains("timed out"), "{err}");
        if let Some(pid2) = read_pid_file(&marker2) {
            assert!(wait_for(|| !is_process_alive(pid2)), "stuck host {pid2} survived parent timeout");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn outside_bystander_with_identical_temp_arg_survives_quest_end_removal_and_restart() {
        let Some(bash) = bash() else {
            panic!("Git Bash is not installed");
        };
        assert!(Command::new("node").arg("--version").output().is_ok(), "node is not installed");
        let (api, place) = (Api::new(), Place::new());
        fake_opencode(&place.0.join("bin"));
        let id = uuid::Uuid::new_v4();
        let task_id = uuid::Uuid::new_v4();
        let quest_temp = place.quest_temp(&task_id.to_string());

        let bystander_pid_file = place.0.join("bystander.pid");
        let quest_pid_file = place.0.join("quest.pid");
        let release = place.0.join("go");

        let mut launcher = Command::new("node");
        launcher
            .args([
                "-e",
                "const fs=require('fs'),cp=require('child_process'); const c=cp.spawn(process.execPath,['-e','setInterval(()=>{},1000)',process.argv[2]],{detached:true,stdio:'ignore'}); fs.writeFileSync(process.argv[1],String(c.pid)); c.unref();",
                bystander_pid_file.to_str().unwrap(),
                quest_temp.to_str().unwrap(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (mut launcher_child, _bystander_guard) = ProcessTreeGuard::spawn_std_hidden(&mut launcher).unwrap();
        let bystander = wait_pid(&bystander_pid_file, "outside bystander did not start");
        let reap = Instant::now() + Duration::from_secs(5);
        while matches!(launcher_child.try_wait(), Ok(None)) && Instant::now() < reap {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(bystander.runs(), "orphaned outside bystander must be alive");

        let quest_pid_posix = quest_pid_file.display().to_string().replace('\\', "/");
        let quest_temp_posix = quest_temp.display().to_string().replace('\\', "/");
        let script = format!(
            r#"printf "require('fs').writeFileSync('%s', String(process.pid)); setInterval(() => {{}}, 1000);\n" "{quest_pid_posix}" > server.js; node server.js "{quest_temp_posix}" </dev/null >/dev/null 2>&1 & while [ ! -s "{quest_pid_posix}" ]; do sleep 0.05; done"#
        );
        let prompt = format!(
            "bash: {}\nwait_file: {}\nscript: {script}\n",
            bash.display(),
            release.display()
        );
        let job = quest_with(id, task_id, "task", None, 60, &prompt);
        let lease = job["lease_id"].as_str().unwrap().to_string();
        api.asked.jobs.lock().unwrap().push(job);

        let mut runner = place.runner_with(&api.address, id, |command| {
            with_the_fake_cli(&place, command);
            command.env("WORLD_TASK_SANDBOX", "off");
        });
        let quest_child = wait_pid(&quest_pid_file, &format!("result={:?}\n{}", api.result_of(&lease), runner.text()));
        assert!(quest_child.runs());
        std::fs::write(&release, "go").unwrap();
        assert!(wait_for(|| api.result_of(&lease).is_some()), "{}", runner.text());
        assert!(wait_for(|| !quest_child.runs()), "quest child {} survived quest end", quest_child.0);
        std::thread::sleep(Duration::from_millis(400));
        assert!(bystander.runs(), "outside bystander {} was killed on quest end", bystander.0);

        api.asked.clear_caches.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(500));
        assert!(bystander.runs(), "outside bystander {} was killed during cache cleanup", bystander.0);

        assert_eq!(runner.ask("stop").unwrap()["state"], "running");
        assert!(runner.ends().success(), "{}", runner.text());
        let mut restarted = place.runner_with(&api.address, id, |command| {
            with_the_fake_cli(&place, command);
            command.env("WORLD_TASK_SANDBOX", "off");
        });
        std::thread::sleep(Duration::from_millis(400));
        assert!(bystander.runs(), "outside bystander {} was killed on runner restart", bystander.0);
        assert_eq!(restarted.ask("stop").unwrap()["state"], "running");
        assert!(restarted.ends().success(), "{}", restarted.text());
    }

    fn fake_claude(folder: &Path) {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("programs").join("claude.rs");
        std::fs::create_dir_all(folder).unwrap();
        let program = folder.join(format!("claude{}", std::env::consts::EXE_SUFFIX));
        let built = Command::new("rustc").args(["--edition", "2021", "-o"]).arg(&program).arg(source).output().unwrap();
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    }

    fn isolated_claude(place: &Place, command: &mut Command) -> std::io::Result<()> {
        let folder = place.0.join("fake provider");
        let program = folder.join("claude.exe");
        let image = std::fs::read(&program)?;
        let pe = image.get(60..64).map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()) as usize);
        if !image.starts_with(b"MZ") || !pe.is_some_and(|offset| image.get(offset..offset.saturating_add(4)) == Some(b"PE\0\0")) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "fake Claude is not a native executable"));
        }
        let names = ["claude", "codex", "cursor", "cursor-agent", "agent", "omp", "pi", "opencode", "grok", "gh"];
        let paths = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .filter(|dir| dir.is_absolute() && !names.iter().any(|name| {
                ["exe", "cmd", "bat"].iter().any(|ext| dir.join(format!("{name}.{ext}")).exists())
            }))
            .collect::<Vec<_>>();
        let runner_env: Vec<_> = command.get_envs()
            .filter(|(name, _)| ["WORLD_RUNNER_URL", "WORLD_RUNNER_ID", "WORLD_RUNNER_TOKEN"].iter().any(|wanted| *name == std::ffi::OsStr::new(wanted)))
            .filter_map(|(name, value)| value.map(|value| (name.to_os_string(), value.to_os_string())))
            .collect();
        command.env_clear().envs(runner_env);
        for name in ["SystemRoot", "WINDIR", "COMSPEC", "PATHEXT", "ProgramFiles", "ProgramFiles(x86)", "ProgramData", "OS", "PROCESSOR_ARCHITECTURE", "NUMBER_OF_PROCESSORS"] {
            if let Some(value) = std::env::var_os(name) { command.env(name, value); }
        }
        for name in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "CLAUDE_CONFIG_DIR", "CODEX_HOME", "CURSOR_CONFIG_DIR", "CURSOR_DATA_DIR"] {
            command.env(name, place.0.join("home"));
        }
        for name in ["TMPDIR", "TEMP", "TMP", "LOKA_PRIVATE_TEMP_ROOT"] {
            command.env(name, place.0.join("temp"));
        }
        command
            .current_dir(&place.0)
            .env("PATH", std::env::join_paths(std::iter::once(folder).chain(paths)).map_err(std::io::Error::other)?)
            .env("GIT_CONFIG_GLOBAL", place.0.join("home/gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("WORLD_RUNNER_ROOT", place.root());
        Ok(())
    }

    #[test]
    fn claude_fixture_isolation_refuses_missing_or_invalid_fake_before_launch() {
        let place = Place::new();
        let folder = place.0.join("fake provider");
        let sentinel = place.0.join("sentinel provider");
        fake_claude(&sentinel);
        let mut command = place.agent(&["runner"]);
        command.env("PATH", &sentinel).env("ANTHROPIC_API_KEY", "harmless-test-credential").env("CLAUDE_CODE_OAUTH_TOKEN", "harmless-test-credential");
        assert_eq!(isolated_claude(&place, &mut command).expect_err("missing fake must refuse before provider launch").kind(), std::io::ErrorKind::NotFound);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("claude.exe"), "not executable").unwrap();
        assert_eq!(isolated_claude(&place, &mut command).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
        assert!(!sentinel.join("selected").exists(), "fallback sentinel must never execute");
        fake_claude(&folder);
        isolated_claude(&place, &mut command).unwrap();
        let env: std::collections::BTreeMap<_, _> = command.get_envs().filter_map(|(k, v)| v.map(|v| (k.to_string_lossy().into_owned(), v.to_os_string()))).collect();
        assert_eq!(std::env::split_paths(&env["PATH"]).next(), Some(folder));
        assert_eq!(env["CLAUDE_CONFIG_DIR"], place.0.join("home").as_os_str());
        assert!(!env.contains_key("ANTHROPIC_API_KEY") && !env.contains_key("CLAUDE_CODE_OAUTH_TOKEN"));
    }

    fn claude_quest(runner: uuid::Uuid, prompt: &str) -> Value {
        let mut job = quest(runner, None, prompt);
        job["cli"] = json!("claude");
        job["model"] = json!("sonnet");
        job["max_turns"] = json!(8);
        job["approval"] = json!("full");
        job
    }

    #[test]
    fn claude_exited_parent_retained_pipes_preserve_result_and_cleanup() {
        let (api, place) = (Api::new(), Place::new());
        fake_claude(&place.0.join("fake provider"));
        let id = uuid::Uuid::new_v4();
        let mut runner = place.runner_with(&api.address, id, |command| {
            isolated_claude(&place, command).unwrap();
            command.env("WORLD_TASK_SANDBOX", "off");
        });
        for mode in ["pipe-stdout", "pipe-stderr", "pipe-both", "pipe-none", "pipe-final", "pipe-partial", "pipe-cancel"] {
            let pid_file = place.0.join(format!("{mode}.pids"));
            let prompt = format!("mode={mode}|pid_file={}|", pid_file.display().to_string().replace('\\', "/"));
            let job = claude_quest(id, &prompt);
            let lease = job["lease_id"].as_str().unwrap().to_string();
            api.asked.jobs.lock().unwrap().push(job);
            let (parent, helper) = wait_pid_pair(&pid_file, || runner.text());
            if mode == "pipe-cancel" {
                assert!(parent.runs() && helper.runs());
                *api.asked.cancel_lease.lock().unwrap() = Some(lease.clone());
            }
            assert!(wait_within(Duration::from_secs(4), || api.result_of(&lease).is_some()), "{mode}: retained output delayed completion\n{}", runner.text());
            let result = api.result_of(&lease).unwrap();
            assert!(wait_within(Duration::from_secs(2), || !parent.runs() && !helper.runs()), "{mode}: owned helper survived completion");
            match mode {
                "pipe-final" => assert_eq!(result["output"].as_str(), Some("buffered final answer"), "{result}"),
                "pipe-cancel" => assert_eq!(result["error"].as_str(), Some("runner lease was cancelled or revoked"), "{result}"),
                "pipe-partial" => {
                    assert!(result["error"].as_str().is_some_and(|error| error.contains("exited with code 2")), "{result}");
                    assert!(result.to_string().contains("partial before failure"), "partial output lost: {result}");
                }
                _ => assert!(result["error"].as_str().is_some_and(|error| error.contains("exited with code 2") && error.contains("controlled pipe failure")), "{mode}: {result}"),
            }
            eprintln!("PIPE_CASE_PASSED {mode}");
        }
        runner.ask("stop").unwrap();
        assert!(runner.ends().success());
    }

    fn wait_pid_pair(path: &Path, context: impl FnOnce() -> String) -> (Leftover, Leftover) {
        let read_pair = || {
            let text = std::fs::read_to_string(path).ok()?;
            let mut nums = text.split_whitespace().filter_map(|p| p.parse::<u32>().ok()).filter(|&p| p > 0);
            Some((nums.next()?, nums.next()?))
        };
        if !wait_for(|| read_pair().is_some()) {
            panic!("pid pair file {} never populated:\n{}", path.display(), context());
        }
        let (first, second) = read_pair().unwrap();
        (Leftover(first), Leftover(second))
    }

    #[test]
    fn claude_ordinary_steering_preserves_early_result_and_acknowledges_delivery() {
        let (api, place) = (Api::new(), Place::new());
        fake_claude(&place.0.join("fake provider"));
        let id = uuid::Uuid::new_v4();
        let pid_file = place.0.join("claude ordinary.pids");
        let inbox_log = place.0.join("claude ordinary.jsonl");
        let prompt = format!(
            "mode=ordinary|pid_file={}|inbox_log={}|",
            pid_file.display().to_string().replace('\\', "/"),
            inbox_log.display().to_string().replace('\\', "/")
        );
        let job = claude_quest(id, &prompt);
        let lease = job["lease_id"].as_str().unwrap().to_string();
        let steer_id = uuid::Uuid::new_v4().to_string();
        api.asked.jobs.lock().unwrap().push(job);

        let mut runner = place.runner_with(&api.address, id, |command| {
            isolated_claude(&place, command).unwrap();
            command.env("WORLD_TASK_SANDBOX", "off");
        });

        let (claude_proc, helper_proc) = wait_pid_pair(&pid_file, || {
            format!("result={:?}\n{}", api.result_of(&lease), runner.text())
        });
        assert!(claude_proc.runs(), "fake claude exited before steering");
        assert!(helper_proc.runs(), "fake claude child helper exited before steering");

        api.asked.steers.lock().unwrap().entry(lease.clone()).or_default().push(json!({
            "id": steer_id,
            "text": "ordinary steer directive",
            "interrupt": false,
        }));

        assert!(wait_for(|| api.result_of(&lease).is_some()), "steered quest did not finish:\n{}", runner.text());
        let result = api.result_of(&lease).unwrap();
        assert!(wait_for(|| !claude_proc.runs() && !helper_proc.runs()), "owned processes survived before ordinary result assertion");
        assert_eq!(result["exit_code"].as_i64(), Some(0), "result={result}\n{}", runner.text());
        let output = result["output"].as_str().unwrap_or_default();
        assert!(
            output.contains("turn-1-early") && output.contains("turn-2-steered"),
            "early result discarded pending steer or lost turn output: {result}\n{}",
            runner.text()
        );
        let steered: Vec<&str> = result["steered"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        assert!(steered.contains(&steer_id.as_str()), "steer id missing from completion.steered: {result}");

        let inbox = std::fs::read_to_string(&inbox_log).expect("inbox log written");
        let lines: Vec<Value> = inbox.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(lines.len(), 1, "expected 1 ordinary steer line, got {lines:?}");
        assert_eq!(lines[0]["type"].as_str(), Some("user"), "{lines:?}");
        assert!(
            lines[0].to_string().contains("ordinary steer directive"),
            "steered text missing from stdin payload: {lines:?}"
        );

        assert_eq!(runner.ask("stop").unwrap()["state"], "running");
        assert!(runner.ends().success(), "{}", runner.text());
    }

    #[test]
    fn claude_interrupt_steering_sends_control_request_before_user_message() {
        let (api, place) = (Api::new(), Place::new());
        fake_claude(&place.0.join("fake provider"));
        let id = uuid::Uuid::new_v4();
        let pid_file = place.0.join("claude_interrupt.pids");
        let inbox_log = place.0.join("claude_interrupt.jsonl");
        let prompt = format!(
            "mode=interrupt|pid_file={}|inbox_log={}|",
            pid_file.display().to_string().replace('\\', "/"),
            inbox_log.display().to_string().replace('\\', "/")
        );
        let job = claude_quest(id, &prompt);
        let lease = job["lease_id"].as_str().unwrap().to_string();
        let steer_id = uuid::Uuid::new_v4().to_string();
        api.asked.jobs.lock().unwrap().push(job);

        let mut runner = place.runner_with(&api.address, id, |command| {
            isolated_claude(&place, command).unwrap();
            command.env("WORLD_TASK_SANDBOX", "off");
        });

        let (claude_proc, helper_proc) = wait_pid_pair(&pid_file, || {
            format!("result={:?}\n{}", api.result_of(&lease), runner.text())
        });
        assert!(claude_proc.runs(), "fake claude exited before interrupt steer");

        api.asked.steers.lock().unwrap().entry(lease.clone()).or_default().push(json!({
            "id": steer_id,
            "text": "switch direction now",
            "interrupt": true,
        }));

        assert!(wait_for(|| api.result_of(&lease).is_some()), "interrupt-steered quest did not finish:\n{}", runner.text());
        let result = api.result_of(&lease).unwrap();
        assert!(wait_for(|| !claude_proc.runs() && !helper_proc.runs()), "owned processes survived before interrupt protocol assertion");
        eprintln!("interrupt completion observed with owned CLI and helper stopped");
        assert_eq!(result["exit_code"].as_i64(), Some(0), "interrupt protocol failed: result={result}\n{}", runner.text());
        assert!(
            result["output"].as_str().is_some_and(|out| out.contains("after-interrupt")),
            "unexpected interrupt completion output: {result}\n{}",
            runner.text()
        );
        let steered: Vec<&str> = result["steered"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        assert!(steered.contains(&steer_id.as_str()), "steer id missing from completion.steered: {result}");

        let inbox = std::fs::read_to_string(&inbox_log).expect("interrupt inbox log written");
        let lines: Vec<Value> = inbox.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(lines.len(), 2, "expected interrupt control_request + user line, got {lines:?}");
        assert_eq!(lines[0]["type"].as_str(), Some("control_request"), "first frame must be control_request: {lines:?}");
        assert_eq!(
            lines[0]["request"]["subtype"].as_str(),
            Some("interrupt"),
            "control_request subtype must be interrupt: {lines:?}"
        );
        assert_eq!(lines[1]["type"].as_str(), Some("user"), "second frame must be replacement user message: {lines:?}");
        let replacement = lines[1].to_string();
        assert!(
            replacement.contains("switch direction now")
                && replacement.contains("The step you were running was stopped"),
            "replacement user message missing interrupt note or steer text: {replacement}"
        );

        assert_eq!(runner.ask("stop").unwrap()["state"], "running");
        assert!(runner.ends().success(), "{}", runner.text());
    }

    #[test]
    fn claude_steering_cancellation_and_controlled_error_leave_no_owned_processes() {
        let (api, place) = (Api::new(), Place::new());
        fake_claude(&place.0.join("fake provider"));
        let id = uuid::Uuid::new_v4();

        let cancel_pids = place.0.join("claude_cancel.pids");
        let cancel_prompt = format!(
            "mode=cancel|pid_file={}|",
            cancel_pids.display().to_string().replace('\\', "/")
        );
        let cancel_job = claude_quest(id, &cancel_prompt);
        let cancel_lease = cancel_job["lease_id"].as_str().unwrap().to_string();
        api.asked.jobs.lock().unwrap().push(cancel_job);

        let mut runner = place.runner_with(&api.address, id, |command| {
            isolated_claude(&place, command).unwrap();
            command.env("WORLD_TASK_SANDBOX", "off");
        });

        let (cancel_cli, cancel_helper) = wait_pid_pair(&cancel_pids, || {
            format!("result={:?}\n{}", api.result_of(&cancel_lease), runner.text())
        });
        assert!(cancel_cli.runs() && cancel_helper.runs());
        *api.asked.cancel_lease.lock().unwrap() = Some(cancel_lease.clone());

        assert!(wait_for(|| api.result_of(&cancel_lease).is_some()), "cancelled claude quest did not finish:\n{}", runner.text());
        let cancel_res = api.result_of(&cancel_lease).unwrap();
        assert_eq!(
            cancel_res["error"].as_str(),
            Some("runner lease was cancelled or revoked"),
            "cancel_res={cancel_res}\n{}",
            runner.text()
        );
        assert!(
            wait_for(|| !cancel_cli.runs() && !cancel_helper.runs()),
            "owned processes survived cancellation: cli={} helper={}\n{}",
            cancel_cli.runs(),
            cancel_helper.runs(),
            runner.text()
        );

        let err_pids = place.0.join("claude_err.pids");
        let err_prompt = format!(
            "mode=exit_error|pid_file={}|",
            err_pids.display().to_string().replace('\\', "/")
        );
        let err_job = claude_quest(id, &err_prompt);
        let err_lease = err_job["lease_id"].as_str().unwrap().to_string();
        api.asked.jobs.lock().unwrap().push(err_job);

        assert!(wait_for(|| api.result_of(&err_lease).is_some()), "controlled error quest did not finish:\n{}", runner.text());
        let err_res = api.result_of(&err_lease).unwrap();
        assert_ne!(err_res["exit_code"].as_i64(), Some(0), "err_res={err_res}\n{}", runner.text());
        assert!(
            err_res["error"].as_str().is_some_and(|e| e.contains("controlled fake claude error")),
            "err_res={err_res}\n{}",
            runner.text()
        );
        let (err_cli, err_helper) = wait_pid_pair(&err_pids, || runner.text());
        assert!(
            wait_for(|| !err_cli.runs() && !err_helper.runs()),
            "owned processes survived controlled CLI error: cli={} helper={}\n{}",
            err_cli.runs(),
            err_helper.runs(),
            runner.text()
        );
        assert_eq!(runner.ask("stop").unwrap()["state"], "running");
        assert!(runner.ends().success(), "{}", runner.text());
    }
}
