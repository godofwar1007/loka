#[cfg(test)]
pub use loka_agent::{hooks, quests};
pub use loka_agent::{mcp, prompts, tool_catalog};

#[cfg(test)]
mod contract;
pub(crate) mod kit;
mod schedule;
pub mod warm;
mod watch;

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use loka_agent::runner_server::RunnerCoordinator;
use loka_shared::world::{
    WorldStore, CHANNEL_INBOX, CHANNEL_RUNS, CHANNEL_SCHEDULES,
};
use sqlx::postgres::PgListener;
use tokio::sync::Notify;
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::config::Config;
use crate::db::Database;

const SWEEP_EVERY: Duration = Duration::from_secs(60);
const AGENT_CLAIM_STALE_SECS: i64 = 600;
const RUN_HEARTBEAT_STALE_SECS: i64 = 300;

pub struct Ctx {
    pub config: Config,
    pub db: Database,
    pub store: WorldStore,
    #[cfg(test)]
    pub(crate) bus: Arc<Bus>,
}

#[derive(Default)]
pub(crate) struct Bus {
    pub(crate) inbox: Notify,
    pub(crate) runs: Notify,
    schedules: Notify,
    feeds: Arc<Notify>,
}

impl Bus {
    fn wake_all(&self) {
        self.inbox.notify_waiters();
        self.runs.notify_waiters();
        self.schedules.notify_waiters();
        self.feeds.notify_waiters();
    }
}

pub async fn run(
    config: Config,
    db: Database,
    shutdown: Arc<AtomicBool>,
    shutdown_notify: Arc<Notify>,
) -> Result<()> {
    let store = WorldStore::new(db.pool().clone());
    let worker = format!(
        "{}-{}-{}",
        hostname::get()
            .map(|h| h.to_string_lossy().to_string())
            .unwrap_or_default(),
        std::process::id(),
        &uuid::Uuid::new_v4().to_string()[..8]
    );
    let budget = crate::resources::Budget::detect();
    let runner_root = config.workspaces_dir.join(".runner");
    if let Err(error) = adopt_legacy_workspaces(&config.workspaces_dir, &runner_root, &store).await {
        warn!(%error, "Legacy local workspace migration hit an error");
    }
    let bus = Arc::new(Bus::default());
    let ctx = Arc::new(Ctx {
        config,
        db: db.clone(),
        store: store.clone(),
        #[cfg(test)]
        bus: bus.clone(),
    });
    info!(%worker, root = %runner_root.display(), "Loka runtime starting");
    loka_shared::pricing::spawn_refresh();

    let listener_handle = tokio::spawn(listen(ctx.config.database_url.clone(), bus.clone()));

    let handles = vec![
        listener_handle,
        tokio::spawn(schedule::run(ctx.clone(), bus.clone(), shutdown.clone())),
        tokio::spawn(loka_shared::feeds::poll_loop(ctx.store.clone(), bus.feeds.clone())),
        tokio::spawn(carry_on_loop(ctx.clone(), bus.clone(), shutdown.clone())),
        tokio::spawn(sweep_loop(ctx.clone(), bus.clone(), shutdown.clone())),
    ];

    let transport: Arc<dyn crate::runner_transport::RunnerTransport> =
        Arc::new(crate::runner_transport::DirectRunnerTransport::new(
            db,
            store,
            bus.clone(),
            worker,
        ));
    let result = crate::remote_runner::run_direct(
        transport,
        runner_root,
        budget,
        shutdown,
        shutdown_notify,
    )
    .await;

    info!("Loka runtime stopping background loops");
    bus.wake_all();
    for h in handles {
        h.abort();
    }
    result
}

