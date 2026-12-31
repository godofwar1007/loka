use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

fn started(file: &str) {
    std::fs::write(file, std::process::id().to_string()).unwrap();
}

fn wait_for(file: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !std::path::Path::new(file).exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn say(line: &str) {
    let _ = writeln!(std::io::stdout(), "{line}");
}

fn id(line: &str) -> &str {
    line.split_once(r#""id":"#).and_then(|(_, rest)| rest.split([',', '}']).next()).unwrap_or("0")
}

fn codex_app_server(line: &str) {
    let answer = |result: &str| say(&format!(r#"{{"jsonrpc":"2.0","id":{},"result":{result}}}"#, id(line)));
    if line.contains(r#""initialize""#) || line.contains(r#""account/login/start""#) {
        answer("{}");
    } else if line.contains(r#""thread/start""#) {
        answer(r#"{"thread":{"id":"t1"}}"#);
    } else if line.contains(r#""turn/start""#) {
        wait_for("release.txt");
        answer(r#"{"turn":{"id":"turn1"}}"#);
        say(r#"{"jsonrpc":"2.0","method":"item/completed","params":{"threadId":"t1","item":{"type":"agentMessage","id":"m1","text":"ok"}}}"#);
        say(r#"{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"t1","turn":{"id":"turn1","status":"completed"}}}"#);
    }
}

fn omp_rpc(line: &str) {
    if line.contains(r#""get_state""#) {
        say(&format!(r#"{{"type":"response","id":{},"success":true,"data":{{"sessionId":"omp1"}}}}"#, id(line)));
    } else if line.contains(r#""prompt""#) {
        wait_for("release.txt");
        say(r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"ok"}]}}"#);
        say(&format!(r#"{{"type":"prompt_result","id":{},"status":"ok","sessionSettled":true}}"#, id(line)));
        say(r#"{"type":"agent_end"}"#);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let has = |wanted: &str| args.iter().any(|arg| arg == wanted);
    let name = std::path::Path::new(&args[0]).file_stem().unwrap().to_str().unwrap().to_ascii_lowercase();
    if has("--version") {
        return say("2.1.358 (Claude Code)");
    }
    if has("--help") {
        return say("--print --tools --setting-sources --strict-mcp-config --fork-session --system-prompt --output-format --effort --permission-mode --include-partial-messages --verbose --model --max-turns --resume --mcp-config --settings --append-system-prompt");
    }
    if has("__loka_probe__") {
        return;
    }
    if has("auth") && has("status") {
        return say(r#"{"loggedIn":true,"authMethod":"claude.ai"}"#);
    }
    if name == "opencode" && has("export") {
        started("export.pid");
        wait_for("export.go");
        return say(r#"{"info":{"id":"o1","projectID":"p1","directory":".","title":"t","version":"1","time":{"created":1,"updated":1}},"messages":[]}"#);
    }
    if name == "opencode" && has("import") {
        started("import.pid");
        return wait_for("import.go");
    }
    started("pid.txt");
    let served: Option<fn(&str)> = match name.as_str() {
        "codex" if has("app-server") => Some(codex_app_server),
        "omp" if has("rpc") => Some(omp_rpc),
        _ => None,
    };
    if let Some(answer) = served {
        return std::io::stdin().lock().lines().map_while(Result::ok).for_each(|line| answer(&line));
    }
    wait_for("release.txt");
    match name.as_str() {
        "claude" => say(r#"{"type":"result","subtype":"success","result":"ok","session_id":"s1","total_cost_usd":0.0}"#),
        "codex" => {
            say(r#"{"type":"thread.started","thread_id":"t1"}"#);
            say(r#"{"type":"item.completed","item":{"type":"agent_message","text":"ok"}}"#);
            say(r#"{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":1}}"#);
        }
        "cursor-agent" => say(r#"{"type":"result","subtype":"success","result":"ok","session_id":"c1"}"#),
        "opencode" => say(r#"{"type":"text","sessionID":"o1","part":{"messageID":"m1","text":"ok"}}"#),
        "omp" => say(r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"ok"}]}}"#),
        _ => say("ok"),
    }
}
