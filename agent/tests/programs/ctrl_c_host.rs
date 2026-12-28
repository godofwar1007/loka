#[cfg(windows)]
mod imp {
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    extern "system" {
        fn GenerateConsoleCtrlEvent(ctrl_event: u32, process_group_id: u32) -> i32;
        fn SetConsoleCtrlHandler(handler: Option<extern "system" fn(u32) -> i32>, add: i32) -> i32;
    }

    extern "system" fn ignore_ctrl(_event: u32) -> i32 {
        1
    }

    pub fn run() {
        let mut args = std::env::args_os().skip(1);
        let runner_exe = PathBuf::from(args.next().expect("runner exe"));
        let marker = PathBuf::from(args.next().expect("marker"));
        let events_arg = args.next().expect("events").to_str().unwrap().to_string();
        let events: Vec<u32> = events_arg.split(',').map(|item| item.trim().parse().expect("event code")).collect();
        let log_file = PathBuf::from(args.next().expect("log"));
        let err_file = PathBuf::from(args.next().expect("err"));
        let delay_ms: u64 = args.next().expect("delay_ms").to_str().unwrap().parse().unwrap();
        let gap_ms: u64 = args.next().and_then(|value| value.to_str()?.parse().ok()).unwrap_or(40);

        let mut child = Command::new(&runner_exe)
            .arg("runner")
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(&log_file).unwrap())
            .stderr(std::fs::File::create(&err_file).unwrap())
            .spawn()
            .expect("spawn runner");

        let deadline = Instant::now() + Duration::from_secs(60);
        let mut saw_marker = false;
        while Instant::now() < deadline {
            if std::fs::read_to_string(&marker).is_ok_and(|s| !s.trim().is_empty()) {
                saw_marker = true;
                break;
            }
            if let Ok(Some(status)) = child.try_wait() {
                eprintln!("runner exited before marker appeared: {status:?}");
                std::process::exit(status.code().unwrap_or(2));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if !saw_marker {
            eprintln!("timed out waiting for marker {}", marker.display());
            let _ = child.kill();
            let _ = child.wait();
            std::process::exit(8);
        }
        std::thread::sleep(Duration::from_millis(delay_ms));
        unsafe {
            SetConsoleCtrlHandler(Some(ignore_ctrl), 1);
            for (index, &event) in events.iter().enumerate() {
                if GenerateConsoleCtrlEvent(event, 0) == 0 {
                    let _ = child.kill();
                    let _ = child.wait();
                    std::process::exit(7);
                }
                if index + 1 < events.len() {
                    std::thread::sleep(Duration::from_millis(gap_ms));
                }
            }
        }
        let status = child.wait().expect("wait runner");
        std::process::exit(status.code().unwrap_or(1));
    }
}

fn main() {
    #[cfg(windows)]
    imp::run();
}
