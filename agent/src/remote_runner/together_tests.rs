use super::*;
use std::process::Stdio;
use tokio::process::{ChildStdin, ChildStdout};

const NAME: &str = "remote_runner::together_tests::plays_its_part";
const PART: &str = "TEST_PART";
const TOOL: &str = "TEST_TOOL";
const OWNER: &str = "TEST_OWNER";
const SOCKET: &str = "TEST_SOCKET";
const DONE: &str = "this part is done";
const PATIENCE: Duration = Duration::from_secs(30);

fn this_program() -> PathBuf {
    std::env::current_exe().unwrap()
}

fn part() -> Option<String> {
    let named = std::env::args().find_map(|arg| arg.strip_prefix("part=").map(str::to_string));
    named.or_else(|| std::env::var(PART).ok())
}

fn on_a_runtime<T>(work: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap().block_on(work)
}

#[test]
fn plays_its_part() {
    let Some(part) = part() else { return };
    let next = |part: &str| {
        let status = std::process::Command::new(this_program()).args(["--exact", NAME, "--nocapture"]).env(PART, part).status();
        status.unwrap().code().unwrap_or(1)
    };
    let code = match part.as_str() {
        "proof" => {
            on_a_runtime(prove_it());
            0
        }
        "speed" => {
            on_a_runtime(time_it());
            0
        }
        "quest" => next("shell"),
        "shell" => next("tool"),
        "tool" => {
            let args: Vec<String> = serde_json::from_str(&std::env::var(TOOL).unwrap()).unwrap();
            std::env::set_var("WORLD_RUNNER_SOCKET", std::env::var(SOCKET).unwrap());
            let ended = match args[0].as_str() {
                "mcp" => on_a_runtime(serve_mcp()),
                "mcp-shim" => crate::mcp_hub::shim::run(&args[1..]),
                other => panic!("no such tool: {other}"),
            };
            i32::from(ended.is_err())
        }
        "server" => {
            serve_a_small_mcp_server();
            0
        }
        other => panic!("no such part: {other}"),
    };
    println!("{DONE}");
    std::process::exit(code);
}

fn serve_a_small_mcp_server() {
    let owner = std::env::var(OWNER).unwrap();
    for line in std::io::stdin().lines() {
        let Ok(request) = serde_json::from_str::<Value>(&line.unwrap()) else { continue };
        let Some(id) = request.get("id") else { continue };
        let result = match request["method"].as_str() {
            Some("initialize") => json!({ "protocolVersion": "2025-06-18", "capabilities": { "tools": {} }, "serverInfo": { "name": "small" } }),
            _ => json!({ "content": [{ "type": "text", "text": owner }] }),
        };
        println!("{}", json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }
}

fn alone(part: &str) -> String {
    let mut command = std::process::Command::new(this_program());
    command.args(["--exact", NAME, "--nocapture"]).env(PART, part);
    let (ended, end) = std::sync::mpsc::channel();
    std::thread::spawn(move || ended.send(command.output()));
    let output = end.recv_timeout(PATIENCE * 10).expect("this part did not end in time").unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success() && text.contains(DONE), "{text}\n{}", String::from_utf8_lossy(&output.stderr));
    text
}

#[test]
fn each_quest_reaches_only_its_own_tools_and_a_stranger_reaches_none() {
    alone("proof");
}

#[test]
#[ignore = "prints how long one tool call takes, run it alone"]
fn how_long_one_tool_call_takes() {
    println!("{}", alone("speed"));
}

struct Program {
    child: tokio::process::Child,
    input: ChildStdin,
    lines: tokio::io::Lines<BufReader<ChildStdout>>,
}

impl Program {
    fn start(tool: &[String], socket: &Path) -> Self {
        let mut command = tokio::process::Command::new(this_program());
        cli::configure_child_environment(&mut command, &BTreeMap::new()).unwrap();
        command
            .args(["--exact", NAME, "--nocapture"])
            .env(PART, "quest")
            .env(TOOL, json!(tool).to_string())
            .env(SOCKET, socket)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().unwrap();
        let input = child.stdin.take().unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        Self { child, input, lines }
    }

    async fn ask(&mut self, id: u64, method: &str, params: Value) -> Value {
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.input.write_all(format!("{request}\n").as_bytes()).await.unwrap();
        let answer = async {
            loop {
                let line = self.lines.next_line().await.unwrap().expect("the tool ended without an answer");
                let reply = line.find('{').and_then(|start| serde_json::from_str::<Value>(&line[start..]).ok());
                if let Some(reply) = reply.filter(|reply| reply["id"] == json!(id)) {
                    return reply;
                }
            }
        };
        tokio::time::timeout(PATIENCE, answer).await.unwrap_or_else(|_| panic!("no answer to {method} in time"))
    }

    async fn end(self) {
        let Self { mut child, input, .. } = self;
        drop(input);
        tokio::time::timeout(PATIENCE, child.wait()).await.expect("the program ends once nobody talks to it").unwrap();
    }
}

struct Quest {
    lease: Uuid,
    token: String,
    pids: SpawnedPids,
    _open: OpenMcpLease,
}

impl Quest {
    fn open(name: &str) -> Self {
        let (lease, token, pids) = (Uuid::new_v4(), format!("token-of-{name}"), SpawnedPids::default());
        let roots = media::MediaRoots::work_only(std::env::temp_dir());
        MCP_LEASES.lock().unwrap().insert(lease, McpLease { token: token.clone(), pids: pids.clone(), roots, delivery: Default::default() });
        Self { lease, token, pids, _open: OpenMcpLease(lease) }
    }

