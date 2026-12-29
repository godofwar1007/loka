#[cfg(windows)]
mod imp {
    use std::path::PathBuf;
    use std::process::{Child, Command, ExitStatus, Stdio};
    use std::time::{Duration, Instant};

    extern "system" {
        fn GenerateConsoleCtrlEvent(ctrl_event: u32, process_group_id: u32) -> i32;
        fn SetConsoleCtrlHandler(handler: Option<extern "system" fn(u32) -> i32>, add: i32) -> i32;
    }

    extern "system" fn ignore_ctrl(_event: u32) -> i32 {
        1
    }

    struct OwnedChild(Child);

    impl OwnedChild {
        fn wait_bounded(&mut self, limit: Duration) -> Option<ExitStatus> {
            let deadline = Instant::now() + limit;
            while Instant::now() < deadline {
                if let Ok(Some(status)) = self.0.try_wait() {
                    return Some(status);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            self.0.try_wait().ok().flatten()
        }

        fn kill_and_reap(&mut self) {
            let _ = self.0.kill();
            let _ = self.wait_bounded(Duration::from_secs(5));
        }
    }

    impl Drop for OwnedChild {
        fn drop(&mut self) {
            if matches!(self.0.try_wait(), Ok(None)) {
                self.kill_and_reap();
            }
        }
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
        let exit_wait_ms: u64 = args.next().and_then(|value| value.to_str()?.parse().ok()).unwrap_or(30_000);

        let mut child = OwnedChild(
            Command::new(&runner_exe)
                .arg("runner")
                .stdin(Stdio::null())
                .stdout(std::fs::File::create(&log_file).unwrap())
                .stderr(std::fs::File::create(&err_file).unwrap())
                .spawn()
                .expect("spawn runner"),
        );

        let deadline = Instant::now() + Duration::from_secs(60);
        let mut saw_marker = false;
        while Instant::now() < deadline {
            if std::fs::read_to_string(&marker).is_ok_and(|s| !s.trim().is_empty()) {
                saw_marker = true;
                break;
            }
            if let Ok(Some(status)) = child.0.try_wait() {
                eprintln!("runner exited before marker appeared: {status:?}");
                std::process::exit(status.code().unwrap_or(2));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if !saw_marker {
            eprintln!("timed out waiting for marker {}", marker.display());
            child.kill_and_reap();
            std::process::exit(8);
        }
        std::thread::sleep(Duration::from_millis(delay_ms));
        unsafe {
            SetConsoleCtrlHandler(Some(ignore_ctrl), 1);
            for (index, &event) in events.iter().enumerate() {
                if GenerateConsoleCtrlEvent(event, 0) == 0 {
                    child.kill_and_reap();
                    std::process::exit(7);
                }
                if index + 1 < events.len() {
                    std::thread::sleep(Duration::from_millis(gap_ms));
                }
            }
        }
        match child.wait_bounded(Duration::from_millis(exit_wait_ms)) {
            Some(status) => std::process::exit(status.code().unwrap_or(1)),
            None => {
                eprintln!("timed out waiting for child exit after {}ms", exit_wait_ms);
                child.kill_and_reap();
                std::process::exit(9);
            }
        }
    }
}

fn main() {
    #[cfg(windows)]
    imp::run();
}
