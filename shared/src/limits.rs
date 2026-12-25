pub fn raise_open_files() -> Option<u64> {
    crate::platform::raise_open_files()
}

pub fn hide_process_memory() -> bool {
    crate::platform::hide_process_memory()
}

pub fn open_files() -> Option<usize> {
    crate::platform::open_files()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_memory_can_be_hidden() {
        assert!(hide_process_memory());
    }

    #[cfg(unix)]
    #[test]
    fn raises_a_low_open_files_limit() {
        let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) };
        let low = libc::rlimit { rlim_cur: 256, rlim_max: limit.rlim_max };
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &low) }, 0);
        let raised = raise_open_files().unwrap();
        assert!(raised > 256, "still {raised}");
        assert!(open_files().unwrap() > 0);
    }
}
