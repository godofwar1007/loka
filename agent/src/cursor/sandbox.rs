use serde_json::{json, Value};
use std::path::{Path, PathBuf};

use crate::claude::sandbox::Mode;

const HOME_TOOLCHAINS: &[&str] = &[
    ".gitconfig",
    ".config/git",
    ".gitignore_global",
    ".ssh/known_hosts",
    ".ssh/config",
    ".cargo/bin",
    ".cargo/env",
    ".rustup",
    ".nvm",
    ".volta",
    ".bun/bin",
    ".deno",
    ".pyenv",
    ".rbenv",
    ".local/bin",
    ".local/share/mise",
    ".asdf",
    ".sdkman",
    "go/bin",
];

pub(crate) struct RunTemp(pub PathBuf, bool);

impl Drop for RunTemp {
    fn drop(&mut self) {
        if !self.1 {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

pub(crate) fn run_temp(working_dir: &Path) -> std::io::Result<RunTemp> {
    if let Some(owned) = crate::cli::owned_temp_dir(working_dir) {
        return Ok(RunTemp(owned, true));
    }
    let dir = crate::cli::temp_dir().join(format!("loka-cursor-tmp-{}", uuid::Uuid::new_v4().simple()));
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(false);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(&dir)?;
    let dir = RunTemp(loka_shared::platform::normal_path(std::fs::canonicalize(&dir)?), false);
    crate::cli::give_to_job_user(&dir.0)?;
    Ok(dir)
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|home| !home.is_empty()).map(PathBuf::from)
}

fn existing(paths: impl IntoIterator<Item = PathBuf>) -> Vec<String> {
    let mut out: Vec<String> = paths.into_iter().filter(|p| p.exists()).map(|p| p.display().to_string()).collect();
    out.sort();
    out.dedup();
    out
}

const HIDDEN_HOME_ROOTS: &[&str] = &[
    ".aws",
    ".azure",
    ".claude",
    ".codex",
    ".config/gcloud",
    ".config/gh",
    ".cursor",
    ".kube",
    ".npmrc",
    ".omp",
    ".opencode",
    ".ssh",
    ".tsh",
];

fn is_hidden_home_path(home: &Path, candidate: &Path) -> bool {
    let real_home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    let real_candidate = candidate.canonicalize().unwrap_or_else(|_| candidate.to_path_buf());
    let hidden_roots = HIDDEN_HOME_ROOTS
        .iter()
        .copied()
        .chain(crate::claude::sandbox::HIDDEN_PATHS.iter().filter_map(|p| p.strip_prefix("~/")));
    for rel in hidden_roots {
        let raw_hidden = home.join(rel);
        let real_hidden = real_home.join(rel);
        if candidate.starts_with(&raw_hidden) || real_candidate.starts_with(&real_hidden) {
            return true;
        }
    }
    for private in crate::cli::runner_private_paths() {
        let real_private = private.canonicalize().unwrap_or_else(|_| private.clone());
        if candidate.starts_with(&private) || real_candidate.starts_with(&real_private) {
            return true;
        }
    }
    false
}

fn home_path_dirs(home: &Path, path_env: Option<&std::ffi::OsStr>) -> Vec<PathBuf> {
    let Some(path) = path_env else {
        return Vec::new();
    };
    let real_home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    std::env::split_paths(path)
        .filter(|dir| {
            let under_home = dir.starts_with(home) || dir.canonicalize().is_ok_and(|real| real.starts_with(&real_home));
            under_home && !is_hidden_home_path(home, dir)
        })
        .collect()
}

fn under_any_readonly(candidate: &Path, readonly: &[PathBuf]) -> bool {
    let real = candidate.canonicalize().unwrap_or_else(|_| candidate.to_path_buf());
    readonly.iter().any(|ro| {
        let real_ro = ro.canonicalize().unwrap_or_else(|_| ro.clone());
        candidate.starts_with(ro) || real.starts_with(&real_ro)
    })
}

pub(crate) struct PolicyInputs<'a> {
    pub readable: &'a [PathBuf],
    pub temp: Option<&'a Path>,
    pub extra_writable: &'a [PathBuf],
    pub extra_readonly: &'a [PathBuf],
    pub approved_domains: &'a [String],
}

#[cfg(test)]
pub(crate) fn policy(mode: Mode, working_dir: &Path, inputs: PolicyInputs<'_>) -> Option<Value> {
    policy_with_gates(mode, working_dir, inputs, crate::cli::gate_paths(), std::env::var_os("PATH").as_deref())
}

pub(crate) fn policy_for_run(
    mode: Mode,
    working_dir: &Path,
    inputs: PolicyInputs<'_>,
    granted: &std::collections::BTreeMap<String, String>,
) -> Option<Value> {
    policy_with_gates(mode, working_dir, inputs, crate::cli::gate_paths_for_run(granted), std::env::var_os("PATH").as_deref())
}
fn policy_with_gates(
    mode: Mode,
    working_dir: &Path,
    inputs: PolicyInputs<'_>,
    gates: crate::cli::GatePaths,
    path_env: Option<&std::ffi::OsStr>,
) -> Option<Value> {
    if mode == Mode::Off {
        return None;
    }
    let home = home();
    let readonly_dirs: Vec<PathBuf> = inputs.extra_readonly.iter().flat_map(|p| crate::cli::both_spellings(p)).collect();
    let mut read: Vec<PathBuf> = inputs
        .readable
        .iter()
        .flat_map(|p| crate::cli::both_spellings(p))
        .chain(readonly_dirs.iter().cloned())
        .collect();
    let gate_readonly: Vec<PathBuf> = gates.readable.iter().chain(&gates.sockets).cloned().collect();
    read.extend(gate_readonly.iter().cloned());
    let mut write: Vec<PathBuf> = inputs.temp.map(crate::cli::both_spellings).unwrap_or_default();
    write.extend(crate::cli::own_temp_dirs(working_dir));
    write.extend(inputs.extra_writable.iter().flat_map(|p| crate::cli::both_spellings(p)));
    if let Some(home) = &home {
        read.extend(HOME_TOOLCHAINS.iter().map(|rel| home.join(rel)));
        write.extend(crate::claude::sandbox::writable_in(home));
        read.extend(home_path_dirs(home, path_env));
    }
    write.extend(crate::claude::sandbox::git_write_roots(working_dir).into_iter().map(PathBuf::from));
    if let Some(home) = home.as_ref() {
        read.extend(crate::claude::sandbox::owner_ssh_readable(Some(home)));
        read.extend(crate::claude::sandbox::owner_developer_readable(Some(home)));
        read.extend(std::env::var_os("SSH_AUTH_SOCK").filter(|v| !v.is_empty()).map(PathBuf::from));
        write.extend(crate::claude::sandbox::OWNER_WRITABLE_HOME.iter().map(|rel| home.join(rel)));
    }
    if !readonly_dirs.is_empty() || !gate_readonly.is_empty() {
        write.retain(|path| !under_any_readonly(path, &readonly_dirs) && !under_any_readonly(path, &gate_readonly));
    }
    let owner_allow = || {
        let mut allow: Vec<String> = crate::claude::sandbox::GITHUB_HOSTS
            .iter()
            .chain(crate::claude::sandbox::PACKAGE_HOSTS.iter())
            .map(|h| (*h).to_string())
            .chain(inputs.approved_domains.iter().cloned())
            .collect();
        allow.sort();
        allow.dedup();
        allow
    };
    let network = if mode == Mode::Strict {
        json!({ "default": "deny", "allow": owner_allow() })
    } else {
        json!({ "default": "allow", "allow": owner_allow() })
    };
    Some(json!({
        "type": "workspace_readwrite",
        "readBoundary": "workspace",
        "additionalReadPaths": existing(read),
        "additionalReadwritePaths": existing(write),
        "networkPolicy": network,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_outside_a_quest_gets_its_own_folder_in_the_normal_form() {
        let temp = run_temp(Path::new("/somewhere/else")).unwrap();
        assert!(!temp.1 && temp.0.is_dir());
        assert_eq!(temp.0.as_os_str(), loka_shared::platform::normal_path(std::fs::canonicalize(&temp.0).unwrap()).as_os_str());
    }

    #[test]
    fn cursor_runs_keep_the_quest_or_session_folder_and_never_delete_it() {
        let quest = uuid::Uuid::new_v4();
        let owned = crate::cli::private_temp_root().join(crate::cli::quest_temp_name(quest));
        std::fs::create_dir_all(&owned).unwrap();
        let cwd = PathBuf::from(format!("/r/workspaces/tasks/{quest}/world"));
        let temp = run_temp(&cwd).unwrap();
        assert_eq!(temp.0, loka_shared::platform::normal_path(std::fs::canonicalize(&owned).unwrap()));
        let listed = policy(
            Mode::Auto,
            &cwd,
                        PolicyInputs { readable: &[], temp: Some(&temp.0), extra_writable: &[], extra_readonly: &[], approved_domains: &[] },
        )
        .unwrap();
        let writable: Vec<&str> = listed["additionalReadwritePaths"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(writable.contains(&temp.0.to_string_lossy().as_ref()), "{writable:?}");
        drop(temp);
        assert!(owned.is_dir());
        let _ = std::fs::remove_dir_all(&owned);

        let session = uuid::Uuid::new_v4();
        let owned = crate::cli::private_temp_root().join(crate::cli::session_temp_name(session));
        std::fs::create_dir_all(&owned).unwrap();
        let temp = crate::cli::SESSION_TEMP.sync_scope(session, || run_temp(Path::new("/Users/a/Projects/app"))).unwrap();
        assert_eq!(temp.0, loka_shared::platform::normal_path(std::fs::canonicalize(&owned).unwrap()));
        drop(temp);
        assert!(owned.is_dir());
        let _ = std::fs::remove_dir_all(&owned);
    }

    #[test]
    fn cursor_runs_with_no_owner_get_a_throwaway_folder() {
        let temp = run_temp(Path::new("/Users/a/Projects/app")).unwrap();
        let dir = temp.0.clone();
        assert!(dir.is_dir() && dir.to_string_lossy().contains("loka-cursor-tmp-"));
        drop(temp);
        assert!(!dir.exists());
    }

    #[cfg(unix)]
    #[test]
    fn cursor_reads_every_gate_in_both_spellings_and_never_writes_it() {
        let gates = crate::cli::gate_fixture::listening();
        let work = gates.base.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let listed = policy_with_gates(
            Mode::Auto,
            &work,
                        PolicyInputs { readable: &[], temp: None, extra_writable: &[], extra_readonly: &[], approved_domains: &[] },
            gates.paths.clone(),
            None,
        )
        .unwrap();
        let strings = |key: &str| -> Vec<PathBuf> { listed[key].as_array().unwrap().iter().filter_map(Value::as_str).map(PathBuf::from).collect() };
        let read = strings("additionalReadPaths");
        let write = strings("additionalReadwritePaths");
        for path in [&gates.socket, &gates.alias] {
            let spellings = crate::cli::both_spellings(path);
            if cfg!(target_os = "macos") {
                assert_eq!(spellings.len(), 2, "temp folders on a Mac have a /private spelling: {spellings:?}");
            }
            for spelling in spellings {
                assert!(read.contains(&spelling), "{} missing in {read:?}", spelling.display());
                assert!(!write.iter().any(|w| spelling.starts_with(w)), "{} must not be writable: {write:?}", spelling.display());
            }
        }
    }

    #[test]
    fn credentials_stay_outside_the_read_boundary() {
        let dir = std::env::temp_dir();
        let empty = || PolicyInputs { readable: &[], temp: None, extra_writable: &[], extra_readonly: &[], approved_domains: &[] };
        let auto = policy(Mode::Auto, &dir, empty()).unwrap();
        assert_eq!(auto["readBoundary"], "workspace");
        assert_eq!(auto["networkPolicy"]["default"], "allow");
        assert_eq!(policy(Mode::Strict, &dir, empty()).unwrap()["networkPolicy"]["default"], "deny");
        let listed: Vec<&str> = auto["additionalReadPaths"].as_array().unwrap().iter().chain(auto["additionalReadwritePaths"].as_array().unwrap()).filter_map(Value::as_str).collect();
        for secret in [".aws", ".codex", ".config/gh", ".kube", ".npmrc", ".cursor/agent-cli-state"] {
            assert!(!listed.iter().any(|path| path.contains(secret)), "{secret} must stay hidden: {listed:?}");
        }
        assert!(!listed.iter().any(|path| path.ends_with("/.ssh") || path.ends_with(".ssh/id_ed25519") || path.ends_with(".ssh/id_rsa")), "owners read only signing keys, config and known_hosts in ssh: {listed:?}");
        assert!(policy(Mode::Off, &dir, empty()).is_none());
    }

    #[test]
    fn inherited_path_with_codex_or_credential_dirs_stays_outside_the_read_boundary() {
        let base = std::env::temp_dir().join(format!("loka-cursor-path-{}", uuid::Uuid::new_v4().simple()));
        let home = base.join("home");
        let codex_bin = home.join(".codex").join("bin");
        let aws_bin = home.join(".aws").join("bin");
        let cursor_state = home.join(".cursor").join("agent-cli-state");
        let ok_bin = home.join(".local").join("bin");
        for dir in [&codex_bin, &aws_bin, &cursor_state, &ok_bin] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let joined = std::env::join_paths([&codex_bin, &aws_bin, &cursor_state, &ok_bin]).unwrap();
        let kept = home_path_dirs(&home, Some(joined.as_os_str()));
        assert!(kept.contains(&ok_bin), "normal user toolchain bin should stay readable: {kept:?}");
        assert!(!kept.contains(&codex_bin), ".codex path from inherited PATH must stay hidden: {kept:?}");
        assert!(!kept.contains(&aws_bin), ".aws path from inherited PATH must stay hidden: {kept:?}");
        assert!(!kept.contains(&cursor_state), ".cursor state path from inherited PATH must stay hidden: {kept:?}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn cursor_honors_allowed_domains_skills_outputs_and_readonly_mounts() {
        let base = std::env::temp_dir().join(format!("loka-cursor-allow-{}", uuid::Uuid::new_v4().simple()));
        let work = base.join("work");
        let skills = base.join("skills");
        let skill_file = skills.join("browser.md");
        let outputs = base.join("outputs");
        let prior = base.join("prior");
        for dir in [&work, &skills, &outputs, &prior] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(&skill_file, "# Browser\n").unwrap();
        let domains = vec!["api.fal.ai".to_string(), "huggingface.co".to_string()];
        let inputs = PolicyInputs {
            readable: std::slice::from_ref(&skill_file),
            temp: None,
            extra_writable: &[outputs.clone(), prior.clone()],
            extra_readonly: std::slice::from_ref(&prior),
            approved_domains: &domains,
        };
        for mode in [Mode::Auto, Mode::Strict] {
            let pol = policy(
                mode,
                &work,
                                PolicyInputs {
                    readable: inputs.readable,
                    temp: inputs.temp,
                    extra_writable: inputs.extra_writable,
                    extra_readonly: inputs.extra_readonly,
                    approved_domains: inputs.approved_domains,
                },
            )
            .unwrap();
            let allow: Vec<&str> = pol["networkPolicy"]["allow"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
            assert!(allow.contains(&"api.fal.ai"), "{mode:?} owner run must honor allow-rule domains: {allow:?}");
            assert!(allow.contains(&"huggingface.co"), "{mode:?} owner run must honor allow-rule domains: {allow:?}");
            assert!(allow.contains(&"registry.npmjs.org"), "{mode:?} owner run must include package hosts: {allow:?}");
            assert!(allow.contains(&"github.com"), "{mode:?} owner run must include github hosts: {allow:?}");
        }
        let strict = policy(Mode::Strict, &work, inputs).unwrap();
        let read: Vec<PathBuf> = strict["additionalReadPaths"].as_array().unwrap().iter().filter_map(Value::as_str).map(PathBuf::from).collect();
        let write: Vec<PathBuf> = strict["additionalReadwritePaths"].as_array().unwrap().iter().filter_map(Value::as_str).map(PathBuf::from).collect();
        for spelling in crate::cli::both_spellings(&skill_file) {
            assert!(read.contains(&spelling), "injected skill must be readable in both spellings: {read:?}");
        }
        for spelling in crate::cli::both_spellings(&outputs) {
            assert!(write.contains(&spelling), "outputs/granted folder must be writable in both spellings: {write:?}");
        }
        for spelling in crate::cli::both_spellings(&prior) {
            assert!(read.contains(&spelling), "prior quest dir must be readable: {read:?}");
            assert!(!write.contains(&spelling), "prior quest dir must never be writable: {write:?}");
        }

        let _ = std::fs::remove_dir_all(&base);
    }
}
