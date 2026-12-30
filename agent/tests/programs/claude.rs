use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

#[cfg(windows)]
fn keep_own_output() {
    use std::os::windows::io::AsRawHandle;
    extern "system" {
        fn SetHandleInformation(handle: *mut std::ffi::c_void, mask: u32, flags: u32) -> i32;
    }
    for handle in [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ] {
        unsafe { SetHandleInformation(handle, 1, 0) };
    }
}

#[cfg(unix)]
fn keep_own_output() {}

fn field(line: &str, key: &str) -> Option<String> {
    let start = line.find(key)? + key.len();
    let rest = &line[start..];
    let end = rest.find('|')?;
    let value = &rest[..end];
    (!value.is_empty()).then(|| value.to_string())
}

fn append_line(path: &str, line: &str) {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    writeln!(file, "{line}").unwrap();
    file.flush().unwrap();
}

fn emit(line: &str) {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{line}").unwrap();
    out.flush().unwrap();
}

fn input(lines: &std::sync::mpsc::Receiver<String>, expected: &str, log: Option<&str>) -> String {
    let line = lines.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|error| {
        eprintln!("fake protocol violation: expected {expected}, observed missing input: {error}");
        std::process::exit(3);
    });
    if let Some(path) = log {
        append_line(path, &line);
    }
    if !line.contains(expected) {
        eprintln!("fake protocol violation: expected {expected}, observed {line}");
        std::process::exit(3);
    }
    line
}

fn main() {
    std::fs::write(std::env::current_exe().unwrap().with_file_name("selected"), std::process::id().to_string()).unwrap();
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("hold-child-helper") {
        std::thread::sleep(Duration::from_secs(if args.len() > 2 { 8 } else { 60 }));
        return;
    }
    if args.iter().any(|a| a == "--version") {
        println!("2.0.0 (Claude Code)");
        return;
    }
    if args.iter().any(|a| a == "--help") {
        println!(
            "--print --output-format --tools --setting-sources --strict-mcp-config --fork-session --system-prompt --permission-mode <mode> (choices: \"default\", \"bypassPermissions\", \"dontAsk\", \"auto\") --thinking-display --include-partial-messages --effort <level> (low, medium, high, max)"
        );
        return;
    }
    if args.windows(2).any(|w| w[0] == "--thinking-display" && w[1] == "__loka_probe__") {
        eprintln!("error: --thinking-display must be summarized");
        std::process::exit(1);
    }
    if args.windows(2).any(|pair| pair[0] == "auth" && pair[1] == "status") {
        println!(r#"{{"loggedIn":true}}"#);
        return;
    }

    let (tx, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(std::io::stdin()).lines() {
            if tx.send(line.unwrap()).is_err() { break; }
        }
    });
    let first = input(&lines, "", None);
    if first.contains(r#""subtype":"initialize""#) || first.contains(r#""subtype": "initialize""#) {
        emit(r#"{"type":"control_response","response":{"response":{"models":[{"value":"sonnet","displayName":"Sonnet"}]}}}"#);
        return;
    }

    let mode = field(&first, "mode=").unwrap_or_else(|| "ordinary".to_string());
    let pid_file = field(&first, "pid_file=");
    let inbox_log = field(&first, "inbox_log=");
    keep_own_output();

    let mut helper_cmd = Command::new(std::env::current_exe().unwrap());
    helper_cmd
        .arg("hold-child-helper")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if mode.starts_with("pipe-") {
        helper_cmd.arg("bounded");
        if mode.contains("stdout") || mode.contains("both") || mode.contains("final") || mode.contains("partial") || mode == "pipe-cancel" {
            helper_cmd.stdout(Stdio::inherit());
        }
        if mode.contains("stderr") || mode.contains("both") || mode == "pipe-cancel" {
            helper_cmd.stderr(Stdio::inherit());
        }
    }
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut helper_cmd, 0x0800_0200);
    let helper = helper_cmd.spawn().unwrap();
    if let Some(path) = pid_file.as_deref() {
        std::fs::write(path, format!("{} {}", std::process::id(), helper.id())).unwrap();
    }

    emit(r#"{"type":"system","subtype":"init","session_id":"ses_steer","permissionMode":"bypassPermissions"}"#);
    emit(r#"{"type":"user","isReplay":true,"message":{"role":"user","content":"init"}}"#);

    if mode.starts_with("pipe-") {
        if mode == "pipe-cancel" {
            for _ in lines {}
            return;
        }
        if mode == "pipe-final" {
            emit(r#"{"type":"result","subtype":"success","is_error":false,"result":"buffered final answer","session_id":"ses_steer","num_turns":1}"#);
            return;
        }
        if mode == "pipe-partial" {
            emit(r#"{"type":"assistant","message":{"id":"partial","content":[{"type":"text","text":"partial before failure"}]}}"#);
        }
        eprintln!("controlled pipe failure");
        std::process::exit(2);
    }

    match mode.as_str() {
        "ordinary" => {
            input(&lines, "\"type\":\"user\"", inbox_log.as_deref());
            emit(r#"{"type":"result","subtype":"success","is_error":false,"result":"turn-1-early","session_id":"ses_steer","num_turns":1}"#);
            emit(r#"{"type":"user","isReplay":true,"message":{"role":"user","content":"steered"}}"#);
            emit(r#"{"type":"result","subtype":"success","is_error":false,"result":"turn-2-steered","session_id":"ses_steer","num_turns":2}"#);
            for _ in lines {}
        }
        "interrupt" => {
            emit(r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"sleep"}}]}}"#);
            input(&lines, "\"type\":\"control_request\"", inbox_log.as_deref());
            input(&lines, "\"type\":\"user\"", inbox_log.as_deref());
            emit(r#"{"type":"user","isReplay":true,"message":{"role":"user","content":"interrupted"}}"#);
            emit(r#"{"type":"result","subtype":"success","is_error":false,"result":"after-interrupt","session_id":"ses_steer","num_turns":2}"#);
            for _ in lines {}
        }
        "cancel" => {
            for _ in lines {}
        }
        "exit_error" => {
            eprintln!("controlled fake claude error");
            std::process::exit(2);
        }
        _ => {
            emit(r#"{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"ses_steer","num_turns":1}"#);
            for _ in lines {}
        }
    }
}