async fn listen(database_url: String, bus: Arc<Bus>) {
    let options = match database_url.parse::<sqlx::postgres::PgConnectOptions>() {
        Ok(options) => options.application_name(loka_shared::runners::WORLD_WORKER_APP),
        Err(e) => {
            error!(error = %e, "Invalid DATABASE_URL for the notification listener");
            return;
        }
    };
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_lazy_with(options);
    loop {
        match PgListener::connect_with(&pool).await {
            Ok(mut listener) => {
                if let Err(e) = listener
                    .listen_all([CHANNEL_INBOX, CHANNEL_RUNS, CHANNEL_SCHEDULES])
                    .await
                {
                    error!(error = %e, "LISTEN failed");
                } else {
                    info!("Listening for world notifications");
                    bus.wake_all();
                    loop {
                        match listener.recv().await {
                            Ok(n) => match n.channel() {
                                CHANNEL_INBOX => bus.inbox.notify_waiters(),
                                CHANNEL_RUNS => bus.runs.notify_waiters(),
                                CHANNEL_SCHEDULES => {
                                    bus.schedules.notify_waiters();
                                    bus.feeds.notify_waiters();
                                }
                                _ => {}
                            },
                            Err(e) => {
                                warn!(error = %e, "Notification stream dropped, reconnecting");
                                bus.wake_all();
                                break;
                            }
                        }
                    }
                }
            }
            Err(e) => error!(error = %e, "LISTEN connect failed"),
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn carry_on_loop(ctx: Arc<Ctx>, bus: Arc<Bus>, shutdown: Arc<AtomicBool>) {
    let coordinator = RunnerCoordinator::new(ctx.db.clone(), ctx.store.clone());
    while !shutdown.load(Ordering::SeqCst) {
        let notified = bus.runs.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if let Err(e) = coordinator.carry_on_withdrawn_for(None, false).await {
            error!(error = %e, "Carrying on work behind withdrawn follow-ups failed");
        }
        let _ = tokio::time::timeout(SWEEP_EVERY, notified).await;
    }
}

async fn sweep_loop(ctx: Arc<Ctx>, bus: Arc<Bus>, shutdown: Arc<AtomicBool>) {
    let coordinator = RunnerCoordinator::new(ctx.db.clone(), ctx.store.clone());
    let mut last_prune = std::time::Instant::now() - std::time::Duration::from_secs(3600);
    while !shutdown.load(Ordering::SeqCst) {
        tokio::time::sleep(SWEEP_EVERY).await;
        match ctx
            .store
            .sweep_stale(AGENT_CLAIM_STALE_SECS, RUN_HEARTBEAT_STALE_SECS)
            .await
        {
            Ok(lost) if !lost.is_empty() => {
                let ids: Vec<Uuid> = lost
                    .iter()
                    .map(|run| {
                        warn!(run = %run.id, kind = %run.kind, "Run lost its worker");
                        run.id
                    })
                    .collect();
                if let Err(e) = coordinator.handle_expired(&ids).await {
                    error!(error = %e, "Failed to handle lost cloud runs");
                }
            }
            Ok(_) => {}
            Err(e) => error!(error = %e, "Sweep failed"),
        }
        if last_prune.elapsed() >= std::time::Duration::from_secs(3600) {
            last_prune = std::time::Instant::now();
            if let Err(e) = ctx
                .store
                .prune_ledgers(loka_shared::ledgers::LEDGER_RETENTION_DAYS)
                .await
            {
                error!(error = %e, "Ledger pruning failed");
            }
        }
        if let Err(e) = loka_shared::runners::RunnerStore::new(ctx.store.pool().clone())
            .apply_pending_moves()
            .await
        {
            error!(error = %e, "Pending device moves failed");
        }
        if !ctx.config.github_token.is_empty() {
            watch::check_due(&ctx).await;
        }
        bus.inbox.notify_waiters();
        bus.runs.notify_waiters();
    }
}

pub fn agent_home_dir(workspaces_dir: &Path, agent_id: Uuid) -> PathBuf {
    workspaces_dir.join("agents").join(agent_id.to_string())
}

pub fn legacy_agent_home_dir(workspaces_dir: &Path, slug: &str) -> Option<PathBuf> {
    if slug.is_empty() {
        return None;
    }
    let mut parts = Path::new(slug).components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(part)), None) if part != OsStr::new(".") && part != OsStr::new("..") => {
            Some(workspaces_dir.join("agents").join(part))
        }
        _ => None,
    }
}

#[derive(Debug, Clone, Copy)]
pub struct LegacyHomePolicy {
    pub unambiguous_owner: bool,
    pub session_has_cli_id: bool,
    pub session_points_to_legacy: bool,
    pub agent_has_live_legacy_cli_session: bool,
}

pub async fn resolve_session_home_dir(
    workspaces_dir: &Path,
    agent_id: Uuid,
    slug: &str,
    policy: LegacyHomePolicy,
) -> Result<(PathBuf, bool)> {
    let target = agent_home_dir(workspaces_dir, agent_id);
    let legacy = legacy_agent_home_dir(workspaces_dir, slug).filter(|path| *path != target);
    let legacy_is_real_dir = match &legacy {
        Some(path) => tokio::fs::symlink_metadata(path)
            .await
            .map(|meta| meta.file_type().is_dir())
            .unwrap_or(false),
        None => false,
    };
    if let (Some(legacy), true) = (legacy, legacy_is_real_dir && policy.unambiguous_owner) {
        if policy.session_has_cli_id && policy.session_points_to_legacy {
            return Ok((legacy, false));
        }
        if !policy.agent_has_live_legacy_cli_session {
            if let Some(parent) = target.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            if tokio::fs::symlink_metadata(&target).await.is_err() {
                match tokio::fs::rename(&legacy, &target).await {
                    Ok(()) => return Ok((target, true)),
                    Err(e) => {
                        warn!(
                            error = %e,
                            from = %legacy.display(),
                            to = %target.display(),
                            "Could not migrate legacy agent home directory; falling back to UUID home"
                        );
                    }
                }
            }
        }
    }
    tokio::fs::create_dir_all(&target).await?;
    Ok((target, false))
}

