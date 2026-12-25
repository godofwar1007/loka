use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

use loka_shared::transcripts::valid_cli_session_id;

const FORBIDDEN_FILENAMES: &[&str] = &[
    "settings.json",
    "auth.json",
    ".credentials.json",
    ".claude.json",
    "mcp.json",
    ".mcp.json",
    "config.toml",
    "credentials.json",
    "identity",
];

const MAX_CODEX_DEPTH: usize = 6;
const MAX_DIR_ENTRIES: usize = 4096;

#[derive(Debug, Clone, Default)]
pub struct TranscriptRoots {
    pub claude_projects: Option<PathBuf>,
    pub codex_sessions: Option<PathBuf>,
    pub omp_sessions: Option<PathBuf>,
    pub cursor_dir: Option<PathBuf>,
    pub forbidden_prefixes: Vec<PathBuf>,
}

impl TranscriptRoots {
    pub fn from_env() -> Self {
        let home = loka_shared::platform::home_dir()
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        let claude_projects = std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|h| h.join(".claude")))
            .map(|dir| dir.join("projects"));
        let codex_sessions = crate::codex::home().map(|dir| dir.join("sessions"));
        let omp_sessions = Some(crate::omp::state_dir().join("sessions"));
        let cursor_dir = crate::cursor::chats::data_dir();
        let forbidden_prefixes = crate::cli::runner_private_paths();
        Self {
            claude_projects,
            codex_sessions,
            omp_sessions,
            cursor_dir,
            forbidden_prefixes,
        }
    }
}

pub struct ConfinedFile {
    pub file: File,
    pub len: u64,
}

pub fn open_transcript(
    roots: &TranscriptRoots,
    cli_backend: &str,
    cli_session_id: &str,
) -> Option<ConfinedFile> {
    if !valid_cli_session_id(cli_session_id) {
        return None;
    }
    let (root, candidate) = crate::cli::registry()
        .for_cli(cli_backend)?
        .locate_transcript_file(roots, cli_session_id)?;
    open_confined(root, &candidate, &roots.forbidden_prefixes)
}

pub(crate) fn find_claude_file(projects_root: &Path, session_id: &str) -> Option<PathBuf> {
    let wanted = format!("{session_id}.jsonl");
    let entries = fs::read_dir(projects_root).ok()?;
    for entry in entries.flatten().take(MAX_DIR_ENTRIES) {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() || !file_type.is_dir() {
            continue;
        }
        if entry.file_name().to_str() == Some("memory") {
            continue;
        }
        let candidate = entry.path().join(&wanted);
        if let Ok(meta) = fs::symlink_metadata(&candidate) {
            if meta.is_file() && !meta.file_type().is_symlink() {
                return Some(candidate);
            }
        }
    }
    None
}

