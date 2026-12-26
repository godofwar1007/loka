use loka_shared::platform::ipc::{connect_within, SyncIpcStream};
use loka_shared::platform::HOME_VAR;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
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

    fn runner(&self, api: &str) -> Runner {
        let mut command = self.agent(&["runner"]);
        command
            .env("WORLD_RUNNER_URL", api)
            .env("WORLD_RUNNER_ID", uuid::Uuid::new_v4().to_string())
            .env("WORLD_RUNNER_TOKEN", "test-token")
            .env("WORLD_RUNNER_ROOT", self.root())
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(self.0.join("log")).unwrap())
            .stderr(std::fs::File::create(self.0.join("errors")).unwrap());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0000_0200);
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

#[cfg(windows)]
mod windows {
    use super::*;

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
}