pub async fn adopt_legacy_workspaces(
    workspaces_dir: &Path,
    runner_root: &Path,
    store: &WorldStore,
) -> Result<()> {
    adopt_legacy_workspaces_with(
        workspaces_dir,
        runner_root,
        claude_projects_dir().as_deref(),
        store,
    )
    .await
}

async fn adopt_legacy_workspaces_with(
    workspaces_dir: &Path,
    runner_root: &Path,
    claude_projects: Option<&Path>,
    store: &WorldStore,
) -> Result<()> {
    if workspaces_dir == runner_root.join("workspaces") {
        return Ok(());
    }
    let pool = store.pool();
    let cloud_agents: Vec<(Uuid, String, bool, bool)> = sqlx::query_as(
        "SELECT a.id, a.slug,
                (SELECT COUNT(*) FROM agent_profiles o WHERE o.slug = a.slug) = 1 AS unambiguous,
                EXISTS(
                  SELECT 1 FROM agent_sessions s
                  WHERE s.agent_id = a.id AND s.runner_id IS NULL AND s.status <> 'archived'
                    AND s.cli_session_id IS NOT NULL
                    AND (s.working_dir = 'agents/' || a.slug OR s.working_dir LIKE '%/agents/' || a.slug)
                ) AS live_legacy
         FROM agent_profiles a
         WHERE a.runner_id IS NULL",
    )
    .fetch_all(pool)
    .await?;
    for (agent_id, slug, unambiguous, live_legacy) in cloud_agents {
        let Some(legacy) = legacy_agent_home_dir(workspaces_dir, &slug) else {
            continue;
        };
        if legacy == agent_home_dir(workspaces_dir, agent_id) {
            continue;
        }
        let exists = tokio::fs::symlink_metadata(&legacy)
            .await
            .map(|meta| meta.file_type().is_dir())
            .unwrap_or(false);
        if !exists {
            continue;
        }
        let policy = LegacyHomePolicy {
            unambiguous_owner: unambiguous,
            session_has_cli_id: live_legacy,
            session_points_to_legacy: live_legacy,
            agent_has_live_legacy_cli_session: live_legacy,
        };
        if let Ok((target, true)) = resolve_session_home_dir(workspaces_dir, agent_id, &slug, policy).await {
            adopt_claude_project_dir(claude_projects, &legacy, &target);
            let new_key = format!("agents/{agent_id}");
            let old_rel = format!("agents/{slug}");
            let old_suffix = format!("%/agents/{slug}");
            sqlx::query(
                "UPDATE agent_sessions
                 SET working_dir = $2
                 WHERE agent_id = $1 AND runner_id IS NULL
                   AND (working_dir = $3 OR working_dir LIKE $4)",
            )
            .bind(agent_id)
            .bind(&new_key)
            .bind(&old_rel)
            .bind(&old_suffix)
            .execute(pool)
            .await?;
        }
    }

    let dest_workspaces = runner_root.join("workspaces");
    let old_agents = workspaces_dir.join("agents");
    if let Ok(mut entries) = tokio::fs::read_dir(&old_agents).await {
        let dest_agents = dest_workspaces.join("agents");
        while let Ok(Some(entry)) = entries.next_entry().await {
            let src = entry.path();
            let is_real_dir = tokio::fs::symlink_metadata(&src)
                .await
                .map(|meta| meta.file_type().is_dir())
                .unwrap_or(false);
            if !is_real_dir {
                continue;
            }
            let dst = dest_agents.join(entry.file_name());
            if tokio::fs::symlink_metadata(&dst).await.is_ok() {
                continue;
            }
            if let Err(error) = tokio::fs::create_dir_all(&dest_agents).await {
                warn!(%error, dest = %dest_agents.display(), "Failed to prepare migrated agents directory");
                continue;
            }
            match tokio::fs::rename(&src, &dst).await {
                Ok(()) => {
                    adopt_claude_project_dir(claude_projects, &src, &dst);
                    info!(from = %src.display(), to = %dst.display(), "Migrated legacy cloud agent home");
                }
                Err(error) => {
                    warn!(%error, from = %src.display(), to = %dst.display(), "Failed to migrate legacy cloud agent home");
                }
            }
        }
    }

    if let Ok(mut entries) = tokio::fs::read_dir(workspaces_dir).await {
        let dest_tasks = dest_workspaces.join("tasks");
        while let Ok(Some(entry)) = entries.next_entry().await {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if Uuid::parse_str(name_str).is_err() {
                continue;
            }
            let src = entry.path();
            let is_real_dir = tokio::fs::symlink_metadata(&src)
                .await
                .map(|meta| meta.file_type().is_dir())
                .unwrap_or(false);
            if !is_real_dir {
                continue;
            }
            let dst = dest_tasks.join(&name);
            if tokio::fs::symlink_metadata(&dst).await.is_ok() {
                continue;
            }
            if let Err(error) = tokio::fs::create_dir_all(&dest_tasks).await {
                warn!(%error, dest = %dest_tasks.display(), "Failed to prepare migrated tasks directory");
                continue;
            }
            match tokio::fs::rename(&src, &dst).await {
                Ok(()) => {
                    adopt_claude_project_dir(claude_projects, &src, &dst);
                    repair_moved_quest_dir(&src, &dst, claude_projects).await;
                    info!(from = %src.display(), to = %dst.display(), "Migrated legacy cloud quest folder");
                }
                Err(error) => {
                    warn!(%error, from = %src.display(), to = %dst.display(), "Failed to migrate legacy cloud quest folder");
                }
            }
        }
    }

    #[derive(sqlx::FromRow)]
    struct LegacySessionRow {
        id: Uuid,
        agent_id: Uuid,
        role: String,
        task_id: Option<Uuid>,
        working_dir: Option<String>,
    }
    let rows: Vec<LegacySessionRow> = sqlx::query_as(
        "SELECT id, agent_id, role, task_id, working_dir
         FROM agent_sessions
         WHERE runner_id IS NULL
           AND (working_dir LIKE '/%' OR working_dir = '' OR (working_dir IS NULL AND role = 'main'))",
    )
    .fetch_all(pool)
    .await?;
    for row in rows {
        let Some(rewritten) = rewrite_legacy_working_dir(
            workspaces_dir,
            row.agent_id,
            &row.role,
            row.task_id,
            row.working_dir.as_deref(),
        ) else {
            continue;
        };
        if row.working_dir.as_deref() == Some(rewritten.as_str()) {
            continue;
        }
        sqlx::query("UPDATE agent_sessions SET working_dir = $2 WHERE id = $1")
            .bind(row.id)
            .bind(&rewritten)
            .execute(pool)
            .await?;
    }
    Ok(())
}