pub(crate) fn find_codex_file(sessions_root: &Path, thread_id: &str) -> Option<PathBuf> {
    let mut stack: Vec<(PathBuf, usize)> = vec![(sessions_root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > MAX_CODEX_DEPTH {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut children = Vec::new();
        for entry in entries.flatten().take(MAX_DIR_ENTRIES) {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            let path = entry.path();
            if file_type.is_dir() {
                children.push(path);
            } else if file_type.is_file() {
                let name = entry.file_name();
                if name.to_str().and_then(crate::codex::rollout_thread_id) == Some(thread_id) {
                    return Some(path);
                }
            }
        }
        children.sort();
        for child in children {
            stack.push((child, depth + 1));
        }
    }
    None
}

pub(crate) fn find_omp_file(sessions_root: &Path, session_id: &str) -> Option<PathBuf> {
    let suffix = format!("_{session_id}.jsonl");
    let exact = format!("{session_id}.jsonl");
    let entries = fs::read_dir(sessions_root).ok()?;
    for entry in entries.flatten().take(MAX_DIR_ENTRIES) {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() || !file_type.is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if name.ends_with(&suffix) || name == exact {
            return Some(entry.path());
        }
    }
    None
}

pub fn open_confined(
    root: &Path,
    candidate: &Path,
    forbidden_prefixes: &[PathBuf],
) -> Option<ConfinedFile> {
    let name = candidate.file_name()?.to_str()?;
    if !name.ends_with(".jsonl") || FORBIDDEN_FILENAMES.contains(&name) {
        return None;
    }
    let root_meta = fs::symlink_metadata(root).ok()?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return None;
    }
    let canonical_root = fs::canonicalize(root).ok()?;
    let rel = candidate.strip_prefix(root).ok()?;
    let mut walk = root.to_path_buf();
    for component in rel.components() {
        match component {
            std::path::Component::Normal(segment) => {
                walk.push(segment);
                let meta = fs::symlink_metadata(&walk).ok()?;
                if meta.file_type().is_symlink() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    let candidate_meta = fs::symlink_metadata(candidate).ok()?;
    if candidate_meta.file_type().is_symlink() || !candidate_meta.is_file() {
        return None;
    }
    let canonical_candidate = fs::canonicalize(candidate).ok()?;
    if !canonical_candidate.starts_with(&canonical_root) {
        return None;
    }
    for prefix in forbidden_prefixes {
        if let Ok(canonical_forbidden) = fs::canonicalize(prefix) {
            if canonical_candidate.starts_with(&canonical_forbidden)
                || canonical_root.starts_with(&canonical_forbidden)
            {
                return None;
            }
        } else if canonical_candidate.starts_with(prefix) || candidate.starts_with(prefix) {
            return None;
        }
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(&canonical_candidate).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    Some(ConfinedFile { file, len: meta.len() })
}

pub fn resolve_cursor_store(
    roots: &TranscriptRoots,
    cli_session_id: &str,
) -> Option<PathBuf> {
    if !valid_cli_session_id(cli_session_id) {
        return None;
    }
    let root = roots.cursor_dir.as_deref()?;
    let root_meta = fs::symlink_metadata(root).ok()?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return None;
    }
    let mut candidates = Vec::new();
    let acp_root = root.join("acp-sessions");
    if let Ok(meta) = fs::symlink_metadata(&acp_root) {
        if !meta.file_type().is_symlink() && meta.is_dir() {
            candidates.push(acp_root.join(cli_session_id).join("store.db"));
        }
    }
    let chats_root = root.join("chats");
    if let Ok(meta) = fs::symlink_metadata(&chats_root) {
        if !meta.file_type().is_symlink() && meta.is_dir() {
            if let Ok(entries) = fs::read_dir(&chats_root) {
                for entry in entries.flatten().take(MAX_DIR_ENTRIES) {
                    let Ok(ft) = entry.file_type() else {
                        continue;
                    };
                    if ft.is_symlink() || !ft.is_dir() {
                        continue;
                    }
                    candidates.push(entry.path().join(cli_session_id).join("store.db"));
                }
            }
        }
    }
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for candidate in candidates {
        let Some(canonical) = verify_confined_cursor_store(root, &candidate, &roots.forbidden_prefixes) else {
            continue;
        };
        let mtime = cursor_store_modified(canonical.parent()?).unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        if best.as_ref().is_none_or(|(best_time, _)| mtime >= *best_time) {
            best = Some((mtime, canonical));
        }
    }
    best.map(|(_, path)| path)
}

fn cursor_store_modified(dir: &Path) -> Option<std::time::SystemTime> {
    ["store.db", "store.db-wal"]
        .iter()
        .filter_map(|name| {
            let meta = fs::symlink_metadata(dir.join(name)).ok()?;
            if meta.file_type().is_symlink() || !meta.is_file() {
                return None;
            }
            meta.modified().ok()
        })
        .max()
}

fn verify_confined_cursor_store(
    root: &Path,
    candidate: &Path,
    forbidden_prefixes: &[PathBuf],
) -> Option<PathBuf> {
    if candidate.file_name()?.to_str()? != "store.db" {
        return None;
    }
    let canonical_root = fs::canonicalize(root).ok()?;
    let rel = candidate.strip_prefix(root).ok()?;
    let mut walk = root.to_path_buf();
    for component in rel.components() {
        match component {
            std::path::Component::Normal(segment) => {
                walk.push(segment);
                let meta = fs::symlink_metadata(&walk).ok()?;
                if meta.file_type().is_symlink() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    let candidate_meta = fs::symlink_metadata(candidate).ok()?;
    if candidate_meta.file_type().is_symlink() || !candidate_meta.is_file() {
        return None;
    }
    let canonical_candidate = fs::canonicalize(candidate).ok()?;
    if !canonical_candidate.starts_with(&canonical_root) {
        return None;
    }
    for prefix in forbidden_prefixes {
        if let Ok(canonical_forbidden) = fs::canonicalize(prefix) {
            if canonical_candidate.starts_with(&canonical_forbidden)
                || canonical_root.starts_with(&canonical_forbidden)
            {
                return None;
            }
        } else if canonical_candidate.starts_with(prefix) || candidate.starts_with(prefix) {
            return None;
        }
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(&canonical_candidate).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    Some(canonical_candidate)
}
