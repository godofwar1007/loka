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

#[cfg(unix)]
fn keep_own_output() {}

fn main() {
    if std::env::args().nth(1).as_deref() != Some("run") {
        return;
    }
    keep_own_output();
    let mut prompt = String::new();
    std::io::stdin().read_to_string(&mut prompt).unwrap();
    let asked = |name: &str| prompt.lines().find_map(|line| line.strip_prefix(name)).unwrap().to_string();
    let temp = std::env::var("TMPDIR").unwrap().replace('\\', "/");
    let script = asked("script: ").replace("{temp}", &temp);
    let shell = Command::new(asked("bash: ")).args(["-c", &script]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap();
    println!(r#"{{"type":"text","sessionID":"ses_fake","part":{{"messageID":"msg_fake","text":"the shell ended with {}"}}}}"#, shell.code().unwrap_or(-1));
}