fn valid_relative_key(key: &str) -> bool {
    !key.is_empty()
        && !key.starts_with('/')
        && !key.split('/').any(|part| part.is_empty() || part == "." || part == "..")
}

fn rewrite_legacy_working_dir(
    workspaces_dir: &Path,
    agent_id: Uuid,
    role: &str,
    task_id: Option<Uuid>,
    working_dir: Option<&str>,
) -> Option<String> {
    if let Some(dir) = working_dir.filter(|d| !d.is_empty()) {
        let raw = Path::new(dir);
        let stripped = raw.strip_prefix(workspaces_dir).ok().or_else(|| {
            std::fs::canonicalize(workspaces_dir)
                .ok()
                .and_then(|canon| raw.strip_prefix(&canon).ok())
        });
        if let Some(rel) = stripped {
            let rel_str = rel.to_string_lossy().trim_matches('/').to_string();
            if rel_str.starts_with("agents/") || rel_str.starts_with("tasks/") {
                if valid_relative_key(&rel_str) {
                    return Some(rel_str);
                }
            } else if let Some(first) = rel_str.split('/').next() {
                if Uuid::parse_str(first).is_ok() {
                    let candidate = format!("tasks/{rel_str}");
                    if valid_relative_key(&candidate) {
                        return Some(candidate);
                    }
                }
            }
        }
        if let Some((_, suffix)) = dir.split_once("/agents/") {
            let candidate = format!("agents/{}", suffix.trim_end_matches('/'));
            if valid_relative_key(&candidate) {
                return Some(candidate);
            }
        }
        if let Some((_, suffix)) = dir.split_once("/tasks/") {
            let candidate = format!("tasks/{}", suffix.trim_end_matches('/'));
            if valid_relative_key(&candidate) {
                return Some(candidate);
            }
        }
        if let Some(tid) = task_id {
            let needle = format!("/{tid}");
            if let Some((_, suffix)) = dir.split_once(&needle) {
                let rest = suffix.trim_matches('/');
                let candidate = if rest.is_empty() {
                    format!("tasks/{tid}")
                } else {
                    format!("tasks/{tid}/{rest}")
                };
                if valid_relative_key(&candidate) {
                    return Some(candidate);
                }
            }
        }
    }
    if role == "main" {
        return Some(format!("agents/{agent_id}"));
    }
    task_id.map(|tid| format!("tasks/{tid}"))
}

async fn repair_moved_quest_dir(old_quest: &Path, new_quest: &Path, claude_projects: Option<&Path>) {
    let Ok(mut entries) = tokio::fs::read_dir(new_quest).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let new_tree = entry.path();
        let is_dir = tokio::fs::symlink_metadata(&new_tree)
            .await
            .map(|meta| meta.file_type().is_dir())
            .unwrap_or(false);
        if !is_dir {
            continue;
        }
        let old_tree = old_quest.join(entry.file_name());
        adopt_claude_project_dir(claude_projects, &old_tree, &new_tree);
        let dot_git = new_tree.join(".git");
        let is_worktree_file = tokio::fs::symlink_metadata(&dot_git)
            .await
            .map(|meta| meta.file_type().is_file())
            .unwrap_or(false);
        if is_worktree_file {
            repair_worktree_gitdir(&new_tree).await;
        }
    }
}

