use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use uuid::Uuid;

use std::sync::Arc;
use crate::runner_transport::RunnerTransport;

const KEEP_FOR: Duration = Duration::from_secs(24 * 3600);

pub(super) fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .ok()
            .filter(|m| m.is_file())
            .and_then(|m| m.modified().ok())
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|age| age > KEEP_FOR);
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

const CANVAS_FILE_TOOLS: [&str; 2] = ["create_canvas", "canvas_add_items"];
const MAX_CANVAS_FILES: usize = 24;

fn item_files(request: &Value) -> bool {
    request
        .pointer("/params/arguments/items")
        .and_then(Value::as_array)
        .is_some_and(|items| items.iter().any(|item| item.get("file").and_then(Value::as_str).is_some_and(|f| !f.trim().is_empty())))
}

pub(super) fn wants_files(request: &Value) -> bool {
    if request.get("method").and_then(Value::as_str) != Some("tools/call") {
        return false;
    }
    match request.pointer("/params/name").and_then(Value::as_str) {
        Some("show_media") => request.pointer("/params/arguments/files").and_then(Value::as_array).is_some_and(|files| !files.is_empty()),
        Some(name) => CANVAS_FILE_TOOLS.contains(&name) && item_files(request),
        None => false,
    }
}

pub(super) fn wants_upload(request: &Value) -> bool {
    request.get("method").and_then(Value::as_str) == Some("tools/call") && request.pointer("/params/name").and_then(Value::as_str) == Some("get_upload")
}

pub(super) fn upload_id(request: &Value) -> Result<Uuid, String> {
    let raw = request.pointer("/params/arguments/upload_id").and_then(Value::as_str).unwrap_or("").trim();
    raw.trim_start_matches("upload:").parse().map_err(|_| format!("{raw:?} is not an upload id"))
}

pub(super) fn answer(request: &Value, text: String) -> Value {
    json!({ "jsonrpc": "2.0", "id": request.get("id").cloned().unwrap_or(Value::Null), "result": { "content": [{ "type": "text", "text": text }] } })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MediaRoots {
    pub(crate) work: PathBuf,
    pub(crate) upload_dir: Option<PathBuf>,
    pub(crate) extra: Vec<PathBuf>,
}

impl MediaRoots {
    #[cfg(test)]
    pub(crate) fn work_only(work: PathBuf) -> Self {
        Self { work, upload_dir: None, extra: Vec::new() }
    }
    fn all_roots(&self) -> impl Iterator<Item = (&PathBuf, bool)> {
        std::iter::once((&self.work, false))
            .chain(self.upload_dir.iter().map(|root| (root, false)))
            .chain(self.extra.iter().map(|root| (root, true)))
    }
}

pub(super) async fn save_upload(api: &dyn RunnerTransport, lease_id: Uuid, token: &str, roots: &MediaRoots, request: &Value) -> Result<String, String> {
    let id = upload_id(request)?;
    let dir = roots.upload_dir.as_deref().ok_or_else(|| "this job has no media folder to save into: get_upload works only in quests on your owner's own device, not on cloud runners".to_string())?;
    let fetched = api.fetch_upload(lease_id, token, id).await?;
    if fetched.bytes.len() > loka_shared::media::MAX_VIDEO {
        return Err(format!("the upload is larger than {} MB", loka_shared::media::MAX_VIDEO / (1024 * 1024)));
    }
    let name = loka_shared::media::attachment_file_name(id, &fetched.name, &fetched.mime);
    let path = dir.join(&name);
    if path.parent() != Some(dir) {
        return Err("the upload name is not usable".into());
    }
    tokio::fs::write(&path, &fetched.bytes).await.map_err(|e| format!("could not save the upload: {e}"))?;
    Ok(format!("Saved {} ({}, {} bytes) to {}", fetched.name, fetched.mime, fetched.bytes.len(), path.display()))
}

pub(super) fn refusal(request: &Value, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": request.get("id").cloned().unwrap_or(Value::Null), "result": {
        "content": [{ "type": "text", "text": message }], "isError": true
    }})
}

