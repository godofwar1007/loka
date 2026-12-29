use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

#[cfg(windows)]
fn keep_own_output() {
    use std::os::windows::io::AsRawHandle;
    extern "system" {
        fn SetHandleInformation(handle: *mut std::ffi::c_void, mask: u32, flags: u32) -> i32;
    }
    for handle in [std::io::stdin().as_raw_handle(), std::io::stdout().as_raw_handle(), std::io::stderr().as_raw_handle()] {
        unsafe { SetHandleInformation(handle, 1, 0) };
    }
}

#[cfg(windows)]
fn ignore_console_ctrl() {
    extern "system" {
        fn SetConsoleCtrlHandler(handler: Option<extern "system" fn(u32) -> i32>, add: i32) -> i32;
    }
    extern "system" fn ignore_ctrl(_event: u32) -> i32 {
        1
    }
    unsafe { SetConsoleCtrlHandler(Some(ignore_ctrl), 1) };
}

#[cfg(unix)]
fn keep_own_output() {}

#[cfg(unix)]
fn ignore_console_ctrl() {}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("hold-child-helper") {
        ignore_console_ctrl();
        std::thread::sleep(Duration::from_secs(60));
        return;
    }
    if std::env::args().nth(1).as_deref() != Some("run") {
        return;
    }
    keep_own_output();
    let mut prompt = String::new();
    std::io::stdin().read_to_string(&mut prompt).unwrap();
    let field = |name: &str| prompt.lines().find_map(|line| line.strip_prefix(name)).map(str::to_string);
    if let Some(sleep_ms) = field("sleep_ms: ") {
        if field("ignore_ctrl: ").is_some() {
            ignore_console_ctrl();
        }
        let session = field("session: ").unwrap_or_else(|| "ses_fake".to_string());
        println!(r#"{{"type":"step_start","sessionID":"{session}"}}"#);
        let _ = std::io::stdout().flush();
        if let Some(marker) = field("marker: ") {
            std::fs::write(&marker, std::process::id().to_string()).unwrap();
        }
        let ms: u64 = sleep_ms.trim().parse().unwrap();
        std::thread::sleep(Duration::from_millis(ms));
        if let Some(error) = field("stderr: ") {
            eprintln!("{error}");
        }
        if let Some(code) = field("exit_code: ") {
            let code: i32 = code.trim().parse().unwrap();
            if code != 0 {
                std::process::exit(code);
            }
        }
        let text = field("output: ").unwrap_or_else(|| "done".to_string());
        println!(r#"{{"type":"text","sessionID":"{session}","part":{{"messageID":"msg_fake","text":"{text}"}}}}"#);
        let _ = std::io::stdout().flush();
        return;
    }
    let temp = std::env::var("TMPDIR").unwrap().replace('\\', "/");
    if let Some(pid_file) = field("hold_child: ") {
        ignore_console_ctrl();
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.arg("hold-child-helper").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0000_0200);
        let mut child = cmd.spawn().unwrap();
        let path = pid_file.replace("{temp}", &temp);
        std::fs::write(&path, format!("{} {}", std::process::id(), child.id())).unwrap();
        let status = child.wait().unwrap();
        if !status.success() {
            std::process::exit(status.code().unwrap_or(1));
        }
        return;
    }
    let script = field("script: ").unwrap().replace("{temp}", &temp);
    if let Some(marker) = field("marker: ") {
        std::fs::write(&marker, std::process::id().to_string()).unwrap();
    }
    let shell = Command::new(field("bash: ").unwrap()).args(["-c", &script]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap();
    if let Some(after_shell) = field("after_shell: ") {
        std::fs::write(&after_shell, "done").unwrap();
    }
    if let Some(wait_file) = field("wait_file: ") {
        let deadline = std::time::Instant::now() + Duration::from_secs(45);
        while !std::path::Path::new(&wait_file).exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    println!(r#"{{"type":"text","sessionID":"ses_fake","part":{{"messageID":"msg_fake","text":"the shell ended with {}"}}}}"#, shell.code().unwrap_or(-1));
}
