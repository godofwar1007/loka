use std::io::Read;
use std::process::{Command, Stdio};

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
    if std::env::args().nth(1).as_deref() != Some("run") {
        return;
    }
    keep_own_output();
    let mut prompt = String::new();
    std::io::stdin().read_to_string(&mut prompt).unwrap();
    let asked = |name: &str| prompt.lines().find_map(|line| line.strip_prefix(name)).map(str::to_string);
    let temp = std::env::var("TMPDIR").unwrap().replace('\\', "/");
    if let Some(pid_file) = asked("hold_child: ") {
        ignore_console_ctrl();
        let mut cmd = Command::new("ping.exe");
        cmd.args(["-n", "60", "127.0.0.1"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0000_0200);
        let mut child = cmd.spawn().unwrap();
        let path = pid_file.replace("{temp}", &temp);
        std::fs::write(&path, format!("{} {}", std::process::id(), child.id())).unwrap();
        let _ = child.wait();
        return;
    }
    let script = asked("script: ").unwrap().replace("{temp}", &temp);
    let shell = Command::new(asked("bash: ").unwrap()).args(["-c", &script]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap();
    println!(r#"{{"type":"text","sessionID":"ses_fake","part":{{"messageID":"msg_fake","text":"the shell ended with {}"}}}}"#, shell.code().unwrap_or(-1));
}