fn expand_tilde(raw: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    if raw == "~" || raw.starts_with("~/") {
        let home = home.ok_or_else(|| format!("{raw} cannot be expanded without HOME"))?;
        let rest = raw.strip_prefix("~/").unwrap_or("");
        Ok(home.join(rest))
    } else {
        Ok(PathBuf::from(raw))
    }
}

pub(super) fn resolve(raw: &str, roots: &MediaRoots) -> Result<PathBuf, String> {
    let home = loka_shared::platform::home_dir().filter(|h| !h.is_empty()).map(PathBuf::from);
    resolve_with_home(raw, roots, home.as_deref())
}

fn canonical_root(root: &Path, check_outputs_ancestors: bool) -> Option<PathBuf> {
    let meta = std::fs::symlink_metadata(root).ok()?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return None;
    }
    if check_outputs_ancestors {
        let mut cursor = root.parent();
        for _ in 0..2 {
            let Some(parent) = cursor else {
                break;
            };
            let name = parent.file_name().and_then(|n| n.to_str());
            if matches!(name, Some("outputs" | "Loka")) {
                if std::fs::symlink_metadata(parent).ok()?.file_type().is_symlink() {
                    return None;
                }
            } else {
                break;
            }
            cursor = parent.parent();
        }
    }
    root.canonicalize().ok()
}

pub(super) fn resolve_with_home(raw: &str, roots: &MediaRoots, home: Option<&Path>) -> Result<PathBuf, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("file path is empty".into());
    }
    let expanded = expand_tilde(raw, home)?;
    if expanded.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(format!("{raw} is outside your allowed folders (path traversal '..' is not allowed)"));
    }
    let candidate = if expanded.is_absolute() {
        expanded
    } else {
        roots.work.join(expanded)
    };
    let real = candidate.canonicalize().map_err(|_| format!("{raw} does not exist"))?;
    let inside = roots
        .all_roots()
        .filter_map(|(root, check_outputs_ancestors)| canonical_root(root, check_outputs_ancestors))
        .any(|root| real.starts_with(&root));
    if !inside {
        return Err(format!("{raw} is outside your allowed folders (work folder, assigned outputs folder, private temp folder, and browser/screen media folder)"));
    }
    let meta = std::fs::metadata(&real).map_err(|_| format!("{raw} cannot be read"))?;
    if !meta.is_file() {
        return Err(format!("{raw} is not a file"));
    }
    if meta.len() > loka_shared::media::MAX_VIDEO as u64 {
        return Err(format!("{raw} is larger than {} MB", loka_shared::media::MAX_VIDEO / (1024 * 1024)));
    }
    Ok(real)
}

type LeaseUploads = HashMap<[u8; 32], Uuid>;
static UPLOAD_CACHE: LazyLock<Mutex<HashMap<Uuid, LeaseUploads>>> = LazyLock::new(Default::default);

pub(super) fn drop_lease_cache(lease_id: Uuid) {
    if let Ok(mut cache) = UPLOAD_CACHE.lock() {
        cache.remove(&lease_id);
    }
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_ref());
    out
}

struct PreparedFile {
    name: String,
    bytes: Vec<u8>,
    hash: [u8; 32],
}

const MAX_CONCURRENT_UPLOADS: usize = 6;

async fn preflight_file(raw: &str, roots: &MediaRoots) -> Result<PreparedFile, String> {
    let raw = raw.to_string();
    let roots = roots.clone();
    let path = tokio::task::spawn_blocking(move || resolve(&raw, &roots))
        .await
        .map_err(|_| "file check failed".to_string())??;
    let bytes = tokio::fs::read(&path).await.map_err(|_| format!("{} cannot be read", path.display()))?;
    let display = path.display().to_string();
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
    let (bytes, hash) = tokio::task::spawn_blocking(move || {
        loka_shared::media::checked(&bytes).map_err(|e| format!("{display}: {e}"))?;
        let hash = sha256(&bytes);
        Ok::<_, String>((bytes, hash))
    })
    .await
    .map_err(|_| "file check failed".to_string())??;
    Ok(PreparedFile { name, bytes, hash })
}

