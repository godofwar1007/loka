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
    let end = rest
        .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\\' | ',' | '}'))
        .unwrap_or(rest.len());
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

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("hold-child-helper") {
        std::thread::sleep(Duration::from_secs(60));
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
    if args.get(1).map(String::as_str) == Some("auth") && args.get(2).map(String::as_str) == Some("status") {
        println!(r#"{{"loggedIn":true}}"#);
        return;
    }

    let mut lines = BufReader::new(std::io::stdin()).lines();
    let Some(Ok(first)) = lines.next() else {
        return;
    };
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
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut helper_cmd, 0x0000_0200);
    let helper = helper_cmd.spawn().unwrap();
    if let Some(path) = pid_file.as_deref() {
        std::fs::write(path, format!("{} {}", std::process::id(), helper.id())).unwrap();
    }

    emit(r#"{"type":"system","subtype":"init","session_id":"ses_steer","permissionMode":"bypassPermissions"}"#);
    emit(r#"{"type":"user","isReplay":true,"message":{"role":"user","content":"init"}}"#);

    match mode.as_str() {
        "ordinary" => {
            if let Some(Ok(second)) = lines.next() {
                if let Some(path) = inbox_log.as_deref() {
                    append_line(path, &second);
                }
                emit(r#"{"type":"result","subtype":"success","is_error":false,"result":"turn-1-early","session_id":"ses_steer","num_turns":1}"#);
                std::thread::sleep(Duration::from_millis(120));
                emit(r#"{"type":"user","isReplay":true,"message":{"role":"user","content":"steered"}}"#);
                emit(r#"{"type":"result","subtype":"success","is_error":false,"result":"turn-2-steered","session_id":"ses_steer","num_turns":2}"#);
            }
            for _ in lines {}
        }
        "interrupt" => {
            emit(r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"sleep"}}]}}"#);
            if let (Some(Ok(second)), Some(Ok(third))) = (lines.next(), lines.next()) {
                if let Some(path) = inbox_log.as_deref() {
                    append_line(path, &second);
                    append_line(path, &third);
                }
                emit(r#"{"type":"user","isReplay":true,"message":{"role":"user","content":"interrupted"}}"#);
                emit(r#"{"type":"result","subtype":"success","is_error":false,"result":"after-interrupt","session_id":"ses_steer","num_turns":2}"#);
            }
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
