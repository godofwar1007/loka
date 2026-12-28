use loka_shared::platform::ipc::{connect_within, SyncIpcStream};
use loka_shared::platform::process::{identify_processes, is_process_alive, terminate_checked_blocking};
use loka_shared::platform::HOME_VAR;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PATIENCE: Duration = Duration::from_secs(60);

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

struct Place(PathBuf);

impl Place {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("loka-run-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::create_dir_all(dir.join("temp")).unwrap();
        #[cfg(unix)]
        let dir = std::fs::canonicalize(&dir).unwrap();
        Self(dir)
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
    clear_caches: AtomicBool,
    new_rules: AtomicBool,
    finished: Mutex<Vec<(String, Value)>>,
}

impl Asked {
    fn answer(&self, path: &str, body: &Value) -> Value {
        if path.ends_with("/poll") {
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
            assert!(result["error"].as_str().is_some_and(|e| !e.is_empty()), "events={events} result={result}\n{logs}");
            assert_eq!(spawned.len(), 2, "events={events} pids={pids_text:?}\n{logs}");
            for child in &spawned {
                assert!(!child.runs(), "events={events} leaked pid {}\n{logs}", child.0);
            }
        }
        let _ = std::fs::remove_dir_all(&bin_dir);
    }
}