fn cached_upload(lease_id: Uuid, hash: &[u8; 32]) -> Option<Uuid> {
    UPLOAD_CACHE.lock().ok()?.get(&lease_id)?.get(hash).copied()
}

fn remember_upload(lease_id: Uuid, hash: [u8; 32], id: Uuid) {
    if let Ok(mut cache) = UPLOAD_CACHE.lock() {
        cache.entry(lease_id).or_default().insert(hash, id);
    }
}

fn evict_uploads(lease_id: Uuid, entries: &[([u8; 32], Uuid)]) {
    if let Ok(mut cache) = UPLOAD_CACHE.lock() {
        if let Some(map) = cache.get_mut(&lease_id) {
            for (hash, id) in entries {
                if map.get(hash) == Some(id) {
                    map.remove(hash);
                }
            }
        }
    }
}

async fn upload_prepared(api: &dyn RunnerTransport, lease_id: Uuid, token: &str, file: &PreparedFile) -> Result<(Uuid, bool), String> {
    if let Some(existing) = cached_upload(lease_id, &file.hash) {
        return Ok((existing, false));
    }
    let id = api.upload_media(lease_id, token, &file.name, &file.bytes).await?;
    remember_upload(lease_id, file.hash, id);
    Ok((id, true))
}

async fn upload_batch(
    api: &Arc<dyn RunnerTransport>,
    lease_id: Uuid,
    token: &str,
    prepared: Vec<(usize, PreparedFile)>,
) -> Result<(Vec<(usize, Uuid)>, Vec<([u8; 32], Uuid)>), String> {
    let mut unique: Vec<PreparedFile> = Vec::new();
    let mut indices_by_hash: HashMap<[u8; 32], Vec<usize>> = HashMap::new();
    for (index, file) in prepared {
        let hash = file.hash;
        let entry = indices_by_hash.entry(hash).or_default();
        if entry.is_empty() {
            unique.push(file);
        }
        entry.push(index);
    }
    let limiter = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_UPLOADS));
    let mut tasks = tokio::task::JoinSet::new();
    for file in unique {
        let permit = limiter.clone().acquire_owned().await.map_err(|_| "upload cancelled".to_string())?;
        let api = api.clone();
        let token = token.to_string();
        tasks.spawn(async move {
            let _permit = permit;
            let hash = file.hash;
            upload_prepared(api.as_ref(), lease_id, &token, &file).await.map(|(id, created)| (hash, id, created))
        });
    }
    let mut fresh = Vec::new();
    let mut resolved = Vec::new();
    let mut first_err = None;
    while let Some(joined) = tasks.join_next().await {
        match joined {
            Ok(Ok((hash, id, created))) => {
                if created {
                    fresh.push((hash, id));
                }
                if let Some(indices) = indices_by_hash.remove(&hash) {
                    for index in indices {
                        resolved.push((index, id));
                    }
                }
            }
            Ok(Err(err)) => {
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
            Err(_) => {
                if first_err.is_none() {
                    first_err = Some("upload task failed".to_string());
                }
            }
        }
    }
    if let Some(err) = first_err {
        rollback_fresh(api.as_ref(), lease_id, token, &fresh).await;
        return Err(err);
    }
    resolved.sort_by_key(|(index, _)| *index);
    Ok((resolved, fresh))
}

pub(super) async fn rollback_fresh(api: &dyn RunnerTransport, lease_id: Uuid, token: &str, fresh: &[([u8; 32], Uuid)]) {
    if fresh.is_empty() {
        return;
    }
    let ids: Vec<Uuid> = fresh.iter().map(|(_, id)| *id).collect();
    if api.rollback_media(lease_id, token, &ids).await {
        evict_uploads(lease_id, fresh);
    }
}

pub(super) fn mcp_call_failed(body: &[u8]) -> bool {
    let Ok(parsed) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    parsed.get("error").is_some_and(|e| !e.is_null())
        || parsed.pointer("/result/isError").and_then(Value::as_bool) == Some(true)
}

