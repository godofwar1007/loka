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

        assert!(disk_space(Path::new("")).is_none());

        #[cfg(windows)]
        let nul_path = Path::new("C:\\foo\0bar");
        #[cfg(unix)]
        let nul_path = Path::new("/tmp/foo\0bar");
        assert!(disk_space(nul_path).is_none());

        #[cfg(windows)]
        {
            let (root_free, root_total) = disk_space(Path::new(r"C:\")).expect("drive root disk space");
            assert!(root_total > 0.0 && root_free >= 0.0 && root_free <= root_total);
        }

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

        let unicode_dir = std::env::temp_dir().join(format!("loka-café-テスト-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&unicode_dir).unwrap();
        let unicode_file = unicode_dir.join("probe-データ.txt");
        std::fs::write(&unicode_file, b"ok").unwrap();

        let (udir_free, udir_total) = disk_space(&unicode_dir).expect("unicode dir disk space");
        assert!(udir_total > 0.0 && udir_free >= 0.0 && udir_free <= udir_total);
        let (ufile_free, ufile_total) = disk_space(&unicode_file).expect("unicode file disk space");
        assert!(ufile_total > 0.0 && ufile_free >= 0.0 && ufile_free <= ufile_total);
        let canonical_unicode = std::fs::canonicalize(&unicode_file).unwrap();
        let (cu_free, cu_total) = disk_space(&canonical_unicode).expect("canonical unicode disk space");
        assert!(cu_total > 0.0 && cu_free >= 0.0 && cu_free <= cu_total);

        let missing = dir.join("does-not-exist");
        assert!(disk_space(&missing).is_none());

        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&unicode_dir).unwrap();
    }

    #[test]
    fn write_private_file_creates_nested_dirs_and_truncates_on_overwrite() {
        let dir = std::env::temp_dir().join(format!("loka platform {}", Uuid::new_v4().simple()));
        let path = dir.join("nested").join("secret.key");
        write_private_file(&path, b"first-longer-secret-payload").unwrap();
        write_private_file(&path, b"short").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"short");
        write_private_file(&path, b"").unwrap();
        assert!(std::fs::read(&path).unwrap().is_empty());

        let unicode_path = dir.join("café-テスト").join("secret.key");
        write_private_file(&unicode_path, b"unicode-secret").unwrap();
        assert_eq!(std::fs::read(&unicode_path).unwrap(), b"unicode-secret");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(&unicode_path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        #[cfg(windows)]
        {
            let output = std::process::Command::new("icacls").arg(&path).output().unwrap();
            assert!(output.status.success(), "icacls failed: {}", String::from_utf8_lossy(&output.stderr));
            let acl = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
            assert!(!acl.contains(r"builtin\users"), "unexpected BUILTIN\\Users ACE: {acl}");
            assert!(!acl.contains("authenticated users"), "unexpected Authenticated Users ACE: {acl}");
            assert!(!acl.contains("everyone"), "unexpected Everyone ACE: {acl}");
            assert!(acl.contains("owner rights"), "missing OWNER RIGHTS ACE: {acl}");
            assert!(!acl.contains("(i)"), "unexpected inherited ACE: {acl}");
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

    #[test]
    fn platform_calls_are_safe_under_concurrent_threads() {
        let handles: Vec<_> = (0..8)
            .map(|_| {
                std::thread::spawn(|| {
                    let temp = std::env::temp_dir();
                    for _ in 0..4 {
                        let (free, total) = disk_space(&temp).expect("concurrent disk space");
                        assert!(total > 0.0 && free >= 0.0 && free <= total);
                        assert!(host_name().is_some_and(|name| !name.is_empty()));
                        assert!(process_cpu_seconds().is_some_and(|seconds| seconds.is_finite() && seconds >= 0.0));
                        assert!(resident_bytes().is_some_and(|bytes| bytes > 0));
                        assert!(open_files().is_some_and(|count| count > 0));
                        assert!(Path::new(&login_shell()).is_file());
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_platform_contracts() {
        assert_eq!(raise_open_files(), None);
        assert!(hide_process_memory());
        assert_eq!(account_shell(), None);
    }

    #[cfg(windows)]
    #[test]
    fn disk_space_handles_paths_longer_than_260_chars() {
        let base = std::env::temp_dir().join(format!("loka-long-{}", Uuid::new_v4().simple()));
        let mut long_dir = base.clone();
        while long_dir.as_os_str().len() <= 280 {
            long_dir.push("segment_1234567890_abcdefghij");
        }
        let verbatim = std::path::PathBuf::from(format!(r"\\?\{}", long_dir.display()));
        std::fs::create_dir_all(&verbatim).unwrap();
        let (free, total) = disk_space(&long_dir).expect("long path disk space");
        assert!(total > 0.0 && free >= 0.0 && free <= total);
        std::fs::remove_dir_all(&verbatim).unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }
}
