use loka_shared::platform::ipc::{connect_within, SyncIpcStream};
#[cfg(unix)]
use loka_shared::platform::process::terminate_checked_blocking;
use loka_shared::platform::process::{is_process_alive, process_start, ProcessId};
#[cfg(windows)]
use loka_shared::platform::process::ProcessTreeGuard;
use loka_shared::platform::HOME_VAR;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, RwLockReadGuard};
use std::time::{Duration, Instant};

const PATIENCE: Duration = Duration::from_secs(60);
static RUNNER_ACCESS: RwLock<()> = RwLock::new(());
const REAL_CLIS: [&str; 7] = ["claude", "codex", "cursor-agent", "omp", "grok", "opencode", "gh"];
const DEVELOPER_SETTINGS: [&str; 19] = [
    "WORLD_", "LOKA_", "CLAUDE", "ANTHROPIC_", "CODEX_", "OPENAI_", "CURSOR_", "OMP_", "PI_", "GROK_", "XAI_", "OPENCODE", "GH_", "GITHUB_", "XDG_", "NVM_", "PNPM_", "VOLTA_", "BUN_",
];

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

    fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy();
            if name == "PORT" || DEVELOPER_SETTINGS.iter().any(|start| name.starts_with(start)) {
                command.env_remove(name.as_ref());
            }
        }
        command.env("PATH", path_without_real_clis(None)).env("GIT_CONFIG_GLOBAL", self.0.join("home").join("gitconfig"));
        for name in [HOME_VAR, "APPDATA", "LOCALAPPDATA"] {
            command.env(name, self.0.join("home"));
        }
        for name in ["TMPDIR", "TEMP", "TMP"] {
            command.env(name, self.0.join("temp"));
        }
        command
    }

    fn agent(&self, args: &[&str]) -> Command {
        let mut command = self.command(env!("CARGO_BIN_EXE_loka-agent"));
        command.args(args);
        command
    }

    fn quest_temp(&self, quest: &str) -> PathBuf {
        self.0.join("temp").join(format!("loka-q-{}", &quest.replace('-', "")[..12]))
    }

    fn runner(&self, api: &str) -> Runner {
        self.runner_with(api, uuid::Uuid::new_v4(), |_| {})
    }

    fn runner_with(&self, api: &str, id: uuid::Uuid, change: impl FnOnce(&mut Command)) -> Runner {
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

    fn stops_cleanly(&mut self) {
        assert_eq!(self.ask("stop").unwrap()["state"], "running");
        assert!(self.ends().success(), "{}", self.text());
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
            while self.child.try_wait().unwrap().is_none() && Instant::now() < deadline {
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

fn wait_every(limit: Duration, step: Duration, mut what: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + limit;
    while !what() && Instant::now() < until {
        std::thread::sleep(step);
    }
    what()
}

fn wait_for(what: impl FnMut() -> bool) -> bool {
    wait_every(PATIENCE, Duration::from_millis(20), what)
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
    let api = Api::new().address;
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
    let api = Api::new().address;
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
    let api = Api::new().address;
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
    t3_calls: AtomicBool,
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
        if path.contains("/t3/") {
            self.t3_calls.store(true, Ordering::SeqCst);
        }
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

    #[cfg(windows)]
    fn give(&self, job: Value) -> String {
        let lease = job["lease_id"].as_str().unwrap().to_string();
        self.asked.jobs.lock().unwrap().push(job);
        lease
    }

    fn wait(&self, lease: &str, runner: &Runner) -> Value {
        assert!(wait_for(|| self.result_of(lease).is_some()), "the run did not end\n{}", runner.text());
        self.result_of(lease).unwrap()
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

fn compile_test_program(source_name: &str, program: &Path) -> PathBuf {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("programs").join(source_name);
    if let Some(parent) = program.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let built = Command::new("rustc").args(["--edition", "2021", "-o"]).arg(program).arg(source).output().unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    program.to_path_buf()
}

fn path_without_real_clis(first: Option<PathBuf>) -> std::ffi::OsString {
    static REFUSING: OnceLock<PathBuf> = OnceLock::new();
    let refusing = REFUSING.get_or_init(|| {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("refusing-clis");
        let build = folder.join(uuid::Uuid::new_v4().simple().to_string());
        let program = compile_test_program("refuses.rs", &build.join(format!("refuses{}", std::env::consts::EXE_SUFFIX)));
        for name in REAL_CLIS {
            let link = folder.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            assert!(std::fs::hard_link(&program, &link).is_ok() || link.is_file(), "{}", link.display());
        }
        std::fs::remove_dir_all(build).unwrap();
        folder
    });
    std::env::join_paths(first.into_iter().chain([refusing.clone()]).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap()
}

fn fake_opencode(folder: &Path) {
    let program = folder.join(format!("opencode{}", std::env::consts::EXE_SUFFIX));
    compile_test_program("opencode.rs", &program);
}

fn bash() -> Option<PathBuf> {
    if cfg!(unix) {
        return Some("bash".into());
    }
    let output = Command::new("git").arg("--exec-path").output().ok()?;
    let folder = PathBuf::from(String::from_utf8(output.stdout).ok()?.trim());
    folder.ancestors().map(|above| above.join("bin").join("bash.exe")).find(|bash| bash.is_file() && bash.with_file_name("git.exe").is_file())
}

fn bash_and_node() -> Option<PathBuf> {
    let bash = bash().filter(|_| Command::new("node").arg("--version").output().is_ok());
    if bash.is_none() {
        eprintln!("skipped: node or Git Bash is not installed");
    }
    bash
}

fn a_place_with_the_fake_cli() -> (Api, Place) {
    let (api, place) = (Api::new(), Place::new());
    fake_opencode(&place.0.join("bin"));
    (api, place)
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
    command.env("PATH", path_without_real_clis(Some(place.0.join("bin")))).env("WORLD_ENABLE_OPENCODE", "1").env("LOKA_PRIVATE_TEMP_ROOT", place.0.join("temp")).env("WORLD_TASK_SANDBOX", "off");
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
    let Some(bash) = bash_and_node() else { return };
    let (api, place) = a_place_with_the_fake_cli();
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
            .env("WORLD_RUNNER_REPOSITORIES", json!({ "test/world": repo }).to_string());
    });
    let mut servers = [None, None];
    let started = wait_for(|| {
        for (server, temp) in servers.iter_mut().zip(&temps).filter(|(server, _)| server.is_none()) {
            *server = std::fs::read_to_string(temp.join("server.pid")).ok().and_then(|pid| pid.parse().ok()).map(Leftover::of);
        }
        servers.iter().all(Option::is_some)
    });
    assert!(started, "a server did not start\n{}", runner.text());
    let left = servers.map(Option::unwrap);
    for quest in &quests {
        let lease = quest["lease_id"].as_str().unwrap();
        let result = api.wait(lease, &runner);
        assert_eq!((result["output"].as_str(), result["exit_code"].as_i64()), (Some("the shell ended with 0"), Some(0)), "{result}\n{}", runner.text());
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
    runner.stops_cleanly();
}

#[test]
fn t3_code_servers_are_only_asked_for_where_their_secrets_stay_private() {
    let (api, place) = (Api::new(), Place::new());
    let mut runner = place.runner(&api.address);
    let polls = || api.asked.polls.lock().unwrap().len();
    assert!(wait_for(|| polls() > 2), "{}", runner.text());
    if cfg!(unix) {
        assert!(wait_for(|| api.asked.t3_calls.load(Ordering::SeqCst)), "{}", runner.text());
    }
    runner.stops_cleanly();
    assert_eq!(api.asked.t3_calls.load(Ordering::SeqCst), cfg!(unix), "{}", runner.text());
}

struct Leftover(ProcessId);

impl Leftover {
    fn of(pid: u32) -> Self {
        let started_at = process_start(pid);
        assert!(started_at.is_some() || !is_process_alive(pid), "the start time of process {pid} cannot be read");
        Self(ProcessId { pid, started_at })
    }

    fn runs(&self) -> bool {
        is_process_alive(self.0.pid) && self.0.still_matches()
    }
}

#[cfg(unix)]
impl Drop for Leftover {
    fn drop(&mut self) {
        terminate_checked_blocking(&[self.0], Duration::ZERO);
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
        let (api, place) = a_place_with_the_fake_cli();
        let id = uuid::Uuid::new_v4();
        let script = r#"cat /proc/$$/winpid > "{temp}/pid"; sleep 50; true"#;
        let job = quest(id, None, &format!("bash: {}\nscript: {script}\n", bash.display()));
        let started = place.quest_temp(job["task_id"].as_str().unwrap()).join("pid");
        let lease = api.give(job);
        let runner = cli_runner(&place, &api, id, &[]);
        let shell = wait_pid(&started, &runner);
        api.asked.new_rules.store(true, Ordering::SeqCst);
        let result = api.wait(&lease, &runner);
        assert!(result["error"].as_str().is_some_and(|error| error.contains("stopped when rules were added")), "{result}");
        assert!(!shell.runs(), "the shell of the stopped run still ran right after the report\n{}", runner.text());
    }

    fn cli_runner(place: &Place, api: &Api, id: uuid::Uuid, env: &[(&str, &str)]) -> Runner {
        place.runner_with(&api.address, id, |command| {
            with_the_fake_cli(place, command);
            command.envs(env.iter().copied());
        })
    }

    #[test]
    fn no_cli_works_without_a_sandbox_unless_the_owner_switched_it_off() {
        let (api, place) = a_place_with_the_fake_cli();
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
                match mode {
                    Some(mode) => command.env("WORLD_TASK_SANDBOX", mode),
                    None => command.env_remove("WORLD_TASK_SANDBOX"),
                };
            });
            for job in &jobs {
                let lease = job["lease_id"].as_str().unwrap();
                let error = api.wait(lease, &runner)["error"].as_str().unwrap_or_default().to_string();
                let refused = error.contains("no sandbox on Windows") && error.contains("WORLD_TASK_SANDBOX=off");
                assert_eq!(refused, job["lean"] == false, "{mode:?} {}: {error}", job["cli"]);
                let folder = place.root().join("workspaces").join(job["workspace"]["key"].as_str().unwrap());
                assert_eq!(folder.exists(), !refused, "refused before anything was prepared");
            }
        }
    }

    fn verify_results(runner: &Runner, api: &Api, id: uuid::Uuid, commands: &[&str]) -> Vec<Value> {
        let leases: Vec<String> = commands
            .iter()
            .map(|command| {
                let mut job = quest(id, None, "sleep_ms: 1\n");
                job["verify_command"] = json!(command);
                api.give(job)
            })
            .collect();
        leases.iter().map(|lease| api.wait(lease, runner)["verify_result"].clone()).collect()
    }

    #[test]
    fn a_verify_command_runs_in_git_bash_without_a_window_and_never_passes_without_it() {
        assert!(bash().is_some(), "this test needs Git Bash");
        let (api, place) = a_place_with_the_fake_cli();
        let id = uuid::Uuid::new_v4();
        let runner = cli_runner(&place, &api, id, &[]);
        let script = place.0.join("window.ps1");
        std::fs::write(
            &script,
            r#"$ErrorActionPreference = 'Stop'
Add-Type -Namespace W -Name K -MemberDefinition '[DllImport("kernel32.dll")] public static extern System.IntPtr GetConsoleWindow(); [DllImport("kernel32.dll")] public static extern uint GetConsoleProcessList(uint[] ids, uint size);'
if ([W.K]::GetConsoleWindow() -ne [IntPtr]::Zero) { exit 7 }
$ids = New-Object 'uint32[]' 256
if ([W.K]::GetConsoleProcessList($ids, 256) -eq 0) { exit 8 }
if ($ids -contains RUNNER) { exit 9 }
'no window'
"#
            .replace("RUNNER", &runner.child.id().to_string()),
        )
        .unwrap();
        let window = format!("powershell -NoProfile -ExecutionPolicy Bypass -File '{}'", script.display());
        let results = verify_results(&runner, &api, id, &["uname -s | grep -E 'MINGW|MSYS'", "exit 4", &window]);
        assert_eq!((&results[0]["passed"], &results[0]["exit_code"]), (&json!(true), &json!(0)), "{results:?}\n{}", runner.text());
        assert_eq!((&results[1]["passed"], &results[1]["exit_code"]), (&json!(false), &json!(4)), "{results:?}");
        assert!(results[2]["passed"] == true && results[2]["output"].as_str().is_some_and(|text| text.contains("no window")), "the command got a window or the console of the runner: {results:?}");
        drop(runner);

        let id = uuid::Uuid::new_v4();
        let runner = place.runner_with(&api.address, id, |command| {
            with_the_fake_cli(&place, command);
            let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
            command
                .env("PATH", std::env::join_paths([place.0.join("bin"), system]).unwrap())
                .env("ProgramFiles", place.0.join("no programs"))
                .env("ProgramW6432", place.0.join("no programs"))
                .env_remove("CLAUDE_CODE_GIT_BASH_PATH");
        });
        let without = verify_results(&runner, &api, id, &["true"]).remove(0);
        assert_eq!(without["passed"], false, "{without}");
        assert!(without["output"].as_str().is_some_and(|text| text.contains("needs Git Bash")), "{without}\n{}", runner.text());
    }

    #[test]
    fn leftovers_are_cleaned_up_when_the_runner_folder_is_written_in_another_case() {
        nothing_is_left_behind(|place| place.root().to_str().unwrap().to_uppercase().into());
    }

    #[test]
    fn only_this_user_and_the_system_may_open_the_folder_with_the_pipes() {
        let api = Api::new().address;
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
    fn nothing_starts_without_a_home_folder() {
        let place = Place::new();
        for args in [&["runner"][..], &["mcp"], &["mcp", "runner"], &["mcp-launch", "{}"]] {
            let output = place.agent(args).env(HOME_VAR, "not-a-full-path").env("WORLD_RUNNER_ROOT", place.root()).stdin(Stdio::null()).output().unwrap();
            let text = String::from_utf8_lossy(&output.stderr);
            assert!(!output.status.success() && text.contains("Set USERPROFILE to your user folder"), "{args:?}: {text}");
        }
        assert!(!place.root().exists());
    }

    fn ctrl_programs() -> PathBuf {
        let folder = std::env::temp_dir().join(format!("loka-ctrl-{}", uuid::Uuid::new_v4().simple()));
        compile_test_program("ctrl_c_host.rs", &folder.join("ctrl_c_host.exe"));
        fake_opencode(&folder);
        folder
    }

    #[test]
    fn repeated_ctrl_c_and_ctrl_break_still_stop_cleanly_in_hidden_console() {
        let programs = ctrl_programs();
        for events in ["0,0", "1,1", "0,0,0,0,0", "1,1,1,1,1", "0,1,0,1,0"] {
            let round = run_ctrl_event_round(&programs, events, "1", "50", "hold_child: {marker}\n");
            let (result, logs) = (&round.result, &round.logs);
            assert!(round.status.success(), "events={events} status={:?}\n{logs}", round.status);
            assert!(logs.contains("ignoring repeated stop signal"), "events={events} missing repeated signal log\n{logs}");
            assert_eq!(result["error"].as_str(), Some(loka_shared::runners::RUNNER_INTERRUPTED_ERROR), "events={events} result={result}\n{logs}");
            assert_eq!(result["retryable"].as_bool(), Some(true), "events={events} result={result}\n{logs}");
            assert_eq!(round.programs.len(), 2, "events={events}\n{logs}");
            assert!(!round.programs.iter().any(Leftover::runs), "events={events} left a program running\n{logs}");
        }
        let _ = std::fs::remove_dir_all(&programs);
    }

    fn running_commands() -> Vec<(u32, String)> {
        let list = tokio::runtime::Runtime::new().unwrap().block_on(loka_shared::platform::process::list_commands()).unwrap();
        list.text.lines().filter_map(|line| line.split_once(' ').and_then(|(pid, command)| Some((pid.parse().ok()?, command.to_lowercase())))).collect()
    }

    fn git_bash_hold_pids(runner_pid: u32) -> (Option<u32>, Option<u32>) {
        let shells: Vec<(u32, String)> = running_commands().into_iter().filter(|(_, command)| command.contains("bash.exe")).collect();
        let below = |parent: u32, text: &str| {
            shells.iter().find(|(pid, command)| command.contains(text) && loka_shared::platform::process::parent_pid(*pid) == Some(parent)).map(|(pid, _)| *pid)
        };
        let starter = below(runner_pid, "read _");
        (starter, starter.and_then(|pid| below(pid, "")))
    }

    fn wait_for_no_git_msys_processes(bash: &Path) -> Vec<String> {
        let usr_bin = bash
            .parent()
            .and_then(Path::parent)
            .map(|root| root.join("usr").join("bin").to_string_lossy().to_lowercase());
        let until = Instant::now() + Duration::from_secs(45);
        let mut busy = Vec::new();
        while Instant::now() < until {
            busy = running_commands()
                .into_iter()
                .map(|(_, command)| command)
                .filter(|command| {
                    usr_bin.as_deref().is_some_and(|dir| command.contains(dir)) || command.contains("bash.exe") || command.contains("sleep.exe")
                })
                .collect();
            if busy.is_empty() {
                return busy;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        busy
    }

    fn wait_within(limit: Duration, what: impl FnMut() -> bool) -> bool {
        wait_every(limit, Duration::from_millis(50), what)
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
                .env("WORLD_RUNNER_TOKEN", "secret-a2-token-value");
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
        let q1_temp = place.quest_temp(q1["task_id"].as_str().unwrap());
        let r1 = api.wait(&api.give(q1), &runner);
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
        let q2_temp = place.quest_temp(q2["task_id"].as_str().unwrap());
        let r2 = api.wait(&api.give(q2), &runner);
        assert_eq!(r2["exit_code"].as_i64(), Some(0), "{r2}\n{}", runner.text());
        let seen2 = std::fs::read_to_string(q2_temp.join("seen_tmp")).unwrap();
        let seen2 = loka_shared::platform::normal_path(std::fs::canonicalize(seen2.trim()).unwrap());
        assert_eq!(seen2, normal_temp, "quest 2 /tmp must still be runner temp after quest 1 temp removal");
        assert_eq!(std::fs::read_to_string(q2_temp.join("read_back")).unwrap().trim(), "ok");

        runner.stops_cleanly();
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
        let api = Api::new().address;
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
        runner.stops_cleanly();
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

    fn a_place_sharing(programs: &Path) -> (Api, Place) {
        let place = Place::new();
        std::fs::create_dir_all(place.0.join("bin")).unwrap();
        std::fs::copy(programs.join("opencode.exe"), place.0.join("bin").join("opencode.exe")).unwrap();
        (Api::new(), place)
    }

    struct CtrlRound {
        status: ExitStatus,
        result: Value,
        programs: Vec<Leftover>,
        logs: String,
        _guard: ProcessTreeGuard,
    }

    fn run_ctrl_event_round(programs: &Path, events: &str, drain_secs: &str, delay_ms: &str, prompt: &str) -> CtrlRound {
        let (api, place) = a_place_sharing(programs);
        let (marker, log_file, err_file) = (place.0.join("pids"), place.0.join("log"), place.0.join("errors"));
        let id = uuid::Uuid::new_v4();
        let lease = api.give(quest(id, None, &prompt.replace("{marker}", marker.to_str().unwrap())));
        let mut command = place.command(programs.join("ctrl_c_host.exe"));
        with_the_fake_cli(&place, &mut command);
        command
            .arg(env!("CARGO_BIN_EXE_loka-agent"))
            .arg(&marker)
            .arg(events)
            .arg(&log_file)
            .arg(&err_file)
            .arg(delay_ms)
            .env("WORLD_RUNNER_URL", &api.address)
            .env("WORLD_RUNNER_ID", id.to_string())
            .env("WORLD_RUNNER_TOKEN", "test-token")
            .env("WORLD_RUNNER_ROOT", place.root())
            .env("WORLD_RUNNER_DRAIN_SECS", drain_secs);
        let (status, host_errors, _guard) = run_bounded_host(&mut command, &place.0.join("host_err"), Duration::from_secs(90));
        let text = |file: &Path| std::fs::read_to_string(file).unwrap_or_default();
        let logs = format!("{}\n{}\n{host_errors}", text(&log_file), text(&err_file));
        assert!(wait_for(|| api.result_of(&lease).is_some()), "no completion after {events} (host status={status:?}):\n{logs}");
        let programs = read_pids(&marker).into_iter().map(Leftover::of).collect();
        CtrlRound { status, result: api.result_of(&lease).unwrap(), programs, logs, _guard }
    }

    #[test]
    fn ctrl_c_or_ctrl_break_mid_run_reports_interrupted_with_checkpoint() {
        let programs = ctrl_programs();
        for (event, name) in [("0", "Ctrl+C"), ("1", "Ctrl+Break")] {
            let ended = run_ctrl_event_round(&programs, event, "1", "150", "marker: {marker}\nsleep_ms: 60000\nsession: ses_ctrl\n");
            assert!(ended.status.success() && ended.logs.contains(name), "{name} ({:?}):\n{}", ended.status, ended.logs);
            assert_interrupted_completion(&ended.result, "ses_ctrl", &format!("{name}\n{}", ended.logs));
            assert_eq!(ended.programs.len(), 1, "{name}");
            assert!(wait_for(|| !ended.programs[0].runs()), "{name}: the fake cli still runs");
        }
        let _ = std::fs::remove_dir_all(&programs);
    }

    #[test]
    fn control_pipe_stop_mid_run_reports_interrupted_with_checkpoint() {
        let programs = ctrl_programs();
        let (api, place) = a_place_sharing(&programs);
        let repositories = json!({ "test/world": a_repo(&place) }).to_string();
        let id = uuid::Uuid::new_v4();
        let marker = place.0.join("cli.pid");
        let lease = api.give(quest(id, Some("test/world"), &format!("marker: {}\nsleep_ms: 60000\nsession: ses_stop\n", marker.display())));
        let mut runner = cli_runner(&place, &api, id, &[("WORLD_RUNNER_REPOSITORIES", &repositories), ("WORLD_RUNNER_DRAIN_SECS", "0")]);
        let cli = wait_pid(&marker, &runner);
        std::thread::sleep(Duration::from_millis(150));
        runner.stops_cleanly();
        let result = api.wait(&lease, &runner);
        assert_interrupted_completion(&result, "ses_stop", &runner.text());
        assert!(wait_for(|| !cli.runs()), "the fake cli still runs");
        let _ = std::fs::remove_dir_all(&programs);
    }

    #[test]
    fn good_end_and_real_failure_during_shutdown_keep_their_own_outcome() {
        let programs = ctrl_programs();
        for (event, extra) in [("0", ""), ("1", "ignore_ctrl: 1\n")] {
            let prompt = format!("marker: {{marker}}\nsleep_ms: 600\n{extra}session: ses_good\noutput: finished cleanly\n");
            let round = run_ctrl_event_round(&programs, event, "5", "50", &prompt);
            let (result, logs) = (&round.result, &round.logs);
            assert!(round.status.success(), "ctrl event {event} ({:?}):\n{logs}", round.status);
            assert_eq!((result["exit_code"].as_i64(), result["output"].as_str()), (Some(0), Some("finished cleanly")), "ctrl event {event}: {result}\n{logs}");
            assert!(result["error"].is_null(), "ctrl event {event}: {result}\n{logs}");
            assert!(wait_for(|| !round.programs.iter().any(Leftover::runs)), "ctrl event {event}: the fake cli still runs");
        }
        let _ = std::fs::remove_dir_all(&programs);

        let (api, place) = a_place_with_the_fake_cli();
        let id = uuid::Uuid::new_v4();
        let marker = place.0.join("cli.pid");
        let lease = api.give(quest(id, None, &format!("marker: {}\nsleep_ms: 500\nsession: ses_real_err\nstderr: usage limit reached\nexit_code: 1\n", marker.display())));
        let mut runner = cli_runner(&place, &api, id, &[("WORLD_RUNNER_DRAIN_SECS", "5")]);
        wait_pid(&marker, &runner);
        runner.stops_cleanly();
        let result = api.wait(&lease, &runner);
        assert!(result["error"].as_str().is_some_and(|error| error.contains("usage limit reached")), "real failure was overwritten: {result}");
    }

    fn chat_turn(runner: uuid::Uuid, prompt: &str) -> Value {
        let mut job = quest(runner, None, prompt);
        job["kind"] = json!("turn");
        job["task_id"] = Value::Null;
        job["lean"] = json!(true);
        job["workspace"]["key"] = json!(format!("agents/{}", job["agent_id"].as_str().unwrap()));
        job
    }

    fn posix(path: &Path) -> String {
        path.display().to_string().replace('\\', "/")
    }

    fn a_node_server(pid_file: &Path) -> String {
        let pid_file = posix(pid_file);
        format!(
            r#"printf "require('fs').writeFileSync('%s', String(process.pid)); setInterval(() => {{}}, 1000);\n" "{pid_file}" > server.js; node server.js "{{temp}}" </dev/null >/dev/null 2>&1 & while [ ! -s "{pid_file}" ]; do sleep 0.05; done"#
        )
    }

    fn read_pids(path: &Path) -> Vec<u32> {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        text.split_whitespace().filter_map(|pid| pid.parse().ok()).filter(|&pid| pid > 0).collect()
    }

    fn wait_pids<const N: usize>(path: &Path, context: impl FnOnce() -> String) -> [Leftover; N] {
        if !wait_for(|| read_pids(path).len() == N) {
            panic!("{} never held {N} pids:\n{}", path.display(), context());
        }
        let pids = read_pids(path);
        std::array::from_fn(|at| Leftover::of(pids[at]))
    }

    fn wait_pid(path: &Path, runner: &Runner) -> Leftover {
        let [pid] = wait_pids(path, || runner.text());
        pid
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
    fn quest_job_kills_cmd_start_powershell_nohup_and_exited_middle_chain() {
        let Some(bash) = bash_and_node() else { return };
        let (api, place) = a_place_with_the_fake_cli();
        let id = uuid::Uuid::new_v4();
        let release = place.0.join("go");
        let script = format!(
            concat!(
                r#"for i in 1 2 3 4; do printf "require('fs').writeFileSync('%s', String(process.pid)); setInterval(() => {{}}, 1000);\n" "{folder}/p$i.pid" > s$i.js; done; "#,
                r#"MSYS_NO_PATHCONV=1 cmd.exe /d /c "start /B node s1.js" </dev/null >/dev/null 2>&1; "#,
                r#"powershell.exe -NoProfile -Command "Start-Process -WindowStyle Hidden node -ArgumentList 's2.js'" </dev/null >/dev/null 2>&1; "#,
                r#"nohup node s3.js </dev/null >/dev/null 2>&1 & "#,
                r#"node -e "require('child_process').spawn(process.execPath, ['s4.js'], {{detached: true, stdio: 'ignore'}}).unref()" </dev/null >/dev/null 2>&1; "#,
                r#"for i in 1 2 3 4; do while [ ! -s "{folder}/p$i.pid" ]; do sleep 0.05; done; done"#
            ),
            folder = posix(&place.0),
        );
        let lease = api.give(quest(id, None, &format!("bash: {}\nwait_file: {}\nscript: {script}\n", bash.display(), release.display())));
        let runner = cli_runner(&place, &api, id, &[]);
        let servers: Vec<Leftover> = (1..=4).map(|i| wait_pid(&place.0.join(format!("p{i}.pid")), &runner)).collect();
        assert!(servers.iter().all(Leftover::runs), "every server runs during the quest");
        std::fs::write(&release, "go").unwrap();
        api.wait(&lease, &runner);
        for (i, server) in servers.iter().enumerate() {
            assert!(wait_for(|| !server.runs()), "pattern {} survived the end of the quest:\n{}", i + 1, runner.text());
        }
    }

    #[test]
    fn two_runs_of_one_quest_keep_server_alive_until_last_run_ends() {
        let Some(bash) = bash_and_node() else { return };
        let (api, place) = a_place_with_the_fake_cli();
        let id = uuid::Uuid::new_v4();
        let file = |name: &str| place.0.join(name);
        let prompt = |run: &str, script: &str| {
            format!(
                "bash: {}\nmarker: {}\nafter_shell: {}\nwait_file: {}\nscript: {script}\n",
                bash.display(),
                file(&format!("{run}.pid")).display(),
                file(&format!("{run}.done")).display(),
                file(&format!("{run}.go")).display()
            )
        };
        let run1 = quest(id, None, &prompt("run1", &a_node_server(&file("server.pid"))));
        let mut run2 = quest(id, None, &prompt("run2", "true"));
        (run2["task_id"], run2["workspace"], run2["kind"]) = (run1["task_id"].clone(), run1["workspace"].clone(), json!("review"));
        let (lease1, lease2) = (api.give(run1), api.give(run2));
        let runner = cli_runner(&place, &api, id, &[("WORLD_RUN_CONCURRENCY", "4")]);
        let [server, cli1, cli2] = ["server.pid", "run1.pid", "run2.pid"].map(|name| wait_pid(&file(name), &runner));
        assert!(wait_for(|| file("run1.done").exists()), "run 1 shell did not exit:\n{}", runner.text());
        assert!(api.result_of(&lease1).is_none() && api.result_of(&lease2).is_none(), "a run ended too early:\n{}", runner.text());
        *api.asked.cancel_lease.lock().unwrap() = Some(lease1.clone());
        let first = api.wait(&lease1, &runner);
        assert_eq!((first["error"].as_str(), first["exit_code"].as_i64()), (Some("runner lease was cancelled or revoked"), Some(1)), "{first}\n{}", runner.text());
        assert!(wait_for(|| !cli1.runs()), "the stopped run still runs");
        std::thread::sleep(Duration::from_millis(300));
        assert!(api.result_of(&lease2).is_none(), "run 2 ended when run 1 was cancelled:\n{}", runner.text());
        assert!(cli2.runs() && server.runs(), "run 2 or the server died with run 1");
        std::fs::write(file("run2.go"), "go").unwrap();
        let second = api.wait(&lease2, &runner);
        assert!(second["exit_code"] == 0 && second["error"].is_null(), "{second}\n{}", runner.text());
        assert!(wait_for(|| !server.runs()), "the server survived the last run:\n{}", runner.text());
    }

    #[test]
    fn timed_out_quest_run_stops_cli_and_reports_timeout() {
        let (api, place) = a_place_with_the_fake_cli();
        let id = uuid::Uuid::new_v4();
        let marker = place.0.join("cli.pid");
        let mut run = quest(id, None, &format!("sleep_ms: 90000\nmarker: {}\n", marker.display()));
        run["timeout_secs"] = json!(120);
        let lease = api.give(run);
        let runner = cli_runner(&place, &api, id, &[]);
        let cli = wait_pid(&marker, &runner);
        assert!(cli.runs() && api.result_of(&lease).is_none(), "the run ended before its time limit changed:\n{}", runner.text());
        *api.asked.timeout_override.lock().unwrap() = Some((lease.clone(), 1));
        let result = api.wait(&lease, &runner);
        assert!(api.asked.timeout_delivered.load(Ordering::SeqCst), "the shorter limit never arrived:\n{}", runner.text());
        assert_eq!((result["error"].as_str(), result["exit_code"].as_i64()), (Some("runner job timed out"), Some(1)), "{result}\n{}", runner.text());
        assert!(wait_for(|| !cli.runs()), "the timed out cli still runs");
    }

    #[test]
    fn two_concurrent_quests_do_not_affect_each_other() {
        let Some(bash) = bash_and_node() else { return };
        let (api, place) = a_place_with_the_fake_cli();
        let id = uuid::Uuid::new_v4();
        let file = |name: String| place.0.join(name);
        let leases = ["q1", "q2"].map(|name| {
            let server = a_node_server(&file(format!("{name}.pid")));
            api.give(quest(id, None, &format!("bash: {}\nwait_file: {}\nscript: {server}\n", bash.display(), file(format!("{name}.go")).display())))
        });
        let runner = cli_runner(&place, &api, id, &[("WORLD_RUN_CONCURRENCY", "4")]);
        let [first, second] = ["q1", "q2"].map(|name| wait_pid(&file(format!("{name}.pid")), &runner));
        assert!(first.runs() && second.runs());
        std::fs::write(file("q1.go".into()), "go").unwrap();
        api.wait(&leases[0], &runner);
        assert!(wait_for(|| !first.runs()), "the server of quest 1 survived");
        std::thread::sleep(Duration::from_millis(300));
        assert!(second.runs(), "the end of quest 1 killed the server of quest 2");
        std::fs::write(file("q2.go".into()), "go").unwrap();
        api.wait(&leases[1], &runner);
        assert!(wait_for(|| !second.runs()), "the server of quest 2 survived");
    }

    #[test]
    fn hard_killed_runner_leaves_no_quest_or_chat_processes_after_five_seconds() {
        let Some(bash) = bash_and_node() else { return };
        let (api, place) = a_place_with_the_fake_cli();
        let id = uuid::Uuid::new_v4();
        let file = |name: String| place.0.join(name);
        let prompt = |name: &str| {
            let (cli, server) = (file(format!("{name}_cli.pid")), a_node_server(&file(format!("{name}_server.pid"))));
            format!("bash: {}\nmarker: {}\nwait_file: {}\nscript: {server}\n", bash.display(), cli.display(), file("never.go".into()).display())
        };
        api.give(quest(id, None, &prompt("quest")));
        api.give(chat_turn(id, &prompt("chat")));
        let mut runner = cli_runner(&place, &api, id, &[("WORLD_RUN_CONCURRENCY", "4"), ("WORLD_INBOX_CONCURRENCY", "4"), ("WORLD_WARM_SESSIONS", "0")]);
        let left = ["quest_cli", "quest_server", "chat_cli", "chat_server"].map(|name| wait_pid(&file(format!("{name}.pid")), &runner));
        assert!(left.iter().all(Leftover::runs));
        runner.kill_and_reap();
        assert!(wait_within(Duration::from_secs(5), || !left.iter().any(Leftover::runs)), "programs survived the killed runner");
    }

    #[test]
    fn fifty_sequential_quests_do_not_grow_runner_handle_count() {
        let (api, place) = a_place_with_the_fake_cli();
        let id = uuid::Uuid::new_v4();
        let runner = cli_runner(&place, &api, id, &[("WORLD_RUN_CONCURRENCY", "1")]);
        let run = |times: usize| {
            for _ in 0..times {
                api.wait(&api.give(quest(id, None, "sleep_ms: 1\noutput: ok\n")), &runner);
            }
            std::thread::sleep(Duration::from_millis(200));
            process_handle_count(runner.child.id()).unwrap()
        };
        let (before, after) = (run(5), run(50));
        assert!(after <= before + 25, "the runner keeps handles of ended quests: before={before}, after={after}");
    }

    #[test]
    fn shared_mcp_server_survives_quest_end_and_stops_when_runner_is_killed() {
        let bash = bash_and_node().expect("this test needs Git Bash and node");
        let (api, place) = a_place_with_the_fake_cli();
        let id = uuid::Uuid::new_v4();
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

        let script = format!(r#"{}; node "{}" "{}""#, a_node_server(&quest_srv_pid_file), posix(&call_shim_js), posix(&reply_file));
        let mut job = quest(id, None, &format!("bash: {}\nscript: {script}\n", bash.display()));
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
        let lease = api.give(job);
        let mut runner = cli_runner(&place, &api, id, &[]);
        let quest_srv = wait_pid(&quest_srv_pid_file, &runner);
        let mcp_srv = wait_pid(&mcp_pid_file, &runner);
        let result = api.wait(&lease, &runner);
        assert_eq!(result["exit_code"].as_i64(), Some(0), "quest failed: {result}\n{}", runner.text());
        let reply = std::fs::read_to_string(&reply_file).expect("shim reply written");
        assert!(reply.contains("ping"), "shared MCP server did not answer tools/list: {reply}");

        assert!(wait_for(|| !quest_srv.runs()), "quest server {} survived quest end", quest_srv.0.pid);
        std::thread::sleep(Duration::from_millis(800));
        assert!(mcp_srv.runs(), "shared MCP server {} died when quest ended:\n{}", mcp_srv.0.pid, runner.text());

        runner.kill_and_reap();
        wait_within(Duration::from_secs(5), || !mcp_srv.runs());
        assert!(!mcp_srv.runs(), "shared MCP server {} survived hard runner kill after 5s", mcp_srv.0.pid);
    }

    fn run_bounded_host(command: &mut Command, err_path: &Path, limit: Duration) -> (ExitStatus, String, ProcessTreeGuard) {
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(std::fs::File::create(err_path).unwrap());
        let (mut child, guard) = ProcessTreeGuard::spawn_std_hidden(command).unwrap();
        let ended = wait_every(limit, Duration::from_millis(25), || child.try_wait().unwrap().is_some());
        let stderr = std::fs::read_to_string(err_path).unwrap_or_default();
        if !ended {
            guard.terminate_force();
            panic!("the host did not end within {limit:?}:\n{stderr}");
        }
        (child.try_wait().unwrap().unwrap(), stderr, guard)
    }

    #[test]
    fn a_program_of_the_user_in_the_quest_folder_with_the_same_argument_is_never_touched() {
        let bash = bash_and_node().expect("this test needs Git Bash and node");
        let (api, place) = a_place_with_the_fake_cli();
        let id = uuid::Uuid::new_v4();
        let (user_pid, quest_pid, release) = (place.0.join("user.pid"), place.0.join("quest.pid"), place.0.join("go"));
        let script = a_node_server(&quest_pid);
        let job = quest(id, None, &format!("bash: {}\nwait_file: {}\nscript: {script}\n", bash.display(), release.display()));
        let quest_temp = place.quest_temp(job["task_id"].as_str().unwrap());
        let workspace = place.root().join("workspaces").join(job["workspace"]["key"].as_str().unwrap());
        std::fs::create_dir_all(&workspace).unwrap();

        let mut launcher = Command::new("node");
        launcher
            .args([
                "-e",
                "const fs=require('fs'),cp=require('child_process'); const c=cp.spawn(process.execPath,['-e','setInterval(()=>{},1000)',process.argv[2]],{detached:true,stdio:'ignore'}); fs.writeFileSync(process.argv[1],String(c.pid)); c.unref();",
                user_pid.to_str().unwrap(),
                quest_temp.to_str().unwrap(),
            ])
            .current_dir(&workspace)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (mut launcher, _user_guard) = ProcessTreeGuard::spawn_std_hidden(&mut launcher).unwrap();
        let [user] = wait_pids(&user_pid, || "the program of the user did not start".into());
        assert!(wait_for(|| launcher.try_wait().unwrap().is_some()) && user.runs(), "the program of the user is an orphan and runs");
        drop(launcher);

        let lease = api.give(job);
        let mut runner = cli_runner(&place, &api, id, &[]);
        let server = wait_pid(&quest_pid, &runner);
        assert!(server.runs());
        std::fs::write(&release, "go").unwrap();
        api.wait(&lease, &runner);
        assert!(wait_for(|| !server.runs()), "the server of the quest survived");
        std::thread::sleep(Duration::from_millis(400));
        assert!(user.runs(), "stopped at the end of the quest");
        api.asked.clear_caches.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(500));
        assert!(user.runs(), "stopped by the cache cleanup");
        runner.stops_cleanly();
        let mut restarted = cli_runner(&place, &api, id, &[]);
        std::thread::sleep(Duration::from_millis(400));
        assert!(user.runs(), "stopped by the restart");
        restarted.kill_and_reap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(user.runs(), "stopped with the killed runner");
    }

    fn fake_claude(folder: &Path) {
        let program = folder.join(format!("claude{}", std::env::consts::EXE_SUFFIX));
        compile_test_program("claude.rs", &program);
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

    fn claude_quest(runner: uuid::Uuid, mode: &str, files: [&Path; 2]) -> Value {
        let [pid_file, inbox_log] = files.map(posix);
        let mut job = quest(runner, None, &format!("mode={mode}|pid_file={pid_file}|inbox_log={inbox_log}|"));
        job["cli"] = json!("claude");
        job["model"] = json!("sonnet");
        job["max_turns"] = json!(8);
        job["approval"] = json!("full");
        job
    }

    fn a_place_with_the_fake_claude(id: uuid::Uuid) -> (Api, Place, Runner) {
        let (api, place) = (Api::new(), Place::new());
        fake_claude(&place.0.join("fake provider"));
        let runner = place.runner_with(&api.address, id, |command| {
            isolated_claude(&place, command).unwrap();
            command.env("WORLD_TASK_SANDBOX", "off");
        });
        (api, place, runner)
    }

    #[test]
    fn claude_exited_parent_retained_pipes_preserve_result_and_cleanup() {
        let id = uuid::Uuid::new_v4();
        let (api, place, mut runner) = a_place_with_the_fake_claude(id);
        for mode in ["pipe-stdout", "pipe-stderr", "pipe-both", "pipe-none", "pipe-final", "pipe-partial", "pipe-cancel"] {
            let pid_file = place.0.join(format!("{mode}.pids"));
            let lease = api.give(claude_quest(id, mode, [&pid_file, &place.0.join(format!("{mode}.jsonl"))]));
            let [parent, helper] = wait_pids(&pid_file, || runner.text());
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
                    assert_eq!(result["output"].as_str(), Some("partial before failure"), "partial output lost: {result}");
                }
                _ => assert!(result["error"].as_str().is_some_and(|error| error.contains("exited with code 2") && error.contains("controlled pipe failure")), "{mode}: {result}"),
            }
        }
        runner.stops_cleanly();
    }

    fn steer_a_claude_quest(mode: &str, text: &str) -> (String, Vec<Value>) {
        let id = uuid::Uuid::new_v4();
        let (api, place, mut runner) = a_place_with_the_fake_claude(id);
        let (pid_file, inbox_log) = (place.0.join(format!("claude {mode}.pids")), place.0.join(format!("claude {mode}.jsonl")));
        let lease = api.give(claude_quest(id, mode, [&pid_file, &inbox_log]));
        let [cli, helper] = wait_pids(&pid_file, || format!("result={:?}\n{}", api.result_of(&lease), runner.text()));
        assert!(cli.runs() && helper.runs(), "the fake claude ended before the message");
        let steer = uuid::Uuid::new_v4().to_string();
        api.asked.steers.lock().unwrap().insert(lease.clone(), vec![json!({ "id": steer, "text": text, "interrupt": mode == "interrupt" })]);
        let result = api.wait(&lease, &runner);
        assert!(wait_for(|| !cli.runs() && !helper.runs()), "a program of the run survived");
        assert_eq!(result["exit_code"].as_i64(), Some(0), "{result}\n{}", runner.text());
        assert!(result["steered"].as_array().is_some_and(|ids| ids.contains(&json!(steer))), "the message was not acknowledged: {result}");
        let lines = std::fs::read_to_string(&inbox_log).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        runner.stops_cleanly();
        (result["output"].as_str().unwrap_or_default().to_string(), lines)
    }

    #[test]
    fn claude_ordinary_steering_preserves_early_result_and_acknowledges_delivery() {
        let (output, lines) = steer_a_claude_quest("ordinary", "ordinary steer directive");
        assert!(output.contains("turn-1-early") && output.contains("turn-2-steered"), "{output}");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0]["type"] == "user" && lines[0].to_string().contains("ordinary steer directive"), "{lines:?}");
    }

    #[test]
    fn claude_interrupt_steering_sends_control_request_before_user_message() {
        let (output, lines) = steer_a_claude_quest("interrupt", "switch direction now");
        assert!(output.contains("after-interrupt"), "{output}");
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0]["type"] == "control_request" && lines[0]["request"]["subtype"] == "interrupt", "{lines:?}");
        let replacement = lines[1].to_string();
        assert!(lines[1]["type"] == "user" && replacement.contains("switch direction now") && replacement.contains("The step you were running was stopped"), "{lines:?}");
    }
}
