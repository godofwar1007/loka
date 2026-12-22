#[cfg(unix)]
mod unix;

#[cfg(unix)]
pub use unix::{
    account_shell,
    disk_space,
    hide_process_memory,
    host_name,
    login_shell,
    open_files,
    process_cpu_seconds,
    raise_open_files,
    resident_bytes,
    write_private_file,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use uuid::Uuid;

    #[test]
    fn disk_space_reports_temp_dir_and_rejects_missing_path() {
        let (free, total) = disk_space(&std::env::temp_dir()).expect("temp dir disk space");
        assert!(total > 0.0 && free >= 0.0 && free <= total);
        let missing = std::env::temp_dir().join(format!("loka-missing-{}", Uuid::new_v4().simple()));
        assert!(disk_space(&missing).is_none());
    }

    #[test]
    fn write_private_file_creates_nested_dirs_and_overwrites() {
        let dir = std::env::temp_dir().join(format!("loka platform {}", Uuid::new_v4().simple()));
        let path = dir.join("nested").join("secret.key");
        write_private_file(&path, b"first").unwrap();
        write_private_file(&path, b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn process_metrics_and_host_are_available() {
        assert!(host_name().is_some_and(|name| !name.is_empty()));
        assert!(process_cpu_seconds().is_some_and(|seconds| seconds >= 0.0));
        assert!(resident_bytes().is_some_and(|bytes| bytes > 0));
        assert!(open_files().is_some_and(|count| count > 0));
    }

    #[test]
    fn login_shell_resolves_to_an_existing_file() {
        let shell = login_shell();
        assert!(Path::new(&shell).is_file(), "shell path does not exist: {shell}");
    }
}