    fn start(&self, tool: &[String], socket: &Path) -> Program {
        let program = Program::start(tool, socket);
        self.pids.lock().unwrap().push(cli::ProcessRoot::of(&program.child).unwrap());
        program
    }
}

async fn an_api_that_repeats_who_asked() -> Arc<dyn RunnerTransport> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = Vec::new();
                let (head, body) = loop {
                    if stream.read_buf(&mut request).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let Some(end) = request.windows(4).position(|four| four == b"\r\n\r\n") else { continue };
                    if let Ok(body) = serde_json::from_reader::<_, Value>(flate2::read::GzDecoder::new(&request[end + 4..])) {
                        break (String::from_utf8_lossy(&request[..end]).into_owned(), body);
                    }
                };
                let path = head.split(' ').nth(1).unwrap_or_default();
                let key = head.lines().find_map(|line| line.to_ascii_lowercase().starts_with("authorization:").then(|| line[14..].trim())).unwrap_or_default();
                let reply = json!({ "jsonrpc": "2.0", "id": body["id"], "result": { "path": path, "key": key } }).to_string();
                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
    Arc::new(HttpRunnerTransport { client: Client::new(), stream_client: Client::new(), base_url, runner_id: Uuid::new_v4(), token: "runner".into() })
}

fn new_socket(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("loka-{name}-{}.sock", &Uuid::new_v4().simple().to_string()[..8]))
}

async fn prove_it() {
    let socket = listen_for_mcp_at(an_api_that_repeats_who_asked().await, new_socket("relay")).await.unwrap();
    let relay = ["mcp".to_string(), "runner".to_string()];
    let quests = [Quest::open("a"), Quest::open("b")];
    for quest in &quests {
        let mut program = quest.start(&relay, &socket);
        let reply = program.ask(1, "tools/list", json!({})).await;
        assert_eq!(reply["result"]["path"], format!("/api/runner/leases/{}/mcp", quest.lease), "{reply}");
        assert_eq!(reply["result"]["key"], format!("RunnerMcp {}", quest.token), "{reply}");
        program.end().await;
    }
    let mut stranger = Program::start(&relay, &socket);
    let refused = stranger.ask(1, "tools/list", json!({})).await;
    assert_eq!(refused["error"]["code"], -32000, "{refused}");
    assert!(refused.get("result").is_none(), "{refused}");
    stranger.end().await;

    let hub = crate::mcp_hub::start(new_socket("hub")).await.unwrap();
    let dir = std::env::temp_dir();
    let mut kept = Vec::new();
    let mut shims = Vec::new();
    for (quest, owner) in quests.iter().zip(["owner-of-a", "owner-of-b"]) {
        let agent = Uuid::new_v4();
        let server = json!({ "command": this_program(), "args": ["--exact", NAME, "--nocapture", "part=server"], "env": { OWNER: owner }, "shared": true });
        let job = crate::mcp_hub::Job {
            isolation: crate::mcp_hub::isolation_for(Some(Uuid::new_v4()), agent),
            agent,
            cwd: &dir,
            pids: quest.pids.clone(),
            passthrough: &[],
            tools: Default::default(),
        };
        let prepared = hub.prepare(job, &serde_json::Map::from_iter([("small".to_string(), server)])).await.unwrap();
        let shim: Vec<String> = serde_json::from_value(prepared.servers["small"]["args"].clone()).unwrap();
        assert_eq!(shim[0], "mcp-shim");
        let mut program = quest.start(&shim, &socket);
        let hello = program.ask(0, "initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test" } })).await;
        assert_eq!(hello["result"]["serverInfo"]["name"], "small", "{hello}");
        let reply = program.ask(1, "tools/call", json!({ "name": "who", "arguments": {} })).await;
        assert_eq!(reply["result"]["content"][0]["text"], owner, "{reply}");
        program.end().await;
        kept.push(prepared);
        shims.push(shim);
    }
    let mut stranger = Program::start(&shims[0], &socket);
    let refused = stranger.ask(1, "tools/call", json!({ "name": "who", "arguments": {} })).await;
    assert!(refused.get("error").is_some() && refused.get("result").is_none(), "{refused}");
    stranger.end().await;
}

async fn time_it() {
    let api = an_api_that_repeats_who_asked().await;
    let socket = listen_for_mcp_at(api.clone(), new_socket("speed")).await.unwrap();
    let quest = Quest::open("speed");
    let mut program = quest.start(&["mcp".into(), "runner".into()], &socket);
    let mut times = Vec::new();
    for id in 0..220 {
        let asked = Instant::now();
        program.ask(id, "tools/list", json!({})).await;
        times.push(asked.elapsed());
    }
    let mut times = times.split_off(20);
    times.sort();
    println!("one tool call through the relay: median {:?}, 95% {:?}, slowest {:?}", times[100], times[190], times[199]);
    let mut direct = Vec::new();
    for id in 0..200 {
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": "tools/list", "params": {} });
        let asked = Instant::now();
        assert!(matches!(api.mcp(quest.lease, &quest.token, &request).await, Ok(McpReply::Body(_))));
        direct.push(asked.elapsed());
    }
    direct.sort();
    println!("of that, the call to the API: median {:?}, 95% {:?}", direct[100], direct[190]);
    let mut lookups: Vec<Duration> = (0..200)
        .map(|_| {
            let asked = Instant::now();
            let _ = cli::parent_pid_checked(std::process::id());
            asked.elapsed()
        })
        .collect();
    lookups.sort();
    println!("one parent lookup: median {:?}, slowest {:?}", lookups[100], lookups[199]);
    program.end().await;
}
