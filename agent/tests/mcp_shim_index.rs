use loka_shared::platform::ipc::IpcListener;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

fn big_list(id: &Value) -> Value {
    let tools: Vec<Value> = (0..30).map(|i| json!({ "name": format!("tool_{i}"), "description": format!("does {i}. {}", "x".repeat(300)), "inputSchema": { "type": "object" } })).collect();
    json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": tools } })
}

fn fake_hub(socket: PathBuf) -> std::io::Result<()> {
    let (bound_tx, bound_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            match IpcListener::bind(&socket) {
                Ok(listener) => {
                    bound_tx.send(Ok(())).unwrap();
                    serve_one(listener).await;
                }
                Err(error) => bound_tx.send(Err(error)).unwrap(),
            }
        });
    });
    bound_rx.recv().unwrap()
}

async fn serve_one(listener: IpcListener) {
    let (stream, _) = listener.accept().await.unwrap();
    let (reader, mut writer) = stream.into_split();
    let mut lines = tokio::io::BufReader::new(reader).lines();
    let handshake: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(handshake["server"], "fake");
    while let Ok(Some(line)) = lines.next_line().await {
        let message: Value = serde_json::from_str(&line).unwrap();
        let id = message["id"].clone();
        let reply = match message["method"].as_str() {
            Some("tools/list") => big_list(&id),
            Some("tools/call") => json!({ "jsonrpc": "2.0", "id": id, "result": { "content": [{ "type": "text", "text": format!("called {}", message["params"]["name"].as_str().unwrap()) }] } }),
            _ => continue,
        };
        writer.write_all(format!("{reply}\n").as_bytes()).await.unwrap();
    }
}

#[test]
fn the_shim_with_tools_index_lists_the_gateway_and_runs_a_tool_through_it() {
    let dir = std::env::temp_dir().join(format!("loka-shim-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("hub.sock");
    match fake_hub(socket.clone()) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            eprintln!("skipped: this environment does not allow binding a unix socket ({error})");
            return;
        }
        Err(error) => panic!("{error}"),
    }
    let mut shim = Command::new(env!("CARGO_BIN_EXE_loka-agent"))
        .args(["mcp-shim", "--hub", &socket.to_string_lossy(), "fake", "--tools", "index"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = shim.stdin.take().unwrap();
    let stdout = shim.stdout.take().unwrap();
    let (lines_tx, lines_rx) = mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { return };
            if let Ok(value) = serde_json::from_str(&line) {
                if lines_tx.send(value).is_err() {
                    return;
                }
            }
        }
    });
    let next = || lines_rx.recv_timeout(Duration::from_secs(20)).expect("the shim answered within 20 seconds");

    writeln!(stdin, "{}", json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).unwrap();
    let listed = next();
    let names: Vec<&str> = listed["result"]["tools"].as_array().unwrap().iter().map(|tool| tool["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["find_tools", "use_tool"]);

    writeln!(stdin, "{}", json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "find_tools", "arguments": { "query": "tool_3" } } })).unwrap();
    let found = next();
    assert!(found["result"]["content"][0]["text"].as_str().unwrap().contains("## tool_3"), "{found}");

    writeln!(stdin, "{}", json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "use_tool", "arguments": { "name": "tool_3", "arguments": {} } } })).unwrap();
    let ran = next();
    assert_eq!(ran["result"]["content"][0]["text"], "called tool_3");

    drop(stdin);
    let _ = shim.wait();
    let _ = std::fs::remove_dir_all(&dir);
}