async fn upload_item_files(api: &Arc<dyn RunnerTransport>, lease_id: Uuid, token: &str, roots: &MediaRoots, request: &mut Value) -> Result<Vec<([u8; 32], Uuid)>, String> {
    let Some(items) = request.pointer("/params/arguments/items").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    if items.iter().filter(|item| item.get("file").is_some()).count() > MAX_CANVAS_FILES {
        return Err(format!("place at most {MAX_CANVAS_FILES} files at a time"));
    }
    let mut prepared: Vec<(usize, PreparedFile)> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let Some(fields) = item.as_object() else { continue };
        let Some(file) = fields.get("file") else { continue };
        let file = file.as_str().ok_or_else(|| "file is a path".to_string())?;
        prepared.push((index, preflight_file(file, roots).await?));
    }
    let (resolved_ids, fresh) = upload_batch(api, lease_id, token, prepared).await?;
    if let Some(items) = request.pointer_mut("/params/arguments/items").and_then(Value::as_array_mut) {
        for (index, id) in resolved_ids {
            if let Some(fields) = items.get_mut(index).and_then(Value::as_object_mut) {
                fields.remove("file");
                fields.insert("upload_id".into(), Value::String(id.to_string()));
            }
        }
    }
    Ok(fresh)
}

pub(super) async fn upload_files(api: &Arc<dyn RunnerTransport>, lease_id: Uuid, token: &str, roots: &MediaRoots, request: &mut Value) -> Result<Vec<([u8; 32], Uuid)>, String> {
    if request.pointer("/params/name").and_then(Value::as_str) != Some("show_media") {
        return upload_item_files(api, lease_id, token, roots, request).await;
    }
    let files: Vec<String> = request
        .pointer("/params/arguments/files")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).map(String::from).collect())
        .unwrap_or_default();
    if files.len() > loka_shared::media::MAX_PER_CALL {
        return Err(format!("show at most {} at a time", loka_shared::media::MAX_PER_CALL));
    }
    let mut prepared = Vec::with_capacity(files.len());
    for (index, file) in files.iter().enumerate() {
        prepared.push((index, preflight_file(file, roots).await?));
    }
    let (resolved, fresh) = upload_batch(api, lease_id, token, prepared).await?;
    let ids: Vec<Value> = resolved.into_iter().map(|(_, id)| Value::String(id.to_string())).collect();
    let Some(args) = request.pointer_mut("/params/arguments").and_then(Value::as_object_mut) else {
        rollback_fresh(api.as_ref(), lease_id, token, &fresh).await;
        return Err("show_media needs arguments".into());
    };
    args.remove("files");
    let mut all = args.get("upload_ids").and_then(Value::as_array).cloned().unwrap_or_default();
    all.extend(ids);
    args.insert("upload_ids".into(), Value::Array(all));
    Ok(fresh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_must_stay_inside_the_job_roots() {
        let base = std::env::temp_dir().join(format!("loka-media-test-{}", Uuid::new_v4().simple()));
        let home = base.join("home");
        let work = base.join("work");
        let shots = base.join("media");
        let outputs = home.join("Loka").join("outputs").join("astra");
        let other_outputs = home.join("Loka").join("outputs").join("other");
        let private_tmp = base.join("loka-q-1234");
        let ssh = home.join(".ssh");
        let config = home.join(".config");
        for dir in [&work, &shots, &outputs, &other_outputs, &private_tmp, &ssh, &config] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(work.join("a.png"), b"x").unwrap();
        std::fs::write(shots.join("b.png"), b"x").unwrap();
        std::fs::write(outputs.join("chart.png"), b"x").unwrap();
        std::fs::write(other_outputs.join("other.png"), b"x").unwrap();
        std::fs::write(private_tmp.join("frame.png"), b"x").unwrap();
        std::fs::write(ssh.join("id_rsa"), b"x").unwrap();
        std::fs::write(config.join("secret.png"), b"x").unwrap();
        std::fs::write(base.join("secret.png"), b"x").unwrap();
        #[cfg(unix)]
        for (target, link) in [(base.join("secret.png"), work.join("link.png")), (ssh.join("id_rsa"), outputs.join("escape.png")), (config.join("secret.png"), private_tmp.join("escape.png"))] {
            std::os::unix::fs::symlink(target, link).unwrap();
        }
        crate::cli::link_folder(&ssh, &outputs.join("escape"));
        crate::cli::link_folder(&config, &private_tmp.join("escape"));
        let roots = MediaRoots {
            work: work.clone(),
            upload_dir: Some(shots.clone()),
            extra: vec![outputs.clone(), private_tmp.clone()],
        };
        assert!(resolve_with_home("a.png", &roots, Some(&home)).is_ok());
        assert!(resolve_with_home(shots.join("b.png").to_str().unwrap(), &roots, Some(&home)).is_ok());
        assert!(resolve_with_home(outputs.join("chart.png").to_str().unwrap(), &roots, Some(&home)).is_ok());
        assert!(resolve_with_home("~/Loka/outputs/astra/chart.png", &roots, Some(&home)).is_ok());
        assert!(resolve_with_home(private_tmp.join("frame.png").to_str().unwrap(), &roots, Some(&home)).is_ok());
        assert!(resolve_with_home("../secret.png", &roots, Some(&home)).is_err());
        assert!(resolve_with_home("~/Loka/outputs/astra/../other/other.png", &roots, Some(&home)).is_err());
        assert!(resolve_with_home("~/Loka/outputs/other/other.png", &roots, Some(&home)).is_err());
        assert!(resolve_with_home("link.png", &roots, Some(&home)).is_err());
        assert!(resolve_with_home(outputs.join("escape.png").to_str().unwrap(), &roots, Some(&home)).is_err());
        assert!(resolve_with_home(private_tmp.join("escape.png").to_str().unwrap(), &roots, Some(&home)).is_err());
        assert!(resolve_with_home(outputs.join("escape").join("id_rsa").to_str().unwrap(), &roots, Some(&home)).is_err());
        assert!(resolve_with_home(private_tmp.join("escape").join("secret.png").to_str().unwrap(), &roots, Some(&home)).is_err());
        assert!(resolve_with_home("~/.ssh/id_rsa", &roots, Some(&home)).is_err());
        assert!(resolve_with_home("~/.config/secret.png", &roots, Some(&home)).is_err());
        assert!(resolve_with_home(base.join("secret.png").to_str().unwrap(), &roots, Some(&home)).is_err());
        assert!(resolve_with_home("missing.png", &roots, Some(&home)).is_err());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn get_upload_calls_are_recognised_and_their_ids_checked() {
        let call = |name: &str, args: Value| json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": args } });
        let id = Uuid::new_v4();
        assert!(wants_upload(&call("get_upload", json!({ "upload_id": id.to_string() }))));
        assert!(!wants_upload(&call("show_media", json!({ "upload_id": id.to_string() }))));
        assert!(!wants_upload(&json!({ "method": "tools/list", "params": { "name": "get_upload" } })));
        assert_eq!(upload_id(&call("get_upload", json!({ "upload_id": id.to_string() }))), Ok(id));
        assert_eq!(upload_id(&call("get_upload", json!({ "upload_id": format!("upload:{id}") }))), Ok(id));
        assert!(upload_id(&call("get_upload", json!({ "upload_id": "../../etc/passwd" }))).is_err());
        assert!(upload_id(&call("get_upload", json!({}))).is_err());
    }

    #[test]
    fn only_show_media_with_files_is_handled() {
        let call = |args: Value| json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "show_media", "arguments": args } });
        assert!(wants_files(&call(json!({ "files": ["a.png"] }))));
        assert!(!wants_files(&call(json!({ "urls": ["https://x.test/a.png"] }))));
        assert!(!wants_files(&json!({ "method": "tools/call", "params": { "name": "list_tasks", "arguments": { "files": ["a"] } } })));
        let canvas = |name: &str, items: Value| json!({ "method": "tools/call", "params": { "name": name, "arguments": { "items": items } } });
        assert!(wants_files(&canvas("canvas_add_items", json!([{ "kind": "image", "file": "a.png" }]))));
        assert!(wants_files(&canvas("create_canvas", json!([{ "kind": "note", "text": "x" }, { "kind": "model", "file": "m.glb" }]))));
        assert!(!wants_files(&canvas("canvas_add_items", json!([{ "kind": "note", "text": "x" }]))));
        assert!(!wants_files(&canvas("canvas_update_items", json!([{ "id": "a", "file": "a.png" }]))));
    }

    #[test]
    fn detects_mcp_error_and_manages_lease_upload_cache() {
        assert!(mcp_call_failed(br#"{"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"bad"}}"#));
        assert!(mcp_call_failed(br#"{"jsonrpc":"2.0","id":1,"result":{"isError":true,"content":[{"type":"text","text":"bad"}]}}"#));
        assert!(!mcp_call_failed(br#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"ok"}]}}"#));
        assert!(!mcp_call_failed(b"not-json"));

        let lease = Uuid::new_v4();
        let hash = sha256(b"fake-png");
        let id = Uuid::new_v4();
        assert_eq!(cached_upload(lease, &hash), None);
        remember_upload(lease, hash, id);
        assert_eq!(cached_upload(lease, &hash), Some(id));
        evict_uploads(lease, &[(hash, id)]);
        assert_eq!(cached_upload(lease, &hash), None);
        remember_upload(lease, hash, id);
        drop_lease_cache(lease);
        assert_eq!(cached_upload(lease, &hash), None);
    }

    #[tokio::test]
    async fn preflight_dedup_and_partial_rollback_avoid_quota_burn() {
        use axum::{routing::post, Json, Router};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let uploads = Arc::new(AtomicUsize::new(0));
        let rollbacks = Arc::new(Mutex::new(Vec::<Uuid>::new()));
        let fail_on = Arc::new(AtomicUsize::new(0));

        let up_count = uploads.clone();
        let fail_at = fail_on.clone();
        let rb_ids = rollbacks.clone();
        let app = Router::new()
            .route(
                "/api/runner/leases/{lease_id}/media",
                post(move || {
                    let up_count = up_count.clone();
                    let fail_at = fail_at.clone();
                    async move {
                        let n = up_count.fetch_add(1, Ordering::SeqCst) + 1;
                        if fail_at.load(Ordering::SeqCst) == n {
                            return (axum::http::StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "message": "boom" })));
                        }
                        (axum::http::StatusCode::CREATED, Json(json!({ "id": Uuid::new_v4(), "mime": "image/png", "name": "a.png" })))
                    }
                }),
            )
            .route(
                "/api/runner/leases/{lease_id}/media/rollback",
                post(move |Json(body): Json<Value>| {
                    let rb_ids = rb_ids.clone();
                    async move {
                        let ids: Vec<Uuid> = body["ids"].as_array().unwrap().iter().filter_map(|v| v.as_str()?.parse().ok()).collect();
                        rb_ids.lock().unwrap().extend(ids);
                        (axum::http::StatusCode::OK, Json(json!({ "rolled_back": 1 })))
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let api: Arc<dyn RunnerTransport> = Arc::new(crate::runner_transport::HttpRunnerTransport {
            client: reqwest::Client::new(),
            stream_client: reqwest::Client::new(),
            base_url: format!("http://{addr}"),
            runner_id: Uuid::new_v4(),
            token: "runner-tok".into(),
        });
        let dir = std::env::temp_dir().join(format!("loka-media-preflight-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ok1.png"), b"\x89PNG\r\n\x1a\nfirst").unwrap();
        std::fs::write(dir.join("ok1_copy.png"), b"\x89PNG\r\n\x1a\nfirst").unwrap();
        std::fs::write(dir.join("ok2.png"), b"\x89PNG\r\n\x1a\nsecond").unwrap();
        std::fs::write(dir.join("bad.txt"), b"not an image").unwrap();
        let roots = MediaRoots::work_only(dir.clone());
        let lease = Uuid::new_v4();

        let mut bad_req = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "create_canvas", "arguments": { "title": "T", "items": [
                { "kind": "image", "file": "ok1.png" },
                { "kind": "image", "file": "bad.txt" }
            ] } }
        });
        assert!(upload_files(&api, lease, "mcp", &roots, &mut bad_req).await.is_err());
        assert_eq!(uploads.load(Ordering::SeqCst), 0, "preflight must reject before uploading any file");

        let mut dup_req = json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "create_canvas", "arguments": { "title": "T", "items": [
                { "kind": "image", "file": "ok1.png" },
                { "kind": "image", "file": "ok1_copy.png" }
            ] } }
        });
        let fresh = upload_files(&api, lease, "mcp", &roots, &mut dup_req).await.unwrap();
        assert_eq!(uploads.load(Ordering::SeqCst), 1, "identical content must upload once per lease");
        assert_eq!(fresh.len(), 1);
        let items = dup_req["params"]["arguments"]["items"].as_array().unwrap();
        assert_eq!(items[0]["upload_id"], items[1]["upload_id"]);

        rollback_fresh(api.as_ref(), lease, "mcp", &fresh).await;
        assert_eq!(rollbacks.lock().unwrap().len(), 1);

        fail_on.store(3, Ordering::SeqCst);
        let mut partial_req = json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "create_canvas", "arguments": { "title": "T", "items": [
                { "kind": "image", "file": "ok1.png" },
                { "kind": "image", "file": "ok2.png" }
            ] } }
        });
        assert!(upload_files(&api, lease, "mcp", &roots, &mut partial_req).await.is_err());
        assert_eq!(rollbacks.lock().unwrap().len(), 2, "partial upload failure must roll back first upload");

        drop_lease_cache(lease);
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn show_media_and_canvas_add_items_upload_from_outputs_and_private_tmpdir() {
        use axum::{routing::post, Json, Router};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let uploads = Arc::new(AtomicUsize::new(0));
        let up_count = uploads.clone();
        let app = Router::new().route(
            "/api/runner/leases/{lease_id}/media",
            post(move || {
                let up_count = up_count.clone();
                async move {
                    up_count.fetch_add(1, Ordering::SeqCst);
                    (axum::http::StatusCode::CREATED, Json(json!({ "id": Uuid::new_v4(), "mime": "image/png", "name": "ok.png" })))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let api: Arc<dyn RunnerTransport> = Arc::new(crate::runner_transport::HttpRunnerTransport {
            client: reqwest::Client::new(),
            stream_client: reqwest::Client::new(),
            base_url: format!("http://{addr}"),
            runner_id: Uuid::new_v4(),
            token: "runner-tok".into(),
        });
        let base = std::env::temp_dir().join(format!("loka-media-outputs-{}", Uuid::new_v4().simple()));
        let work = base.join("work");
        let outputs = base.join("Loka").join("outputs").join("neon");
        let private_tmp = base.join("loka-q-9999");
        let sensitive = base.join(".ssh");
        for dir in [&work, &outputs, &private_tmp, &sensitive] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let out_png = outputs.join("render.png");
        let tmp_png = private_tmp.join("capture.png");
        let ssh_png = sensitive.join("leak.png");
        std::fs::write(&out_png, b"\x89PNG\r\n\x1a\nrender").unwrap();
        std::fs::write(&tmp_png, b"\x89PNG\r\n\x1a\ncapture").unwrap();
        std::fs::write(&ssh_png, b"\x89PNG\r\n\x1a\nsecret").unwrap();
        let roots = MediaRoots {
            work: work.clone(),
            upload_dir: None,
            extra: vec![outputs.clone(), private_tmp.clone()],
        };
        let lease = Uuid::new_v4();

        let mut show_req = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "show_media", "arguments": {
                "files": [out_png.to_str().unwrap(), tmp_png.to_str().unwrap()]
            } }
        });
        let fresh = upload_files(&api, lease, "mcp", &roots, &mut show_req).await.unwrap();
        assert_eq!(fresh.len(), 2);
        assert_eq!(show_req["params"]["arguments"]["upload_ids"].as_array().unwrap().len(), 2);

        let mut canvas_req = json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "canvas_add_items", "arguments": { "canvas": "report:abc", "items": [
                { "kind": "image", "file": out_png.to_str().unwrap() },
                { "kind": "image", "file": tmp_png.to_str().unwrap() }
            ] } }
        });
        upload_files(&api, lease, "mcp", &roots, &mut canvas_req).await.unwrap();
        let items = canvas_req["params"]["arguments"]["items"].as_array().unwrap();
        assert!(items[0].get("upload_id").is_some() && items[0].get("file").is_none());
        assert!(items[1].get("upload_id").is_some() && items[1].get("file").is_none());

        let mut bad_show = json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "show_media", "arguments": { "files": [ssh_png.to_str().unwrap()] } }
        });
        assert!(upload_files(&api, lease, "mcp", &roots, &mut bad_show).await.is_err());

        let mut bad_canvas = json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": { "name": "canvas_add_items", "arguments": { "canvas": "report:abc", "items": [
                { "kind": "image", "file": "../.ssh/leak.png" }
            ] } }
        });
        assert!(upload_files(&api, lease, "mcp", &roots, &mut bad_canvas).await.is_err());

        drop_lease_cache(lease);
        server.abort();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn symlinked_output_root_or_parent_is_refused_while_work_under_symlinked_parent_works() {
        let base = std::env::temp_dir().join(format!("loka-media-symroot-{}", Uuid::new_v4().simple()));
        let real_volume = base.join("real-volume");
        let real_project = real_volume.join("project");
        let dev_link = base.join("dev-link");
        let secret_dir = base.join("secret");
        let outputs_parent = base.join("Loka").join("outputs");
        let symlink_agent_dir = outputs_parent.join("neon");
        let symlink_outputs_parent = base.join("LokaLink").join("outputs");
        let real_temp = base.join("loka-s-abcdef123456");
        std::fs::create_dir_all(&real_project).unwrap();
        std::fs::create_dir_all(&secret_dir).unwrap();
        std::fs::create_dir_all(&outputs_parent).unwrap();
        std::fs::create_dir_all(base.join("LokaLink")).unwrap();
        std::fs::create_dir_all(&real_temp).unwrap();

        let secret_png = secret_dir.join("leak.png");
        let temp_png = real_temp.join("ok.png");
        let work_png = real_project.join("shot.png");
        std::fs::write(&secret_png, b"\x89PNG\r\n\x1a\nsecret").unwrap();
        std::fs::write(&temp_png, b"\x89PNG\r\n\x1a\nok").unwrap();
        std::fs::write(&work_png, b"\x89PNG\r\n\x1a\nwork").unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&real_volume, &dev_link).unwrap();
            std::os::unix::fs::symlink(&secret_dir, &symlink_agent_dir).unwrap();
            std::os::unix::fs::symlink(&secret_dir, &symlink_outputs_parent).unwrap();
        }

        let work_under_symlink_parent = dev_link.join("project");
        let roots = MediaRoots {
            work: work_under_symlink_parent.clone(),
            upload_dir: None,
            extra: vec![symlink_agent_dir.clone(), symlink_outputs_parent.join("child"), real_temp.clone()],
        };

        let err = resolve_with_home(symlink_agent_dir.join("leak.png").to_str().unwrap(), &roots, None).unwrap_err();
        assert!(err.contains("outside your allowed folders"), "symlinked root must be refused: {err}");
        let err2 = resolve_with_home(secret_png.to_str().unwrap(), &roots, None).unwrap_err();
        assert!(err2.contains("outside your allowed folders"), "target of symlinked root must be refused: {err2}");
        let ok_temp = resolve_with_home(temp_png.to_str().unwrap(), &roots, None).expect("real temp root must resolve cleanly");
        assert_eq!(ok_temp, temp_png.canonicalize().unwrap());
        let ok_work = resolve_with_home("shot.png", &roots, None).expect("work folder under symlinked user parent must still resolve");
        assert_eq!(ok_work, work_png.canonicalize().unwrap());

        let _ = std::fs::remove_dir_all(&base);
    }
}
