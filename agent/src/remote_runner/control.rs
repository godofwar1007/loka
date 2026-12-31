use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use loka_shared::platform::ipc::{connect_within, is_same_user, IpcListener, IpcStream};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, Notify};
use tracing::warn;
use uuid::Uuid;

use super::outbox::Outbox;
use super::held_leases;

pub(crate) const CONTROL_DIR_ENV: &str = "WORLD_RUNNER_CONTROL_DIR";
pub(crate) const VERSION_ENV: &str = "WORLD_RUNNER_VERSION";
pub(crate) const CONFIG_HASH_ENV: &str = "WORLD_RUNNER_CONFIG_HASH";
const SOCKET_PATH_MAX: usize = 100;
const MAX_REQUEST_BYTES: u64 = 4096;
const IO_TIMEOUT: Duration = Duration::from_secs(2);

const STATE_RUNNING: u8 = 0;
const STATE_DRAINING: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WorkerState {
    Running,
    Draining,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WorkerStatus {
    pub(crate) pid: u32,
    pub(crate) version: String,
    #[serde(default)]
    pub(crate) config_hash: String,
    pub(crate) state: WorkerState,
    pub(crate) active_leases: u32,
    pub(crate) started_at: u64,
}

#[derive(Debug, Deserialize)]
struct ControlRequest {
    op: String,
}

pub(crate) struct ControlHandle {
    pid: u32,
    version: String,
    config_hash: String,
    started_at: u64,
    state: AtomicU8,
    drain_notify: Notify,
    stop_tx: mpsc::Sender<()>,
    running: Arc<Mutex<BTreeMap<Uuid, String>>>,
    outbox: Outbox,
}

impl ControlHandle {
    pub(crate) fn new(
        version: String,
        config_hash: String,
        running: Arc<Mutex<BTreeMap<Uuid, String>>>,
        outbox: Outbox,
        stop_tx: mpsc::Sender<()>,
    ) -> Self {
        let started_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Self {
            pid: std::process::id(),
            version,
            config_hash,
            started_at,
            state: AtomicU8::new(STATE_RUNNING),
            drain_notify: Notify::new(),
            stop_tx,
            running,
            outbox,
        }
    }

    pub(crate) fn state(&self) -> WorkerState {
        if self.state.load(Ordering::Acquire) == STATE_DRAINING {
            WorkerState::Draining
        } else {
            WorkerState::Running
        }
    }

    pub(crate) fn is_draining(&self) -> bool {
        self.state() == WorkerState::Draining
    }

    pub(crate) fn request_drain(&self) {
        self.state.store(STATE_DRAINING, Ordering::Release);
        self.drain_notify.notify_waiters();
    }

    pub(crate) async fn drain_requested(&self) {
        let notified = self.drain_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.is_draining() {
            return;
        }
        notified.await;
    }

    pub(crate) fn status(&self) -> WorkerStatus {
        let active_leases = held_leases(&self.running, &self.outbox).len() as u32;
        WorkerStatus {
            pid: self.pid,
            version: self.version.clone(),
            config_hash: self.config_hash.clone(),
            state: self.state(),
            active_leases,
            started_at: self.started_at,
        }
    }

    async fn request_stop(&self) {
        let _ = self.stop_tx.try_send(());
    }
}

pub(crate) struct ControlGuard {
    socket: PathBuf,
    task: tokio::task::JoinHandle<()>,
}

impl ControlGuard {
    #[cfg(test)]
    pub(crate) fn socket(&self) -> &Path {
        &self.socket
    }
}

impl Drop for ControlGuard {
    fn drop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_file(&self.socket);
    }
}

pub(crate) fn control_dir(root: &Path) -> std::io::Result<PathBuf> {
    if let Some(dir) = std::env::var_os(CONTROL_DIR_ENV).filter(|v| !v.is_empty()) {
        let dir = PathBuf::from(dir);
        ensure_private_dir(&dir)?;
        return Ok(dir);
    }
    control_dir_for(root, &std::env::temp_dir())
}

