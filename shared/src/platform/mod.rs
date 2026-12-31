pub mod ipc;
pub mod process;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub use unix::{
    CLAUDE_NOT_FOUND,
    CLAUDE_PREFLIGHT_HINT,
    CODEX_INTERRUPT_KEEP,
    HOME_VAR,
    HOST_ENV,
    RESERVED_ENV,
    SHELLS_OFF_TEXT,
    SHORT_SOCKET_PATHS,
    STRICT_ROOT_VERIFICATION,
    SUPPORTS_CHAT_SHELL,
    SUPPORTS_COMMAND_LINE_REAP,
    SUPPORTS_CONDITIONAL_SCHEDULES,
    SUPPORTS_SCRIPT_SCHEDULES,
    SUPPORTS_TERMINALS,
    GitBashWatcher,
    account_shell,
    check_home,
    child_home,
    claude_rule_path,
    create_dir_with_private_acl,
    disk_bytes,
    disk_space,
    env_name_starts_with,
    exec,
    git_credentials_dir,
    hide_process_memory,
    home_dir,
    host_name,
    is_own_folder,
    is_private_owner_file,
    is_real_dir,
    is_same_folder,
    lean_claude_allow_rule,
    lean_claude_deny_rule,
    login_shell,
    normal_path,
    no_git_hooks,
    npm_script_in,
    own_file_name,
    open_files,
    own_env,
    path_aliases,
    private_files_dir,
    process_cpu_seconds,
    program_in,
    raise_open_files,
    resident_bytes,
    same_env_name,
    shell_path,
    write_git_hook,
    write_private_file,
};
#[cfg(windows)]
pub use windows::{StopSignals, is_same_file};
#[cfg(windows)]
pub use windows::{
    CLAUDE_NOT_FOUND,
    CLAUDE_PREFLIGHT_HINT,
    CODEX_INTERRUPT_KEEP,
    HOME_VAR,
    HOST_ENV,
    RESERVED_ENV,
    SHELLS_OFF_TEXT,
    SHORT_SOCKET_PATHS,
    STRICT_ROOT_VERIFICATION,
    SUPPORTS_CHAT_SHELL,
    SUPPORTS_COMMAND_LINE_REAP,
    SUPPORTS_CONDITIONAL_SCHEDULES,
    SUPPORTS_SCRIPT_SCHEDULES,
    SUPPORTS_TERMINALS,
    GitBashWatcher,
    account_shell,
    check_home,
    child_home,
    claude_rule_path,
    create_dir_with_private_acl,
    disk_bytes,
    disk_space,
    env_name_starts_with,
    exec,
    git_credentials_dir,
    hide_process_memory,
    home_dir,
    host_name,
    is_own_folder,
    is_private_owner_file,
    is_real_dir,
    is_same_folder,
    lean_claude_allow_rule,
    lean_claude_deny_rule,
    login_shell,
    normal_path,
    no_git_hooks,
    npm_script_in,
    own_file_name,
    open_files,
    own_env,
    path_aliases,
    private_files_dir,
    process_cpu_seconds,
    program_in,
    raise_open_files,
    resident_bytes,
    same_env_name,
    shell_path,
    write_git_hook,
    write_private_file,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use uuid::Uuid;

    #[cfg(windows)]
    #[test]
    fn the_git_hooks_folder_is_empty_and_ours_or_can_never_exist() {
        let temp = std::env::temp_dir().join(format!("loka-hooks-{}", Uuid::new_v4().simple()));
        let folder = temp.join("loka-private").join("no-git-hooks");
        for _ in 0..2 {
            assert_eq!(windows::no_git_hooks_in(temp.clone()), folder.to_str().unwrap());
            assert!(is_own_folder(&folder));
        }
        std::fs::write(folder.join("post-checkout"), "#!/bin/sh").unwrap();
        let elsewhere = windows::no_git_hooks_in(temp.clone());
        assert_ne!(elsewhere, folder.to_str().unwrap(), "a planted hook is never used");
        assert!(std::fs::create_dir_all(&elsewhere).is_err(), "nobody can make {elsewhere}");
        std::fs::remove_dir_all(&folder).unwrap();
        std::fs::create_dir(temp.join("empty")).unwrap();
        let made = std::process::Command::new("cmd").args(["/d", "/c", "mklink", "/J"]).arg(&folder).arg(temp.join("empty")).output().unwrap();
        assert!(made.status.success());
        assert_eq!(windows::no_git_hooks_in(temp.clone()), elsewhere, "a link is never followed");
        std::fs::remove_dir(&folder).unwrap();
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_file_keeps_the_name_it_was_given() {
        for name in ["review", "Review", "fix: why?", "con", "ends.", "日本"] {
            assert_eq!(own_file_name(name), name);
        }
    }

    #[cfg(windows)]
    #[test]
    fn every_name_gets_a_file_of_its_own_that_windows_can_make() {
        for name in ["review", "a b", "eval-hillclimb", "v1.2_x", "console", "com10"] {
            assert_eq!(own_file_name(name), name);
        }
        let folder = std::env::temp_dir().join(format!("loka-names-{}", Uuid::new_v4().simple()));
        std::fs::create_dir(&folder).unwrap();
        let mut names: Vec<String> = ["up", "Up", "UP", "a:b", "a?b", "a<b", "a>b", "a*b", "a|b", "a\"b", "a\tb", "a/b", "a\\b", "a_b", "con", "CON", "nul.x", "com1", "aux ", "aux", "end.", "end", "end ", "ß", "SS", "ss", "日本", "", ".", ".."].map(String::from).to_vec();
        names.push("é".repeat(60));
        for name in &names {
            let mut file = std::fs::File::create_new(folder.join(own_file_name(name))).unwrap_or_else(|error| panic!("{name:?}: {error}"));
            std::io::Write::write_all(&mut file, name.as_bytes()).unwrap();
        }
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), names.len());
        for name in &names {
            assert_eq!(std::fs::read_to_string(folder.join(own_file_name(name))).unwrap(), *name);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn git_finds_no_hooks_in_the_null_device() {
        assert_eq!(no_git_hooks(), "/dev/null");
    }

    #[cfg(unix)]
    #[test]
    fn a_program_is_its_name_in_any_folder() {
        assert_eq!(program_in(Path::new("/usr/bin"), "claude"), Some("/usr/bin/claude".into()));
        assert_eq!(program_in(Path::new("bin"), "claude"), Some("bin/claude".into()));
        assert_eq!(npm_script_in(Path::new("/usr/bin"), "claude"), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_program_is_an_exe_in_a_full_path() {
        let bin = Path::new(r"C:\Tools\bin");
        assert_eq!(program_in(bin, "claude"), Some(bin.join("claude.exe")));
        assert_eq!(program_in(bin, "gpg.EXE"), Some(bin.join("gpg.EXE")));
        assert_eq!(program_in(bin, "node.js"), Some(bin.join("node.js.exe")));
        assert_eq!(npm_script_in(bin, "claude"), Some(bin.join("claude.cmd")));
        for unsafe_dir in ["", ".", "bin", r".\bin", r"\bin", "C:bin", "C:"] {
            assert_eq!(program_in(Path::new(unsafe_dir), "claude"), None, "{unsafe_dir}");
            assert_eq!(npm_script_in(Path::new(unsafe_dir), "claude"), None, "{unsafe_dir}");
        }
        assert_eq!(program_in(bin, "C:claude"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_normal_path_is_the_path_itself() {
        for path in ["/usr/bin", "bin", "", "/a/b. ", r"\\?\C:\Users"] {
            assert_eq!(normal_path(path.into()), Path::new(path));
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_normal_path_is_short_only_when_it_leads_to_the_same_folder() {
        let base = std::env::temp_dir().join(format!("loka-normal-{}", Uuid::new_v4().simple()));
        std::fs::create_dir(&base).unwrap();
        let long = std::fs::canonicalize(&base).unwrap();
        assert!(long.to_string_lossy().starts_with(r"\\?\"), "{}", long.display());
        let plain = |path: &Path| std::path::PathBuf::from(path.to_string_lossy().trim_start_matches(r"\\?\"));
        let make = |name: &str| {
            let dir = long.join(name);
            std::fs::create_dir(&dir).unwrap();
            dir
        };

        for name in ["my folder", "Größe 日本", "console", "dot"] {
            let dir = make(name);
            assert_eq!(normal_path(dir.clone()).as_os_str(), plain(&dir).as_os_str(), "{name}");
        }
        assert_eq!(normal_path(plain(&long)).as_os_str(), plain(&long).as_os_str());
        let file = long.join("a file.txt");
        std::fs::write(&file, "").unwrap();
        assert_eq!(normal_path(file.clone()).as_os_str(), plain(&file).as_os_str());

        for name in ["dot.", "dot ", "alone.", "nul", "AUX", "com1.txt"] {
            let dir = make(name);
            assert_eq!(normal_path(dir.clone()).as_os_str(), dir.as_os_str(), "{name}");
            let inside = dir.join("inside");
            std::fs::create_dir(&inside).unwrap();
            assert_eq!(normal_path(inside.clone()).as_os_str(), inside.as_os_str(), "{name}");
        }
        let units = |path: &Path| std::os::windows::ffi::OsStrExt::encode_wide(path.as_os_str()).count();
        let mut deep = long.clone();
        while units(&deep) < 200 {
            deep.push("d".repeat(20));
        }
        let fill = |length: usize| deep.join("e".repeat(length - units(&plain(&deep)) - 1));
        let (fits, too_long) = (fill(258), fill(259));
        std::fs::create_dir_all(&fits).unwrap();
        std::fs::create_dir_all(&too_long).unwrap();
        assert_eq!(units(&normal_path(fits.clone())), 258);
        assert_eq!(normal_path(too_long.clone()).as_os_str(), too_long.as_os_str());

        for elsewhere in [long.join("missing"), r"\\?\UNC\server\share\folder".into(), r"\\.\pipe\loka".into(), "folder".into()] {
            assert_eq!(normal_path(elsewhere.clone()).as_os_str(), elsewhere.as_os_str());
        }
        let share = std::path::PathBuf::from(long.to_string_lossy().replacen(r"\\?\", r"\\?\UNC\localhost\", 1).replacen(':', "$", 1));
        if share.is_dir() {
            assert_eq!(normal_path(share.clone()).as_os_str(), share.as_os_str());
        } else {
            eprintln!("skipped: {} cannot be opened", share.display());
        }
        std::fs::remove_dir_all(&long).unwrap();
    }

    #[test]
    fn disk_bytes_counts_what_a_file_holds() {
        let dir = std::env::temp_dir().join(format!("loka-bytes-{}", Uuid::new_v4().simple()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("big.bin"), vec![1u8; 2_000_000]).unwrap();
        std::fs::write(dir.join("empty"), b"").unwrap();
        let bytes = |path: &Path| disk_bytes(&std::fs::symlink_metadata(path).unwrap());
        let (big, empty, folder) = (bytes(&dir.join("big.bin")), bytes(&dir.join("empty")), bytes(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!((2_000_000..2_200_000).contains(&big), "{big}");
        assert_eq!(empty, 0);
        assert!(folder < 200_000, "{folder}");
    }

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
            for target in [&path, &unicode_path] {
                let sddl = windows::file_dacl_sddl(target).unwrap();
                assert!(
                    windows::is_exact_private_dacl_sddl(&sddl).unwrap(),
                    "unexpected private file SDDL for {}: {sddl}",
                    target.display()
                );
            }
            let entries: Vec<_> = std::fs::read_dir(path.parent().unwrap())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            assert_eq!(entries, vec![std::ffi::OsString::from("secret.key")]);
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
    #[ignore]
    fn home_child() {
        println!("home={:?} ok={}", home_dir(), check_home().is_ok());
    }

    fn home_seen_with(vars: &[(&str, Option<&str>)]) -> String {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", "platform::tests::home_child", "--ignored", "--nocapture"]);
        for (name, value) in vars {
            match value {
                Some(value) => child.env(name, value),
                None => child.env_remove(name),
            };
        }
        let output = child.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        let line = text.lines().find_map(|line| line.split_once("home=")).expect("the child prints its home");
        line.1.to_string()
    }

    #[cfg(unix)]
    #[test]
    fn home_dir_is_exactly_the_home_variable() {
        assert_eq!(HOME_VAR, "HOME");
        for value in ["/home/someone", "relative", ""] {
            assert_eq!(home_seen_with(&[("HOME", Some(value))]), format!("Some({value:?}) ok=true"));
        }
        assert_eq!(home_seen_with(&[("HOME", None), ("USERPROFILE", Some("/elsewhere"))]), "None ok=true");
    }

    #[cfg(windows)]
    #[test]
    fn home_dir_is_the_windows_user_folder_and_never_home() {
        assert_eq!(HOME_VAR, "USERPROFILE");
        let chosen = r"C:\Users\Someone Else";
        let expected = format!("Some({chosen:?}) ok=true");
        assert_eq!(home_seen_with(&[("USERPROFILE", Some(chosen)), ("HOME", None)]), expected);
        for home in [r"D:\git-home", "/c/Users/git", ""] {
            assert_eq!(home_seen_with(&[("USERPROFILE", Some(chosen)), ("HOME", Some(home))]), expected);
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_missing_user_folder_variable_falls_back_to_the_profile_and_a_bad_one_is_an_error() {
        let wrong_home = ("HOME", Some(r"D:\git-home"));
        let profile = home_seen_with(&[("USERPROFILE", None), wrong_home]);
        assert!(profile.ends_with("ok=true") && profile.contains(r":\\") && !profile.contains("git-home"), "{profile}");
        assert_eq!(home_seen_with(&[("USERPROFILE", Some("")), wrong_home]), profile);
        assert_eq!(home_seen_with(&[("USERPROFILE", Some("not-a-full-path")), wrong_home]), "None ok=false");
    }

    #[test]
    fn names_and_socket_paths_follow_the_rules_of_the_system() {
        assert!(same_env_name("PATH", "PATH") && env_name_starts_with("LC_ALL", "LC_"));
        assert!(!same_env_name("PATH", "PATHEXT") && !env_name_starts_with("LC", "LC_"));
        assert_eq!(same_env_name("Path", "PATH"), cfg!(windows));
        assert_eq!(env_name_starts_with("lc_all", "LC_"), cfg!(windows));
        assert!(!env_name_starts_with("\u{e9}\u{e9}", "LC_"));
        assert_eq!(HOST_ENV.is_empty(), cfg!(unix));
        assert_eq!(SHORT_SOCKET_PATHS, cfg!(unix));
    }

    #[cfg(windows)]
    fn clean_command(program: &Path, path: &std::ffi::OsStr) -> std::process::Command {
        let mut command = std::process::Command::new(program);
        command.env_clear().env("PATH", path);
        for (name, value) in std::env::vars_os() {
            if name.to_str().is_some_and(|name| HOST_ENV.iter().any(|known| same_env_name(known, name))) {
                command.env(name, value);
            }
        }
        command
    }

    #[cfg(windows)]
    #[test]
    fn programs_start_with_only_the_path_and_the_host_variables() {
        let path = std::env::var_os("PATH").unwrap();
        let find = |name: &str| std::env::split_paths(&path).map(|dir| dir.join(name)).find(|program| program.is_file());
        let run = |name: &str, args: &[&str]| {
            let Some(program) = find(name) else {
                eprintln!("skipped: {name} is not installed");
                return None;
            };
            let output = clean_command(&program, &path).args(args).output().unwrap();
            assert!(output.status.success(), "{name}: {output:?}");
            Some(String::from_utf8_lossy(&output.stdout).into_owned())
        };
        let listed = run("cmd.exe", &["/d", "/c", "set"]).expect("cmd.exe is part of Windows").to_ascii_uppercase();
        let needed = [
            "SystemRoot",
            "windir",
            "SystemDrive",
            "COMSPEC",
            "PATHEXT",
            "USERPROFILE",
            "HOMEDRIVE",
            "HOMEPATH",
            "USERNAME",
            "APPDATA",
            "LOCALAPPDATA",
            "ProgramData",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "ProgramW6432",
            "NUMBER_OF_PROCESSORS",
            "PROCESSOR_ARCHITECTURE",
            "TEMP",
            "TMP",
        ];
        assert_eq!(HOST_ENV, needed);
        for name in needed.iter().filter(|name| std::env::var_os(name).is_some()) {
            assert!(listed.lines().any(|line| line.starts_with(&format!("{}=", name.to_ascii_uppercase()))), "{name} is missing");
        }
        if let Some(version) = run("git.exe", &["--version"]) {
            assert!(version.starts_with("git version"), "{version}");
        }
        let script = "console.log(require('os').homedir() + '|' + require('os').tmpdir() + '|' + require('crypto').randomBytes(4).length)";
        if let Some(seen) = run("node.exe", &["-e", script]) {
            let home = home_dir().unwrap().into_string().unwrap();
            assert!(seen.starts_with(&format!("{home}|")) && seen.trim_end().ends_with("|4"), "{seen}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn unix_paths_have_no_other_form() {
        assert!(path_aliases(&std::env::temp_dir()).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_is_known_by_its_long_short_and_git_bash_forms() {
        let base = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("loka alias {}", Uuid::new_v4().simple()));
        let dir = base.join("Someone Else With Spaces");
        std::fs::create_dir_all(&dir).unwrap();
        let long = dir.to_str().unwrap().strip_prefix(r"\\?\").unwrap().to_string();
        let bash = |path: &str| format!("/{}{}", path[..1].to_lowercase(), path[2..].replace('\\', "/"));
        let has = |forms: &[std::path::PathBuf], wanted: &str| forms.iter().any(|form| form.to_str() == Some(wanted));

        let forms = path_aliases(&dir);
        assert!(has(&forms, &long) && has(&forms, &bash(&long)), "{forms:?}");
        assert!(!has(&forms, dir.to_str().unwrap()), "the given form is not repeated: {forms:?}");
        for form in &forms {
            let text = form.to_str().unwrap();
            let native = match (text.strip_prefix("/tmp/"), text.strip_prefix('/')) {
                (Some(rest), _) => format!(r"{}\{rest}", std::env::temp_dir().display()),
                (_, Some(rest)) => format!("{}:{}", &rest[..1], &rest[1..]),
                _ => text.to_string(),
            };
            assert_eq!(std::fs::canonicalize(&native).unwrap(), dir, "{text} names another folder");
        }

        let missing = path_aliases(&dir.join("not there yet.sock"));
        assert!(has(&missing, &format!(r"{long}\not there yet.sock")), "{missing:?}");

        let asked = std::process::Command::new("cmd").args(["/d", "/c", "for", "%I", "in", "(.)", "do", "@echo", "%~sI"]).current_dir(&long).output().unwrap();
        assert!(asked.status.success(), "{asked:?}");
        let short = String::from_utf8(asked.stdout).unwrap().trim().to_string();
        match Some(short.as_str()).filter(|short| !short.contains(' ')) {
            Some(short) => {
                assert!(short.contains('~') && has(&forms, short), "{short}: {forms:?}");
                assert!(has(&forms, &bash(short)), "{forms:?}");
                assert!(has(&missing, &format!(r"{short}\not there yet.sock")), "{missing:?}");
                let back = path_aliases(Path::new(short));
                assert!(has(&back, &bash(short)), "{back:?}");
                let deleted = path_aliases(&Path::new(short).join("deleted"));
                let long = format!(r"{long}\deleted");
                assert!(has(&deleted, &long) && has(&deleted, &bash(&long)), "{deleted:?}");
            }
            None => eprintln!("skipped: this drive makes no 8.3 names"),
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn existing_folder_includes_short_parent_with_long_name_and_git_bash_form() {
        let base = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("loka short parent {}", Uuid::new_v4().simple()));
        let parent = base.join("Long Temp Parent With Spaces");
        let leaf = format!("loka-q-{}", &Uuid::new_v4().simple().to_string()[..12]);
        let child = parent.join(&leaf);
        std::fs::create_dir_all(&child).unwrap();
        let long_parent = parent.to_str().unwrap().strip_prefix(r"\\?\").unwrap().to_string();
        let asked = std::process::Command::new("cmd")
            .args(["/d", "/c", "for", "%I", "in", "(.)", "do", "@echo", "%~sI"])
            .current_dir(&long_parent)
            .output()
            .unwrap();
        assert!(asked.status.success(), "{asked:?}");
        let short_parent = String::from_utf8(asked.stdout).unwrap().trim().to_string();
        if short_parent.contains(' ') || !short_parent.contains('~') {
            eprintln!("skipped: this drive makes no 8.3 names");
            std::fs::remove_dir_all(&base).unwrap();
            return;
        }
        let mixed = format!(r"{short_parent}\{leaf}");
        let mixed_bash = format!("/{}{}", mixed[..1].to_lowercase(), mixed[2..].replace('\\', "/"));
        let long_child = std::path::PathBuf::from(format!(r"{long_parent}\{leaf}"));
        let forms = path_aliases(&long_child);
        let has = |wanted: &str| forms.iter().any(|form| form.to_str() == Some(wanted));
        assert!(has(&mixed), "missing short-parent long-leaf form {mixed} in {forms:?}");
        assert!(has(&mixed_bash), "missing Git Bash short-parent long-leaf form {mixed_bash} in {forms:?}");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(windows)]
    #[test]
    #[ignore]
    fn alias_child() {
        for form in path_aliases(Path::new(&std::env::var_os("LOKA_ALIAS_OF").unwrap())) {
            println!("form={}", form.display());
        }
    }

    #[cfg(windows)]
    fn aliases_seen_with_temp(dir: &Path, temp: &Path) -> Vec<String> {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", "platform::tests::alias_child", "--ignored", "--nocapture"]).env("LOKA_ALIAS_OF", dir);
        for name in ["TEMP", "TMP", "TMPDIR"] {
            child.env(name, temp);
        }
        let output = child.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().lines().filter_map(|line| Some(line.split_once("form=")?.1.to_string())).collect()
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_in_the_temp_folder_is_known_by_the_tmp_form_of_git_bash() {
        let id = Uuid::new_v4().simple().to_string();
        let usual = Path::new(&std::env::var_os("LOCALAPPDATA").unwrap()).join("Temp");
        let quest = usual.join(format!("loka-q-{}", &id[..12]));
        let chosen = usual.join(format!("loka chosen temp {id}"));
        let inside = chosen.join("Some Quest").join("sub");
        std::fs::create_dir(&quest).unwrap();
        std::fs::create_dir_all(&inside).unwrap();
        let has = |forms: &[String], wanted: &str| forms.iter().any(|form| form == wanted);

        let in_the_quest = aliases_seen_with_temp(&quest, &quest);
        assert!(has(&in_the_quest, &format!("/tmp/loka-q-{}", &id[..12])), "a quest has itself as its temp folder: {in_the_quest:?}");
        assert!(!has(&in_the_quest, "/tmp"), "{in_the_quest:?}");

        let shouted = std::path::PathBuf::from(chosen.to_str().unwrap().to_uppercase());
        let short_form = |dir: &Path| path_aliases(dir).into_iter().find(|form| form.to_str().unwrap().contains(":\\") && !form.to_str().unwrap().contains(' '));
        let short = short_form(&chosen);
        if let Some(inside) = short_form(&inside) {
            let forms = aliases_seen_with_temp(&inside, &chosen);
            assert!(has(&forms, "/tmp/Some Quest/sub"), "{}: {forms:?}", inside.display());
        }
        if short.is_none() {
            eprintln!("skipped the short form: this drive makes no 8.3 names");
        }
        for temp in [chosen.clone(), shouted].into_iter().chain(short) {
            let forms = aliases_seen_with_temp(&inside, &temp);
            assert!(has(&forms, "/tmp/Some Quest/sub"), "{}: {forms:?}", temp.display());
            let above = aliases_seen_with_temp(&usual, &temp);
            assert!(above.iter().all(|form| !form.starts_with("/tmp")), "{}: {above:?}", temp.display());
        }
        std::fs::remove_dir(&quest).unwrap();
        std::fs::remove_dir_all(&chosen).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn network_and_odd_paths_have_the_right_forms() {
        let forms = |path: &str| path_aliases(Path::new(path)).into_iter().map(|form| form.into_os_string().into_string().unwrap()).collect::<Vec<_>>();
        assert_eq!(forms(r"\\?\Q:\no such place\x"), [r"Q:\no such place\x", "/q/no such place/x"]);
        assert_eq!(forms(r"\\?\UNC\loka-no-host.invalid\share\x"), [r"\\loka-no-host.invalid\share\x", "//loka-no-host.invalid/share/x"]);
        for odd in ["", "relative", r"\no-drive", r"C:no-root", r"\\?\Volume{00000000-0000-0000-0000-000000000000}\x"] {
            assert_eq!(forms(odd), Vec::<String>::new(), "{odd}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn unix_callers_make_their_private_folders_themselves() {
        let dir = std::env::temp_dir().join(format!("loka-acl-none-{}", Uuid::new_v4().simple()));
        create_dir_with_private_acl(&dir).unwrap();
        assert!(!dir.exists());
    }

    #[cfg(windows)]
    fn only_we_and_the_system_have_access(path: &Path) -> bool {
        let sddl = windows::file_dacl_sddl(path).unwrap();
        let us = windows::current_user_sid().unwrap();
        let holders: Vec<&str> = sddl.split('(').skip(1).map(|rule| rule.trim_end_matches(')').rsplit(';').next().unwrap()).collect();
        let full = sddl.split('(').skip(1).all(|rule| rule.starts_with("A;") && rule.contains(";FA;"));
        let ours = holders.contains(&us.as_str()) || (us.ends_with("-500") && holders.contains(&"LA"));
        full && holders.len() == 2 && ours && holders.contains(&"SY")
    }

    #[cfg(windows)]
    #[test]
    fn a_private_folder_and_everything_in_it_belong_to_us_and_the_system_only() {
        let base = std::env::temp_dir().join(format!("loka private {}", Uuid::new_v4().simple()));
        let dir = base.join("made on the way").join("leases");
        create_dir_with_private_acl(&dir).unwrap();
        assert!(only_we_and_the_system_have_access(&dir), "{}", windows::file_dacl_sddl(&dir).unwrap());
        assert!(windows::file_dacl_sddl(&dir).unwrap().starts_with("D:P"), "nothing is taken over from the parent folder");
        std::fs::create_dir(dir.join("sub")).unwrap();
        for file in [dir.join("mcp.json"), dir.join("sub").join("credentials")] {
            std::fs::write(&file, "secret").unwrap();
            assert!(only_we_and_the_system_have_access(&file), "{}", windows::file_dacl_sddl(&file).unwrap());
        }
        create_dir_with_private_acl(&dir).unwrap();
        assert_eq!(std::fs::read(dir.join("mcp.json")).unwrap(), b"secret");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn our_own_open_folder_is_closed_with_the_files_already_in_it() {
        let dir = std::env::temp_dir().join(format!("loka-open-{}", Uuid::new_v4().simple()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("old"), "secret").unwrap();
        let us = format!("*{}", windows::current_user_sid().unwrap());
        let owned = std::process::Command::new("icacls").arg(&dir).args(["/setowner", &us]).output().unwrap();
        assert!(owned.status.success(), "{owned:?}");
        let everyone = std::process::Command::new("icacls").arg(&dir).args(["/grant", "*S-1-1-0:(OI)(CI)F"]).output().unwrap();
        assert!(everyone.status.success(), "{everyone:?}");
        assert!(!only_we_and_the_system_have_access(&dir) && !only_we_and_the_system_have_access(&dir.join("old")));
        create_dir_with_private_acl(&dir).unwrap();
        for path in [dir.clone(), dir.join("old")] {
            assert!(only_we_and_the_system_have_access(&path), "{}", windows::file_dacl_sddl(&path).unwrap());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_or_a_file_never_becomes_a_private_folder() {
        let base = std::env::temp_dir().join(format!("loka-planted-{}", Uuid::new_v4().simple()));
        let elsewhere = base.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let before = windows::file_dacl_sddl(&elsewhere).unwrap();
        let junction = base.join("junction");
        let made = std::process::Command::new("cmd").args(["/d", "/c", "mklink", "/J"]).arg(&junction).arg(&elsewhere).output().unwrap();
        assert!(made.status.success(), "{made:?}");
        let file = base.join("file");
        std::fs::write(&file, "x").unwrap();
        for planted in [&junction, &file] {
            let error = create_dir_with_private_acl(planted).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied, "{}: {error}", planted.display());
        }
        assert_eq!(windows::file_dacl_sddl(&elsewhere).unwrap(), before, "the folder behind the junction is untouched");
        for invalid in [Path::new(""), Path::new(r"C:\"), Path::new("..")] {
            assert_eq!(create_dir_with_private_acl(invalid).unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        }
        std::fs::remove_dir(&junction).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn only_a_real_folder_of_this_user_is_ours() {
        let us = windows::current_user_sid().unwrap();
        assert!(windows::is_our_folder(true, false, &us, &us));
        assert!(!windows::is_our_folder(true, false, "S-1-5-32-544", &us));
        assert!(!windows::is_our_folder(true, true, &us, &us));
        assert!(!windows::is_our_folder(false, false, &us, &us));
        let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        assert_eq!(create_dir_with_private_acl(&system).unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn secret_files_get_a_private_folder_only_on_windows() {
        let shared = std::env::temp_dir().join(format!("loka-shared-{}", Uuid::new_v4().simple()));
        std::fs::create_dir(&shared).unwrap();
        let dir = private_files_dir(shared.clone()).unwrap();
        #[cfg(unix)]
        assert_eq!(dir, shared);
        #[cfg(windows)]
        {
            assert_eq!(dir.parent(), Some(shared.as_path()));
            assert!(only_we_and_the_system_have_access(&dir));
            assert_eq!(private_files_dir(shared.clone()).unwrap(), dir, "the same folder is used again");
        }
        std::fs::remove_dir_all(&shared).unwrap();
    }

    #[test]
    fn a_childs_home_counts_only_as_a_full_path_on_windows() {
        for relative in ["", "somewhere", r"\no-drive"] {
            assert_eq!(child_home(relative.into()).is_some(), cfg!(unix), "{relative}");
        }
        let full = std::env::temp_dir();
        assert_eq!(child_home(full.clone().into_os_string()), Some(full));
        assert_eq!(own_env(HOME_VAR).map(std::ffi::OsString::from), home_dir());
        assert_eq!(own_env("LOKA_NOT_SET_ANYWHERE"), None);
    }

    #[test]
    fn a_folder_we_made_is_our_own_and_a_file_or_a_missing_one_is_not() {
        let base = std::env::temp_dir().join(format!("loka-own-{}", Uuid::new_v4().simple()));
        std::fs::create_dir(&base).unwrap();
        std::fs::write(base.join("file"), "x").unwrap();
        assert!(is_own_folder(&base));
        assert!(!is_own_folder(&base.join("file")));
        assert!(!is_own_folder(&base.join("missing")));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_or_a_folder_of_another_owner_is_not_our_own() {
        let base = std::env::temp_dir().join(format!("loka-own-{}", Uuid::new_v4().simple()));
        let elsewhere = base.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let junction = base.join("junction");
        let made = std::process::Command::new("cmd").args(["/d", "/c", "mklink", "/J"]).arg(&junction).arg(&elsewhere).output().unwrap();
        assert!(made.status.success(), "{made:?}");
        assert!(is_own_folder(&elsewhere) && !is_own_folder(&junction));
        std::fs::remove_dir(&junction).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
        assert!(!is_own_folder(&std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32")));

        let (us, administrators) = (windows::current_user_sid().unwrap(), "S-1-5-32-544");
        assert!(windows::is_our_owner(&us, &us, false));
        assert!(windows::is_our_owner(administrators, &us, true));
        assert!(!windows::is_our_owner(administrators, &us, false), "another administrator could have made it");
        assert!(!windows::is_our_owner("S-1-5-18", &us, true));
    }

    #[cfg(windows)]
    #[test]
    fn two_names_of_one_file_are_the_same_file_and_a_copy_is_not() {
        let base = std::env::temp_dir().join(format!("loka-same-{}", Uuid::new_v4().simple()));
        std::fs::create_dir(&base).unwrap();
        let (file, link, copy) = (base.join("file"), base.join("link"), base.join("copy"));
        std::fs::write(&file, "text").unwrap();
        std::fs::hard_link(&file, &link).unwrap();
        std::fs::copy(&file, &copy).unwrap();
        assert!(is_same_file(&file, &link).unwrap());
        assert!(!is_same_file(&file, &copy).unwrap());
        assert!(is_same_file(&file, &base.join("missing")).is_err());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_is_known_by_its_exact_path() {
        assert!(is_same_folder(Path::new("/not/there"), Path::new("/not/there")));
        assert!(!is_same_folder(Path::new("/tmp"), Path::new("/TMP")));
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_is_known_by_every_form_of_its_path_but_never_by_a_guess() {
        let base = std::env::temp_dir().join(format!("loka same folder {}", Uuid::new_v4().simple()));
        let (folder, neighbour) = (base.join("Runner"), base.join("Runner 2"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir(&neighbour).unwrap();
        let text = folder.to_str().unwrap();
        let mut forms: Vec<std::path::PathBuf> = [text.to_uppercase(), text.to_lowercase(), text.replace('\\', "/"), format!("{text}\\")].into_iter().map(Into::into).collect();
        forms.push(std::fs::canonicalize(&folder).unwrap());
        forms.extend(path_aliases(&folder).into_iter().filter(|form| form.has_root() && form.is_absolute()));
        assert!(forms.iter().any(|form| form.to_str().unwrap().starts_with(r"\\?\")));
        for form in &forms {
            assert!(is_same_folder(form, &folder) && is_same_folder(&folder, form), "{}", form.display());
            assert!(!is_same_folder(form, &neighbour), "{}", form.display());
        }
        let beside = std::env::current_dir().unwrap();
        let name = beside.file_name().unwrap();
        for unknown in [Path::new(""), Path::new("."), Path::new(name), Path::new(r"\elsewhere\runner"), &base.join("missing"), Path::new(r"\\loka-no-host.invalid\share")] {
            assert!(!is_same_folder(unknown, &folder) && !is_same_folder(unknown, &beside) && !is_same_folder(unknown, unknown), "{}", unknown.display());
        }
        std::fs::remove_dir_all(&base).unwrap();
        assert!(!is_same_folder(&folder, &folder), "a folder that is gone cannot be checked");
    }

    #[test]
    fn a_private_owner_file_is_only_accepted_where_it_can_be_checked() {
        let path = std::env::temp_dir().join(format!("loka-owner-file-{}", Uuid::new_v4().simple()));
        write_private_file(&path, b"secret").unwrap();
        assert_eq!(is_private_owner_file(&std::fs::symlink_metadata(&path).unwrap()), cfg!(unix));
        std::fs::remove_file(&path).unwrap();
        assert!(!is_private_owner_file(&std::fs::symlink_metadata(std::env::temp_dir()).unwrap()));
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

    #[cfg(windows)]
    #[test]
    fn write_private_file_replaces_existing_weak_acl_atomically() {
        let dir = std::env::temp_dir().join(format!("loka-acl-replace-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("secret.key");
        std::fs::write(&path, b"old-weak-payload").unwrap();

        let before_sddl = windows::file_dacl_sddl(&path).unwrap();
        assert!(
            !windows::is_exact_private_dacl_sddl(&before_sddl).unwrap(),
            "expected inherited default SDDL before overwrite: {before_sddl}"
        );

        write_private_file(&path, b"new-private-payload").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new-private-payload");

        let after_sddl = windows::file_dacl_sddl(&path).unwrap();
        assert!(
            windows::is_exact_private_dacl_sddl(&after_sddl).unwrap(),
            "unexpected SDDL after overwrite: {after_sddl}"
        );

        let entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from("secret.key")]);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn write_private_file_rejects_existing_directory_and_invalid_targets_without_leaking_temp_files() {
        let dir = std::env::temp_dir().join(format!("loka-acl-err-{}", Uuid::new_v4().simple()));
        let existing_subdir = dir.join("target-dir");
        std::fs::create_dir_all(&existing_subdir).unwrap();

        let err = write_private_file(&existing_subdir, b"cannot-overwrite-dir").unwrap_err();
        assert_ne!(err.kind(), std::io::ErrorKind::InvalidInput);

        let entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from("target-dir")]);

        for invalid in [Path::new(""), Path::new(r"C:\"), Path::new("."), Path::new("..")] {
            let err = write_private_file(invalid, b"nope").unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        }

        let readonly_file = dir.join("readonly.key");
        std::fs::write(&readonly_file, b"keep-readonly").unwrap();
        let mut perms = std::fs::metadata(&readonly_file).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&readonly_file, perms).unwrap();
        let ro_err = write_private_file(&readonly_file, b"overwrite-attempt").unwrap_err();
        assert_eq!(ro_err.kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(std::fs::read(&readonly_file).unwrap(), b"keep-readonly");
        let mut writable = std::fs::metadata(&readonly_file).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        writable.set_readonly(false);
        std::fs::set_permissions(&readonly_file, writable).unwrap();

        let entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries.len(), 2);
        assert!(entries.contains(&std::ffi::OsString::from("target-dir")));
        assert!(entries.contains(&std::ffi::OsString::from("readonly.key")));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn write_private_file_handles_paths_longer_than_260_chars() {
        let base = std::env::temp_dir().join(format!("loka-long-priv-{}", Uuid::new_v4().simple()));
        let mut long_dir = base.clone();
        while long_dir.as_os_str().len() <= 270 {
            long_dir.push("segment_1234567890_abcdefghij");
        }
        let verbatim_dir = std::path::PathBuf::from(format!(r"\\?\{}", long_dir.display()));
        std::fs::create_dir_all(&verbatim_dir).unwrap();
        let path = long_dir.join("secret.key");
        assert!(path.as_os_str().len() > 260);

        write_private_file(&path, b"long-path-secret").unwrap();
        let verbatim_file = verbatim_dir.join("secret.key");
        assert_eq!(std::fs::read(&verbatim_file).unwrap(), b"long-path-secret");
        let sddl = windows::file_dacl_sddl(&verbatim_file).unwrap();
        assert!(
            windows::is_exact_private_dacl_sddl(&sddl).unwrap(),
            "unexpected SDDL for long path: {sddl}"
        );

        std::fs::remove_dir_all(&verbatim_dir).unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn write_private_file_overwrites_target_held_open_by_reader() {
        let dir = std::env::temp_dir().join(format!("loka-open-reader-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("secret.key");
        std::fs::write(&path, b"initial-open-payload").unwrap();

        let mut reader = std::fs::File::open(&path).unwrap();
        write_private_file(&path, b"replaced-while-open").unwrap();

        let mut old_bytes = Vec::new();
        std::io::Read::read_to_end(&mut reader, &mut old_bytes).unwrap();
        assert_eq!(old_bytes, b"initial-open-payload");
        drop(reader);

        assert_eq!(std::fs::read(&path).unwrap(), b"replaced-while-open");
        let sddl = windows::file_dacl_sddl(&path).unwrap();
        assert!(
            windows::is_exact_private_dacl_sddl(&sddl).unwrap(),
            "unexpected SDDL after open-reader overwrite: {sddl}"
        );

        let entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from("secret.key")]);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn write_private_file_handles_concurrent_writers_to_same_path() {
        let dir = std::env::temp_dir().join(format!("loka-concurrent-priv-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = std::sync::Arc::new(dir.join("secret.key"));

        let handles: Vec<_> = (0..8)
            .map(|thread_id| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for iter in 0..25 {
                        let payload = format!("writer-{thread_id:02}-iter-{iter:02}");
                        write_private_file(&path, payload.as_bytes()).unwrap();
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }

        let final_bytes = std::fs::read(&*path).unwrap();
        let final_text = String::from_utf8(final_bytes).unwrap();
        assert!(final_text.starts_with("writer-") && final_text.contains("-iter-"), "corrupt final content: {final_text}");
        let sddl = windows::file_dacl_sddl(&path).unwrap();
        assert!(
            windows::is_exact_private_dacl_sddl(&sddl).unwrap(),
            "unexpected SDDL after concurrent writes: {sddl}"
        );

        let entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from("secret.key")]);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn claude_rule_path_preserves_unix_paths_verbatim() {
        assert_eq!(claude_rule_path("/tmp/mcp.json").as_deref(), Some("//tmp/mcp.json"));
        assert_eq!(claude_rule_path("/tmp/mcp.json/").as_deref(), Some("//tmp/mcp.json"));
        assert_eq!(claude_rule_path("~/.aws").as_deref(), Some("~/.aws"));
        assert_eq!(claude_rule_path("relative/path").as_deref(), Some("relative/path"));
        assert_eq!(claude_rule_path("relative/path/").as_deref(), Some("relative/path"));
    }

    #[cfg(windows)]
    #[test]
    fn claude_rule_path_formats_windows_drive_paths_and_rejects_unrepresentable_ones() {
        assert_eq!(claude_rule_path(r"C:\dev\x").as_deref(), Some("//c/dev/x"));
        assert_eq!(claude_rule_path(r"c:\dev\x\").as_deref(), Some("//c/dev/x"));
        assert_eq!(claude_rule_path(r"D:\Users\Parth\Skill.md").as_deref(), Some("//d/Users/Parth/Skill.md"));
        assert_eq!(claude_rule_path("D:/Users/Parth/Skill.md").as_deref(), Some("//d/Users/Parth/Skill.md"));
        assert_eq!(claude_rule_path(r"\\?\C:\dev\x").as_deref(), Some("//c/dev/x"));
        assert_eq!(claude_rule_path(r"\\?\C:\dev\x\").as_deref(), Some("//c/dev/x"));
        assert_eq!(claude_rule_path(r"C:\").as_deref(), Some("//c"));
        assert_eq!(claude_rule_path(r"\\?\D:\").as_deref(), Some("//d"));
        assert_eq!(
            claude_rule_path(r"C:\dev\loka exp (1)\Café テスト\note.md").as_deref(),
            Some("//c/dev/loka exp (1)/Café テスト/note.md")
        );
        assert_eq!(
            claude_rule_path(r"C:\dev\loka [a]\app\[id]\secret.txt").as_deref(),
            Some(r"//c/dev/loka \[a\]/app/\[id\]/secret.txt")
        );
        assert_eq!(
            lean_claude_allow_rule(Path::new(r"C:\dev\loka [a]\skill.md")).as_deref(),
            Some(r"Read(//c/dev/loka \[a\]/skill.md)")
        );
        assert_eq!(
            lean_claude_deny_rule(Path::new(r"C:\dev\loka [a]\world")).unwrap().as_deref(),
            Some(r"Read(//c/dev/loka \[a\]/world/**)")
        );
        assert_eq!(claude_rule_path("~/.aws").as_deref(), Some("~/.aws"));
        assert_eq!(claude_rule_path("~/.aws/").as_deref(), Some("~/.aws"));
        assert_eq!(claude_rule_path("/tmp/mcp.json").as_deref(), Some("//tmp/mcp.json"));
        assert_eq!(claude_rule_path(r"\\server\share\dir"), None);
        assert_eq!(claude_rule_path(r"\\?\UNC\server\share\dir"), None);
        assert_eq!(claude_rule_path("//server/share/dir"), None);
        assert_eq!(claude_rule_path(r"relative\dir"), None);
        assert_eq!(claude_rule_path("C:relative"), None);
        assert_eq!(claude_rule_path(r"C:\dev\..\secret"), None);
        assert_eq!(claude_rule_path(""), None);
    }
}
