#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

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
#[cfg(windows)]
pub use windows::{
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
    fn disk_space_reports_dirs_files_canonical_paths_and_rejects_missing() {
        let (free, total) = disk_space(&std::env::temp_dir()).expect("temp dir disk space");
        assert!(total > 0.0 && free >= 0.0 && free <= total);

        let dir = std::env::temp_dir().join(format!("loka space {}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("probe.txt");
        std::fs::write(&file, b"ok").unwrap();

        let (file_free, file_total) = disk_space(&file).expect("file path disk space");
        assert!(file_total > 0.0 && file_free >= 0.0 && file_free <= file_total);

        let canonical_dir = std::fs::canonicalize(&dir).unwrap();
        let (cdir_free, cdir_total) = disk_space(&canonical_dir).expect("canonical dir disk space");
        assert!(cdir_total > 0.0 && cdir_free >= 0.0 && cdir_free <= cdir_total);

        let canonical_file = std::fs::canonicalize(&file).unwrap();
        let (cfile_free, cfile_total) = disk_space(&canonical_file).expect("canonical file disk space");
        assert!(cfile_total > 0.0 && cfile_free >= 0.0 && cfile_free <= cfile_total);

        let (rel_free, rel_total) = disk_space(Path::new("Cargo.toml")).expect("relative file disk space");
        assert!(rel_total > 0.0 && rel_free >= 0.0 && rel_free <= rel_total);

        let missing = dir.join("does-not-exist");
        assert!(disk_space(&missing).is_none());

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn write_private_file_creates_nested_dirs_and_truncates_on_overwrite() {
        let dir = std::env::temp_dir().join(format!("loka platform {}", Uuid::new_v4().simple()));
        let path = dir.join("nested").join("secret.key");
        write_private_file(&path, b"first-longer-secret-payload").unwrap();
        write_private_file(&path, b"short").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"short");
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
        let host = crate::telemetry::host();
        assert!(!host.is_empty() && host != "unknown" && !host.contains('.'), "unexpected host: {host}");
        assert!(process_cpu_seconds().is_some_and(|seconds| seconds.is_finite() && seconds >= 0.0));
        assert!(resident_bytes().is_some_and(|bytes| bytes > 0));
        assert!(open_files().is_some_and(|count| count > 0));
    }

    #[test]
    fn login_shell_resolves_to_an_existing_file() {
        let shell = login_shell();
        assert!(Path::new(&shell).is_file(), "shell path does not exist: {shell}");
        #[cfg(windows)]
        assert!(shell.to_ascii_lowercase().ends_with(".exe"), "expected Windows executable shell: {shell}");
    }

    #[cfg(windows)]
    #[test]
    fn windows_platform_contracts() {
        assert_eq!(raise_open_files(), None);
        assert!(hide_process_memory());
        assert_eq!(account_shell(), None);
    }
}