pub(crate) fn control_dir_for(root: &Path, temp: &Path) -> std::io::Result<PathBuf> {
    let direct = root.join("workers");
    let sample = direct.join("99999999.sock");
    let dir = if sample.as_os_str().len() <= SOCKET_PATH_MAX {
        direct
    } else {
        short_control_dir(temp, &direct)
    };
    ensure_private_dir(&dir)?;
    Ok(dir)
}

fn short_control_dir(temp: &Path, key: &Path) -> PathBuf {
    let hash = key
        .to_string_lossy()
        .bytes()
        .fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    temp.join(format!("loka-w-{:012x}", hash & 0xffff_ffff_ffff))
}

fn ensure_private_dir(path: &Path) -> std::io::Result<()> {
    loka_shared::platform::create_dir_with_private_acl(path)?;
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}


pub(crate) fn start_in_dir(dir: PathBuf, handle: Arc<ControlHandle>) -> Result<ControlGuard> {
    ensure_private_dir(&dir)?;
    let socket = dir.join(format!("{}.sock", handle.pid));
    let _ = std::fs::remove_file(&socket);
    let listener = IpcListener::bind(&socket)
        .with_context(|| format!("could not open runner control socket {}", socket.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
    }
    let task = tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let handle = handle.clone();
                    tokio::spawn(async move {
                        if let Err(error) = answer(stream, handle).await {
                            warn!(error = %format!("{error:#}"), "Runner control socket request failed");
                        }
                    });
                }
                Err(error) => {
                    warn!(error = %format!("{error:#}"), "Runner control socket accept failed");
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
        }
    });
    Ok(ControlGuard { socket, task })
}

async fn answer(stream: IpcStream, handle: Arc<ControlHandle>) -> Result<()> {
    if !is_same_user(&stream).context("runner control peer has no credentials")? {
        anyhow::bail!("runner control peer uid mismatch");
    }
    let (reader, mut writer) = stream.into_split();
    let mut line = String::new();
    tokio::time::timeout(
        IO_TIMEOUT,
        BufReader::new(reader.take(MAX_REQUEST_BYTES)).read_line(&mut line),
    )
    .await
    .context("runner control request timed out")??;
    let request: ControlRequest = serde_json::from_str(line.trim()).context("invalid runner control request")?;
    match request.op.as_str() {
        "status" => {}
        "drain" => handle.request_drain(),
        "stop" => handle.request_stop().await,
        other => anyhow::bail!("unknown runner control op {other}"),
    }
    let mut reply = serde_json::to_vec(&handle.status())?;
    reply.push(b'\n');
    tokio::time::timeout(IO_TIMEOUT, writer.write_all(&reply))
        .await
        .context("runner control reply timed out")??;
    let _ = writer.shutdown().await;
    Ok(())
}

pub(crate) fn other_live_workers(dir: &Path, self_pid: u32) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    let own_name = format!("{self_pid}.sock");
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("sock") {
            continue;
        }
        if path.file_name().and_then(|name| name.to_str()) == Some(own_name.as_str()) {
            continue;
        }
        if query_worker_sync(&path).is_some() {
            return true;
        }
    }
    false
}

pub(crate) fn query_worker_sync(socket: &Path) -> Option<WorkerStatus> {
    send_control_sync(socket, "status")
}