async fn repair_worktree_gitdir(tree: &Path) {
    let status = tokio::process::Command::new("git")
        .arg("-C")
        .arg(tree)
        .args(["worktree", "repair"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await;
    if status.is_ok_and(|s| s.success()) {
        return;
    }
    let dot_git = tree.join(".git");
    let Ok(text) = tokio::fs::read_to_string(&dot_git).await else {
        return;
    };
    let Some(gitdir_raw) = text.lines().find_map(|line| line.strip_prefix("gitdir:")) else {
        return;
    };
    let gitdir = PathBuf::from(gitdir_raw.trim());
    let resolved = if gitdir.is_absolute() {
        gitdir
    } else {
        tree.join(gitdir)
    };
    let backlink = resolved.join("gitdir");
    if tokio::fs::symlink_metadata(&backlink).await.is_ok() {
        let _ = tokio::fs::write(&backlink, format!("{}\n", dot_git.display())).await;
    }
}

fn claude_projects_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            loka_shared::platform::home_dir()
                .filter(|v| !v.is_empty())
                .map(|home| PathBuf::from(home).join(".claude"))
        })
        .map(|dir| dir.join("projects"))
}

fn encode_claude_project_dir(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn canonical_through_missing(path: &Path) -> Option<PathBuf> {
    let mut missing = Vec::new();
    let mut current = path;
    loop {
        if let Ok(canonical) = std::fs::canonicalize(current) {
            return Some(missing.iter().rev().fold(canonical, |acc: PathBuf, name: &&OsStr| acc.join(name)));
        }
        missing.push(current.file_name()?);
        current = current.parent()?;
    }
}

fn adopt_claude_project_dir(claude_projects: Option<&Path>, old_dir: &Path, new_dir: &Path) {
    let Some(projects) = claude_projects else {
        return;
    };
    if !projects.is_dir() {
        return;
    }
    let mut old_variants = vec![old_dir.to_path_buf()];
    if let Some(candidate) = canonical_through_missing(old_dir) {
        if candidate != old_dir {
            old_variants.push(candidate);
        }
    }
    let canonical_new = std::fs::canonicalize(new_dir).unwrap_or_else(|_| new_dir.to_path_buf());
    let dst_key = encode_claude_project_dir(&canonical_new);
    let dst_path = projects.join(&dst_key);
    if std::fs::symlink_metadata(&dst_path).is_ok() {
        return;
    }
    for old in old_variants {
        let src_key = encode_claude_project_dir(&old);
        if src_key == dst_key {
            continue;
        }
        let src_path = projects.join(&src_key);
        let is_real_dir = std::fs::symlink_metadata(&src_path)
            .map(|meta| meta.file_type().is_dir())
            .unwrap_or(false);
        if !is_real_dir {
            continue;
        }
        if let Err(error) = std::fs::rename(&src_path, &dst_path) {
            warn!(
                %error,
                from = %src_path.display(),
                to = %dst_path.display(),
                "Failed to migrate Claude project session directory"
            );
        }
        break;
    }
}

#[cfg(test)]
mod home_tests {
    use super::{
        adopt_legacy_workspaces_with, agent_home_dir, encode_claude_project_dir,
        legacy_agent_home_dir, resolve_session_home_dir, rewrite_legacy_working_dir,
        LegacyHomePolicy,
    };
    use loka_shared::{db::Database, world::WorldStore};
    use uuid::Uuid;
    #[tokio::test]
    async fn live_cli_session_keeps_unambiguous_legacy_home_while_other_org_gets_uuid_home() {
        let root = std::env::temp_dir().join(format!("loka-home-live-test-{}", Uuid::new_v4()));
        let agent_a = Uuid::new_v4();
        let agent_b = Uuid::new_v4();
        let legacy = legacy_agent_home_dir(&root, "abhi").expect("valid slug");
        tokio::fs::create_dir_all(&legacy).await.unwrap();
        tokio::fs::write(legacy.join("secret.txt"), "org-a-only").await.unwrap();
        tokio::fs::create_dir_all(agent_home_dir(&root, agent_a)).await.unwrap();

        let (home_a_live, moved_a_live) = resolve_session_home_dir(
            &root,
            agent_a,
            "abhi",
            LegacyHomePolicy {
                unambiguous_owner: true,
                session_has_cli_id: true,
                session_points_to_legacy: true,
                agent_has_live_legacy_cli_session: true,
            },
        )
        .await
        .unwrap();
        assert!(!moved_a_live);
        assert_eq!(home_a_live, legacy, "live CLI session keeps its legacy cwd so resume succeeds");
        assert!(legacy.join("secret.txt").exists());

        let (home_b, moved_b) = resolve_session_home_dir(
            &root,
            agent_b,
            "abhi",
            LegacyHomePolicy {
                unambiguous_owner: false,
                session_has_cli_id: false,
                session_points_to_legacy: false,
                agent_has_live_legacy_cli_session: false,
            },
        )
        .await
        .unwrap();
        assert!(!moved_b);
        assert_eq!(home_b, agent_home_dir(&root, agent_b));
        assert_ne!(home_b, home_a_live);
        assert!(!home_b.join("secret.txt").exists(), "other org never sees legacy files");

        let (home_b_even_with_cli, moved_b_cli) = resolve_session_home_dir(
            &root,
            agent_b,
            "abhi",
            LegacyHomePolicy {
                unambiguous_owner: false,
                session_has_cli_id: true,
                session_points_to_legacy: true,
                agent_has_live_legacy_cli_session: false,
            },
        )
        .await
        .unwrap();
        assert!(!moved_b_cli);
        assert_eq!(home_b_even_with_cli, agent_home_dir(&root, agent_b));

        let _ = tokio::fs::remove_dir_all(&root).await;
    }

    #[tokio::test]
    async fn fresh_session_waits_until_live_legacy_cli_session_ends_then_migrates_to_uuid() {
        let root = std::env::temp_dir().join(format!("loka-home-migrate-test-{}", Uuid::new_v4()));
        let agent_a = Uuid::new_v4();
        let legacy = legacy_agent_home_dir(&root, "abhi").expect("valid slug");
        tokio::fs::create_dir_all(&legacy).await.unwrap();
        tokio::fs::write(legacy.join("secret.txt"), "org-a-only").await.unwrap();

        let (fresh_while_live, moved_while_live) = resolve_session_home_dir(
            &root,
            agent_a,
            "abhi",
            LegacyHomePolicy {
                unambiguous_owner: true,
                session_has_cli_id: false,
                session_points_to_legacy: false,
                agent_has_live_legacy_cli_session: true,
            },
        )
        .await
        .unwrap();
        assert!(!moved_while_live);
        assert_eq!(fresh_while_live, agent_home_dir(&root, agent_a));
        assert!(legacy.join("secret.txt").exists(), "must not move legacy dir while a live CLI session still uses it");

        let _ = tokio::fs::remove_dir_all(&fresh_while_live).await;
        let (after_reset, moved_after_reset) = resolve_session_home_dir(
            &root,
            agent_a,
            "abhi",
            LegacyHomePolicy {
                unambiguous_owner: true,
                session_has_cli_id: false,
                session_points_to_legacy: true,
                agent_has_live_legacy_cli_session: false,
            },
        )
        .await
        .unwrap();
        assert!(moved_after_reset);
        assert_eq!(after_reset, agent_home_dir(&root, agent_a));
        assert_eq!(tokio::fs::read_to_string(after_reset.join("secret.txt")).await.unwrap(), "org-a-only");
        assert!(!legacy.exists());

        assert!(legacy_agent_home_dir(&root, "../escape").is_none());
        assert!(legacy_agent_home_dir(&root, "a/b").is_none());
        assert!(legacy_agent_home_dir(&root, "").is_none());

        let _ = tokio::fs::remove_dir_all(&root).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn legacy_symlink_is_never_kept_or_adopted() {
        let root = std::env::temp_dir().join(format!("loka-symlink-test-{}", Uuid::new_v4()));
        let outside = root.join("outside");
        tokio::fs::create_dir_all(&outside).await.unwrap();
        tokio::fs::write(outside.join("leak.txt"), "do-not-move").await.unwrap();
        let agents_dir = root.join("agents");
        tokio::fs::create_dir_all(&agents_dir).await.unwrap();
        std::os::unix::fs::symlink(&outside, agents_dir.join("abhi")).unwrap();

        let agent_id = Uuid::new_v4();
        let (home_live, moved_live) = resolve_session_home_dir(
            &root,
            agent_id,
            "abhi",
            LegacyHomePolicy {
                unambiguous_owner: true,
                session_has_cli_id: true,
                session_points_to_legacy: true,
                agent_has_live_legacy_cli_session: true,
            },
        )
        .await
        .unwrap();
        assert!(!moved_live);
        assert_eq!(home_live, agent_home_dir(&root, agent_id));
        assert!(!home_live.join("leak.txt").exists());
        assert!(outside.join("leak.txt").exists());

        let _ = tokio::fs::remove_dir_all(&root).await;
    }

    #[test]
    fn rewrite_legacy_working_dir_preserves_subpaths_and_live_slug_homes() {
        let ws = std::path::Path::new("/data/workspaces");
        let agent_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        assert_eq!(
            rewrite_legacy_working_dir(
                ws,
                agent_id,
                "main",
                None,
                Some(&format!("/data/workspaces/agents/{agent_id}")),
            )
            .as_deref(),
            Some(format!("agents/{agent_id}").as_str())
        );
        assert_eq!(
            rewrite_legacy_working_dir(
                ws,
                agent_id,
                "main",
                None,
                Some("/data/workspaces/agents/priya"),
            )
            .as_deref(),
            Some("agents/priya")
        );
        assert_eq!(
            rewrite_legacy_working_dir(
                ws,
                agent_id,
                "task",
                Some(task_id),
                Some(&format!("/data/workspaces/{task_id}/world")),
            )
            .as_deref(),
            Some(format!("tasks/{task_id}/world").as_str())
        );
        assert_eq!(
            rewrite_legacy_working_dir(
                ws,
                agent_id,
                "task",
                Some(task_id),
                Some(&format!("/other/host/workspaces/{task_id}/world")),
            )
            .as_deref(),
            Some(format!("tasks/{task_id}/world").as_str())
        );
    }

    #[tokio::test]
    async fn upgrade_migrates_legacy_homes_git_worktrees_claude_sessions_and_db_paths_idempotently() {
        let Some(url) = loka_shared::test_db::url().await.unwrap() else {
            return;
        };
        let db = Database::connect(&url).await.unwrap();
        let store = WorldStore::new(db.pool().clone());
        let pool = db.pool();

        let base = std::env::temp_dir().join(format!("loka-upgrade-{}", Uuid::new_v4()));
        let workspaces_dir = base.join("workspaces");
        let runner_root = workspaces_dir.join(".runner");
        let repos_dir = base.join("repos");
        let claude_projects = base.join("claude").join("projects");
        let outside = base.join("outside");
        tokio::fs::create_dir_all(workspaces_dir.join("agents")).await.unwrap();
        tokio::fs::create_dir_all(&repos_dir).await.unwrap();
        tokio::fs::create_dir_all(&claude_projects).await.unwrap();
        tokio::fs::create_dir_all(&outside).await.unwrap();
        tokio::fs::write(outside.join("secret.txt"), "stay").await.unwrap();

        let tag = Uuid::new_v4().simple().to_string();
        let owner: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, name, world_role) VALUES ($1, 'Upgrader', 'write') RETURNING id",
        )
        .bind(format!("upgrade-{tag}@example.test"))
        .fetch_one(pool)
        .await
        .unwrap();

        let adopted_slug = format!("adopt-{tag}");
        let adopted_agent: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id) VALUES ($1, 'Adopt', 'claude', 'sonnet', $2) RETURNING id",
        )
        .bind(&adopted_slug)
        .bind(owner)
        .fetch_one(pool)
        .await
        .unwrap();
        let adopted_old = workspaces_dir.join("agents").join(&adopted_slug);
        tokio::fs::create_dir_all(&adopted_old).await.unwrap();
        tokio::fs::write(adopted_old.join("notes.md"), "remember").await.unwrap();
        let adopted_session: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_sessions (agent_id, role, backend, model, working_dir, status)
             VALUES ($1, 'main', 'claude', 'sonnet', $2, 'active') RETURNING id",
        )
        .bind(adopted_agent)
        .bind(adopted_old.to_string_lossy().as_ref())
        .fetch_one(pool)
        .await
        .unwrap();

        let live_slug = format!("live-{tag}");
        let live_agent: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_profiles (slug, name, cli, model, owner_user_id) VALUES ($1, 'Live', 'claude', 'sonnet', $2) RETURNING id",
        )
        .bind(&live_slug)
        .bind(owner)
        .fetch_one(pool)
        .await
        .unwrap();
        let live_old = workspaces_dir.join("agents").join(&live_slug);
        tokio::fs::create_dir_all(&live_old).await.unwrap();
        tokio::fs::write(live_old.join("live.txt"), "active").await.unwrap();
        let live_session: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_sessions (agent_id, role, backend, model, cli_session_id, working_dir, status)
             VALUES ($1, 'main', 'claude', 'sonnet', 'cli-live-1', $2, 'active') RETURNING id",
        )
        .bind(live_agent)
        .bind(live_old.to_string_lossy().as_ref())
        .fetch_one(pool)
        .await
        .unwrap();
        let live_claude_old = claude_projects.join(encode_claude_project_dir(
            &std::fs::canonicalize(&live_old).unwrap(),
        ));
        tokio::fs::create_dir_all(&live_claude_old).await.unwrap();
        tokio::fs::write(live_claude_old.join("cli-live-1.jsonl"), "{}\n").await.unwrap();

        let repo = repos_dir.join("world");
        tokio::fs::create_dir_all(&repo).await.unwrap();
        let run_git = |dir: &std::path::Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .env_remove("GIT_CONFIG_GLOBAL")
                .current_dir(dir)
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).to_string()
        };
        run_git(&repo, &["init", "-q", "-b", "main"]);
        run_git(&repo, &["config", "user.email", "test@example.test"]);
        run_git(&repo, &["config", "user.name", "Test"]);
        tokio::fs::write(repo.join("README.md"), "init\n").await.unwrap();
        run_git(&repo, &["add", "README.md"]);
        run_git(&repo, &["commit", "-q", "-m", "init"]);

        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_tasks (user_id, title, status, assigned_agent_id)
             VALUES ($1, 'Legacy quest', 'in_progress', $2) RETURNING id",
        )
        .bind(owner)
        .bind(adopted_agent)
        .fetch_one(pool)
        .await
        .unwrap();
        let old_quest_dir = workspaces_dir.join(task_id.to_string());
        let old_tree = old_quest_dir.join("world");
        tokio::fs::create_dir_all(&old_quest_dir).await.unwrap();
        run_git(
            &repo,
            &["worktree", "add", "-q", "-b", "quest/legacy", old_tree.to_str().unwrap()],
        );
        tokio::fs::write(old_tree.join("unpushed.txt"), "wip\n").await.unwrap();
        run_git(&old_tree, &["add", "unpushed.txt"]);
        run_git(&old_tree, &["commit", "-q", "-m", "wip commit"]);
        tokio::fs::write(old_tree.join("dirty.txt"), "unsaved\n").await.unwrap();
        let quest_claude_old = claude_projects.join(encode_claude_project_dir(
            &std::fs::canonicalize(&old_tree).unwrap(),
        ));
        tokio::fs::create_dir_all(&quest_claude_old).await.unwrap();
        tokio::fs::write(quest_claude_old.join("cli-quest-1.jsonl"), "{}\n").await.unwrap();
        let quest_session: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_sessions (agent_id, role, backend, model, cli_session_id, task_id, working_dir, status)
             VALUES ($1, 'task', 'claude', 'sonnet', 'cli-quest-1', $2, $3, 'active') RETURNING id",
        )
        .bind(adopted_agent)
        .bind(task_id)
        .bind(old_tree.to_string_lossy().as_ref())
        .fetch_one(pool)
        .await
        .unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, workspaces_dir.join("agents").join("escape")).unwrap();
            std::os::unix::fs::symlink(&outside, workspaces_dir.join(Uuid::new_v4().to_string())).unwrap();
        }

        adopt_legacy_workspaces_with(&workspaces_dir, &runner_root, Some(&claude_projects), &store)
            .await
            .unwrap();
        adopt_legacy_workspaces_with(&workspaces_dir, &runner_root, Some(&claude_projects), &store)
            .await
            .unwrap();

        let adopted_new = runner_root
            .join("workspaces")
            .join("agents")
            .join(adopted_agent.to_string());
        assert_eq!(
            tokio::fs::read_to_string(adopted_new.join("notes.md")).await.unwrap(),
            "remember"
        );
        assert!(!adopted_old.exists());

        let live_new = runner_root.join("workspaces").join("agents").join(&live_slug);
        assert_eq!(
            tokio::fs::read_to_string(live_new.join("live.txt")).await.unwrap(),
            "active"
        );
        let live_claude_new = claude_projects.join(encode_claude_project_dir(
            &std::fs::canonicalize(&live_new).unwrap(),
        ));
        assert!(
            live_claude_new.join("cli-live-1.jsonl").exists(),
            "live main session Claude transcript stays resumable after move"
        );

        let new_tree = runner_root
            .join("workspaces")
            .join("tasks")
            .join(task_id.to_string())
            .join("world");
        assert!(!old_quest_dir.exists());
        assert_eq!(
            tokio::fs::read_to_string(new_tree.join("dirty.txt")).await.unwrap(),
            "unsaved\n"
        );
        let status = run_git(&new_tree, &["status", "--short"]);
        assert!(status.contains("dirty.txt"), "repaired worktree keeps git status working: {status}");
        let log = run_git(&new_tree, &["log", "-1", "--pretty=%s"]);
        assert_eq!(log.trim(), "wip commit");
        let quest_claude_new = claude_projects.join(encode_claude_project_dir(
            &std::fs::canonicalize(&new_tree).unwrap(),
        ));
        assert!(quest_claude_new.join("cli-quest-1.jsonl").exists());

        let discovered = crate::quest_storage::quest_folders(&crate::quest_storage::Layout::runner(&runner_root));
        assert!(
            discovered.iter().any(|folder| folder.id == task_id),
            "migrated quest folder is visible to Layout::runner disk sweeps"
        );

        assert!(
            !runner_root.join("workspaces").join("agents").join("escape").exists(),
            "symlinks are never migrated into runner workspaces"
        );
        assert!(outside.join("secret.txt").exists());

        let adopted_wd: String =
            sqlx::query_scalar("SELECT working_dir FROM agent_sessions WHERE id = $1")
                .bind(adopted_session)
                .fetch_one(pool)
                .await
                .unwrap();
        let live_wd: String =
            sqlx::query_scalar("SELECT working_dir FROM agent_sessions WHERE id = $1")
                .bind(live_session)
                .fetch_one(pool)
                .await
                .unwrap();
        let quest_wd: String =
            sqlx::query_scalar("SELECT working_dir FROM agent_sessions WHERE id = $1")
                .bind(quest_session)
                .fetch_one(pool)
                .await
                .unwrap();
        assert_eq!(adopted_wd, format!("agents/{adopted_agent}"));
        assert_eq!(live_wd, format!("agents/{live_slug}"));
        assert_eq!(quest_wd, format!("tasks/{task_id}/world"));

        let _ = tokio::fs::remove_dir_all(&base).await;
    }
}