pub(crate) fn send_control_sync(socket: &Path, op: &str) -> Option<WorkerStatus> {
    use std::io::{BufRead, BufReader as StdBufReader, Write};
    let mut stream = connect_within(socket, Duration::from_millis(500)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let body = format!("{{\"op\":\"{op}\"}}\n");
    stream.write_all(body.as_bytes()).ok()?;
    let mut line = String::new();
    StdBufReader::new(stream).read_line(&mut line).ok()?;
    serde_json::from_str(line.trim()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote_runner::outbox::{Batch, Deliver, Sent};
    use futures_util::future::BoxFuture;

    struct NoopDeliver;
    impl Deliver for NoopDeliver {
        fn deliver<'a>(&'a self, _lease_id: Uuid, _batch: &'a Batch) -> BoxFuture<'a, Sent> {
            Box::pin(async { Sent::Delivered })
        }
    }

    #[tokio::test]
    async fn control_socket_reports_status_active_leases_and_drain_transition() {
        let short = if cfg!(unix) { crate::cli::SHORT_TEMP_ROOT.into() } else { std::env::temp_dir() };
        let dir = short.join(format!("loka-ctrl-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let running = Arc::new(Mutex::new(BTreeMap::new()));
        let outbox = Outbox::open(&dir, Arc::new(NoopDeliver)).unwrap();
        let (stop_tx, mut stop_rx) = mpsc::channel(1);
        let handle = Arc::new(ControlHandle::new(
            "0.7.0".to_string(),
            "cfg-abc".to_string(),
            running.clone(),
            outbox,
            stop_tx,
        ));
        let guard = start_in_dir(dir.join("workers"), handle.clone()).unwrap();
        let sock = guard.socket().to_path_buf();

        let status = tokio::task::spawn_blocking({
            let sock = sock.clone();
            move || query_worker_sync(&sock)
        })
        .await
        .unwrap()
        .expect("live control socket responds");
        assert_eq!(status.pid, std::process::id());
        assert_eq!(status.version, "0.7.0");
        assert_eq!(status.config_hash, "cfg-abc");
        assert_eq!(status.state, WorkerState::Running);
        assert_eq!(status.active_leases, 0);

        let lease = Uuid::new_v4();
        running.lock().unwrap().insert(lease, "tasks/t1".to_string());
        let busy_status = tokio::task::spawn_blocking({
            let sock = sock.clone();
            move || query_worker_sync(&sock)
        })
        .await
        .unwrap()
        .expect("busy status responds");
        assert_eq!(busy_status.active_leases, 1);

        let drained = tokio::task::spawn_blocking({
            let sock = sock.clone();
            move || send_control_sync(&sock, "drain")
        })
        .await
        .unwrap()
        .expect("drain reply responds");
        assert_eq!(drained.state, WorkerState::Draining);
        assert_eq!(drained.active_leases, 1);
        assert!(handle.is_draining());

        let stopped = tokio::task::spawn_blocking({
            let sock = sock.clone();
            move || send_control_sync(&sock, "stop")
        })
        .await
        .unwrap()
        .expect("stop reply responds");
        assert_eq!(stopped.state, WorkerState::Draining);
        assert!(stop_rx.try_recv().is_ok());

        drop(guard);
        assert!(!sock.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_caller_whose_user_is_unknown_controls_nothing() {
        let dir = std::env::temp_dir().join(format!("loka-ctrl-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let (stop_tx, mut stop_rx) = mpsc::channel(1);
        let outbox = Outbox::open(&dir, Arc::new(NoopDeliver)).unwrap();
        let handle = Arc::new(ControlHandle::new("0.7.0".into(), "cfg".into(), Arc::default(), outbox, stop_tx));
        let listener = IpcListener::bind(dir.join("1.sock")).unwrap();
        for op in ["drain", "stop"] {
            let unknown = IpcStream::connect(dir.join("1.sock")).await.unwrap();
            let (mut asks, _) = listener.accept().await.unwrap();
            asks.write_all(format!("{{\"op\":\"{op}\"}}\n").as_bytes()).await.unwrap();
            let error = answer(unknown, handle.clone()).await.unwrap_err();
            assert!(error.to_string().contains("uid mismatch"), "{op}: {error:#}");
        }
        assert!(!handle.is_draining() && stop_rx.try_recv().is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_worker_that_no_longer_answers_is_given_up_on_soon() {
        let dir = std::env::temp_dir().join(format!("loka-ctrl-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("1.sock");
        let _stuck = IpcListener::bind(&sock).unwrap();
        for query in 0..3 {
            let asked = std::time::Instant::now();
            assert_eq!(query_worker_sync(&sock), None);
            assert!(asked.elapsed() < Duration::from_secs(3), "query {query} took {:?}", asked.elapsed());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
