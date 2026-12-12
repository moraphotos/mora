//! Stacks, virtual copies, light timeline, Range streaming, Shared Trash with real purge.

use std::collections::HashSet;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderValue, header};
use axum::response::Response;
use mora_core::db::SYSTEM_ACTOR;
use mora_core::{Asset, MoraDb, MoraError, StackDetail, TimelineItem, TrashSummary, stack};
use serde::Deserialize;
use serde_json::{Value, json};
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::auth::{Actor, Reader};
use crate::indexer::VisionIndexer;
use crate::media::Gpu;
use crate::{ApiError, ApiResult, AppState, media};

#[derive(Deserialize)]
pub struct TimelineQuery {
    #[serde(default = "default_filter")]
    filter: String,
}

fn default_filter() -> String {
    "all".into()
}

pub async fn vault_timeline(
    State(state): State<AppState>,
    reader: Reader,
    Path(vault_id): Path<String>,
    Query(q): Query<TimelineQuery>,
) -> ApiResult<Vec<TimelineItem>> {
    reader.check_vault(&state.db, &vault_id)?;
    let db = state.db.clone();
    let items = tokio::task::spawn_blocking(move || db.vault_timeline(&vault_id, &q.filter))
        .await
        .map_err(|e| MoraError::BadRequest(e.to_string()))??;
    Ok(Json(items))
}

pub async fn get_stack(
    State(state): State<AppState>,
    reader: Reader,
    Path(stack_id): Path<String>,
) -> ApiResult<StackDetail> {
    let stack = state.db.get_stack(&stack_id)?;
    if let Some(layer) = stack.layers.first() {
        reader.check_vault(&state.db, &layer.asset.vault_id)?;
    }
    Ok(Json(stack))
}

#[derive(Deserialize)]
pub struct PinBody {
    asset_id: String,
}

pub async fn pin_stack(
    State(state): State<AppState>,
    actor: Actor,
    Path(stack_id): Path<String>,
    Json(body): Json<PinBody>,
) -> ApiResult<StackDetail> {
    Ok(Json(state.db.pin_stack_layer(
        &stack_id,
        &body.asset_id,
        &actor.user_id,
    )?))
}

#[derive(Deserialize)]
pub struct VirtualCopyBody {
    source_asset_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    stages: Option<Value>,
    #[serde(default)]
    grain_seed: Option<i64>,
}

pub async fn create_virtual_copy(
    State(state): State<AppState>,
    actor: Actor,
    Path(stack_id): Path<String>,
    Json(body): Json<VirtualCopyBody>,
) -> ApiResult<Asset> {
    let source = match body.source_asset_id {
        Some(id) => {
            let a = state.db.get_asset(&id)?;
            if a.stack_id != stack_id {
                return Err(
                    MoraError::BadRequest("source_asset_id is not in this stack".into()).into(),
                );
            }
            a
        }
        None => state.db.darkroom_source(&stack_id)?,
    };
    Ok(Json(state.db.create_virtual_copy(
        &source.id,
        body.name.as_deref().unwrap_or("Virtual Copy"),
        body.stages.unwrap_or_else(|| json!([])),
        body.grain_seed.unwrap_or(42),
        &actor.user_id,
    )?))
}

/// Original bytes (or cached fast-start H.264 web proxy for videos) with HTTP Range support (`206`, `Accept-Ranges`, `Content-Range`).
pub async fn stream_asset(
    State(state): State<AppState>,
    reader: Reader,
    Path(asset_id): Path<String>,
    req: Request,
) -> Result<Response, ApiError> {
    let _interactive = state.interactive_guard();
    let asset = state.db.get_asset(&asset_id)?;
    reader.check_vault(&state.db, &asset.vault_id)?;
    let asset = state.db.physical_asset(&asset)?;
    let query = req.uri().query().unwrap_or("");
    let want_original = query.split('&').any(|kv| kv == "original=1" || kv == "original=true");
    let want_transcode = query.split('&').any(|kv| kv == "transcode=1" || kv == "transcode=true");

    let mut serve_mime = asset.mime_type.clone();
    let mut proxy_tag: Option<&'static str> = None;
    let path = if asset.media_type == "video" && !want_original {
        let proxy = media::cached_video_proxy_path(&state.gpu.cache_dir, &asset.id);
        if proxy.exists() && std::fs::metadata(&proxy).map(|m| m.len() > 1024).unwrap_or(false) {
            serve_mime = "video/mp4".into();
            proxy_tag = Some("hit");
            proxy
        } else if want_transcode {
            let built = media::get_or_transcode_video_proxy(&state.gpu, &asset).await?;
            serve_mime = "video/mp4".into();
            proxy_tag = Some("transcoded");
            built
        } else {
            media::resolve_asset_file_path(&state.db, &asset)?
        }
    } else {
        media::resolve_asset_file_path(&state.db, &asset)?
    };

    let resp = ServeFile::new(&path)
        .oneshot(req)
        .await
        .unwrap_or_else(|e| match e {});
    let mut resp = resp.map(Body::new);
    if let Ok(v) = HeaderValue::from_str(&serve_mime) {
        resp.headers_mut().insert(header::CONTENT_TYPE, v);
    }
    if let Some(tag) = proxy_tag {
        resp.headers_mut()
            .insert("x-mora-video-proxy", HeaderValue::from_static(tag));
    }
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    Ok(resp)
}

// ---------------------------------------------------------------------------
// Shared Trash
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct ScopeQuery {
    #[serde(default = "default_scope")]
    scope: String,
    #[serde(default)]
    reason: Option<String>,
}

pub fn default_scope() -> String {
    "stack".into()
}

/// `DELETE /assets/{id}?scope=stack|layer` — DB-only soft delete, zero disk I/O.
pub async fn delete_asset(
    State(state): State<AppState>,
    actor: Actor,
    Path(asset_id): Path<String>,
    Query(q): Query<ScopeQuery>,
) -> ApiResult<Value> {
    let ids = state
        .db
        .trash_assets(&[asset_id], &actor.user_id, &q.scope, q.reason)?;
    Ok(Json(
        json!({ "trashed": ids, "count": ids.len(), "scope": q.scope }),
    ))
}

#[derive(Deserialize)]
pub struct RestoreBody {
    #[serde(default)]
    asset_ids: Vec<String>,
    #[serde(default)]
    stack_ids: Vec<String>,
    #[serde(default = "default_scope")]
    scope: String,
}

pub async fn restore(
    State(state): State<AppState>,
    actor: Actor,
    Json(body): Json<RestoreBody>,
) -> ApiResult<Value> {
    let ids = state.db.restore_assets(
        &body.asset_ids,
        &body.stack_ids,
        &actor.user_id,
        &body.scope,
    )?;
    Ok(Json(json!({ "restored": ids, "count": ids.len() })))
}

pub async fn trash_summary(
    State(state): State<AppState>,
    Path(vault_id): Path<String>,
) -> ApiResult<TrashSummary> {
    Ok(Json(state.db.trash_summary(&vault_id)?))
}

/// Permanently delete one trashed asset: verify path is inside a vault root,
/// unlink the original, drop cached derivatives, delete the row, audit.
pub fn purge_asset_fully(
    db: &MoraDb,
    cache_dir: &FsPath,
    asset_id: &str,
    actor: &str,
) -> mora_core::Result<i64> {
    let (asset, vault) = db.check_purge(asset_id, actor)?;
    if asset.stack_role != "recipe" && !asset.rel_path.is_empty() {
        if vault.read_only_fs {
            return Err(MoraError::Forbidden(format!(
                "vault '{}' is read-only",
                vault.name
            )));
        }
        let root = vault
            .root_path
            .ok_or_else(|| MoraError::BadRequest("vault has no root_path".into()))?;
        let path = PathBuf::from(root).join(&asset.rel_path);
        match std::fs::canonicalize(&path) {
            Ok(real) => {
                let inside = db
                    .vault_roots()?
                    .iter()
                    .filter_map(|r| std::fs::canonicalize(r).ok())
                    .any(|r| real.starts_with(&r) && real != r);
                if !inside {
                    return Err(MoraError::Forbidden(format!(
                        "refusing to delete {} outside registered vault roots",
                        real.display()
                    )));
                }
                match std::fs::remove_file(&real) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => {
                        return Err(MoraError::BadRequest(format!(
                            "cannot delete {}: {e}",
                            real.display()
                        )));
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(MoraError::BadRequest(format!(
                    "cannot resolve {}: {e}",
                    path.display()
                )));
            }
        }
    }
    media::purge_cached_derivatives(cache_dir, std::slice::from_ref(&asset.id));
    db.delete_purged_asset(&asset.id, actor)?;
    Ok(asset.file_size)
}

fn purge_many(db: &MoraDb, cache_dir: &FsPath, ids: &[String], actor: &str) -> Value {
    let mut purged = Vec::new();
    let mut failed = Vec::new();
    let mut freed: i64 = 0;
    for id in ids {
        match purge_asset_fully(db, cache_dir, id, actor) {
            Ok(bytes) => {
                freed += bytes;
                purged.push(id.clone());
            }
            Err(MoraError::NotFound(_)) => {} // already removed with its source
            Err(e) => failed.push(json!({ "asset_id": id, "error": e.to_string() })),
        }
    }
    json!({ "purged": purged.len(), "purged_ids": purged, "failed": failed, "freed_bytes": freed })
}

#[derive(Deserialize, Default)]
pub struct PurgeBody {
    #[serde(default)]
    asset_ids: Vec<String>,
    #[serde(default)]
    stack_ids: Vec<String>,
    /// With no ids: empty the whole trash of this vault (or of every vault).
    #[serde(default)]
    vault_id: Option<String>,
}

pub async fn purge(
    State(state): State<AppState>,
    actor: Actor,
    body: Option<Json<PurgeBody>>,
) -> ApiResult<Value> {
    let body = body.map(|b| b.0).unwrap_or_default();
    let db = state.db.clone();
    let cache = state.cache_dir.clone();
    let result = tokio::task::spawn_blocking(move || -> mora_core::Result<Value> {
        let ids: Vec<String> = if body.asset_ids.is_empty() && body.stack_ids.is_empty() {
            db.list_trashed_ids(body.vault_id.as_deref())?
        } else {
            let mut wanted: HashSet<String> = body.asset_ids.into_iter().collect();
            let stacks: HashSet<String> = body.stack_ids.into_iter().collect();
            let all = db.list_trashed_ids(None)?;
            if !stacks.is_empty() {
                let map = db.stack_map()?;
                for id in &all {
                    if map.get(id).is_some_and(|s| stacks.contains(s)) {
                        wanted.insert(id.clone());
                    }
                }
            }
            all.into_iter().filter(|id| wanted.contains(id)).collect()
        };
        Ok(purge_many(&db, &cache, &ids, &actor.user_id))
    })
    .await
    .map_err(|e| MoraError::BadRequest(e.to_string()))??;
    Ok(Json(result))
}

pub async fn purge_one(
    State(state): State<AppState>,
    actor: Actor,
    Path(asset_id): Path<String>,
) -> ApiResult<Value> {
    let db = state.db.clone();
    let cache = state.cache_dir.clone();
    let freed = tokio::task::spawn_blocking(move || {
        purge_asset_fully(&db, &cache, &asset_id, &actor.user_id)
    })
    .await
    .map_err(|e| MoraError::BadRequest(e.to_string()))??;
    Ok(Json(json!({ "purged": 1, "freed_bytes": freed })))
}

/// Hourly auto-purge of items whose 30-day trash window expired.
pub fn spawn_trash_autopurge(db: MoraDb, cache_dir: PathBuf) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(3600));
        loop {
            tick.tick().await;
            let db = db.clone();
            let cache = cache_dir.clone();
            let res = tokio::task::spawn_blocking(move || -> mora_core::Result<Value> {
                let ids = db.list_expired_trash_ids()?;
                Ok(purge_many(&db, &cache, &ids, SYSTEM_ACTOR))
            })
            .await;
            match res {
                Ok(Ok(v)) if v["purged"].as_u64().unwrap_or(0) > 0 => {
                    tracing::info!("trash auto-purge: {v}")
                }
                Ok(Err(e)) => tracing::warn!("trash auto-purge failed: {e}"),
                _ => {}
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Scan dry-run & vision prioritization
// ---------------------------------------------------------------------------

pub async fn scan_dry_run(
    State(state): State<AppState>,
    Path(vault_id): Path<String>,
) -> ApiResult<Value> {
    let db = state.db.clone();
    let v = tokio::task::spawn_blocking(move || media::scan_dry_run(&db, &vault_id))
        .await
        .map_err(|e| MoraError::BadRequest(e.to_string()))??;
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct PrioritizeBody {
    #[serde(default)]
    trip_folder: Option<String>,
    #[serde(default)]
    album_id: Option<String>,
    #[serde(default)]
    asset_ids: Vec<String>,
}

pub async fn vision_prioritize(
    State(state): State<AppState>,
    Json(body): Json<PrioritizeBody>,
) -> ApiResult<Value> {
    let targets = state.db.vision_targets(false)?;
    let album_stacks = match &body.album_id {
        Some(a) => state.db.album_stack_ids(a)?,
        None => HashSet::new(),
    };
    let asset_stacks: HashSet<String> = body
        .asset_ids
        .iter()
        .filter_map(|id| state.db.get_asset(id).ok().map(|a| a.stack_id))
        .collect();
    let ids: Vec<String> = targets
        .into_iter()
        .filter(|(_, rel, sid)| {
            body.trip_folder
                .as_deref()
                .is_some_and(|t| stack::trip_folder(rel) == t)
                || album_stacks.contains(sid)
                || asset_stacks.contains(sid)
        })
        .map(|(id, _, _)| id)
        .collect();
    let queued = state.indexer.prioritize(&state.gpu, ids);
    Ok(Json(
        json!({ "queued": queued, "status": state.indexer.status() }),
    ))
}

#[derive(Deserialize)]
pub struct PlacesQuery {
    limit: Option<usize>,
}

pub async fn places(
    State(state): State<AppState>,
    reader: Reader,
    Query(q): Query<PlacesQuery>,
) -> ApiResult<Vec<mora_core::PlaceSummary>> {
    let vaults = reader.vault_ids(&state.db)?;
    let result = tokio::task::spawn_blocking(move || {
        state.db.places(vaults.as_ref(), q.limit.unwrap_or(40))
    })
    .await
    .map_err(|e| MoraError::BadRequest(e.to_string()))??;
    Ok(Json(result))
}

#[derive(Deserialize)]
pub struct MemoriesQuery {
    date: Option<String>,
    window_days: Option<u32>,
    per_year: Option<usize>,
}

pub async fn memories(
    State(state): State<AppState>,
    reader: Reader,
    Query(q): Query<MemoriesQuery>,
) -> ApiResult<mora_core::Memories> {
    let date = match q.date {
        Some(d) => chrono::NaiveDate::parse_from_str(&d, "%Y-%m-%d")
            .ok()
            .filter(|date| date.to_string() == d)
            .ok_or_else(|| MoraError::BadRequest("date must be YYYY-MM-DD".into()))?,
        None => chrono::Utc::now().date_naive(),
    };
    let vaults = reader.vault_ids(&state.db)?;
    let result = tokio::task::spawn_blocking(move || {
        state.db.memories(
            vaults.as_ref(),
            date,
            q.window_days.unwrap_or(3),
            q.per_year.unwrap_or(20),
        )
    })
    .await
    .map_err(|e| MoraError::BadRequest(e.to_string()))??;
    Ok(Json(result))
}

#[derive(Deserialize)]
pub struct DuplicatesQuery {
    #[serde(default)]
    mode: mora_core::DuplicateMode,
    threshold: Option<f32>,
    window_secs: Option<i64>,
    limit: Option<usize>,
}

pub async fn duplicates(
    State(state): State<AppState>,
    reader: Reader,
    Query(q): Query<DuplicatesQuery>,
) -> ApiResult<mora_core::Duplicates> {
    let vaults = reader.vault_ids(&state.db)?;
    let result = tokio::task::spawn_blocking(move || {
        state.db.duplicates(
            vaults.as_ref(),
            q.mode,
            q.threshold.unwrap_or(0.975),
            q.window_secs.unwrap_or(120),
            q.limit.unwrap_or(60),
        )
    })
    .await
    .map_err(|e| MoraError::BadRequest(e.to_string()))??;
    Ok(Json(result))
}

pub(crate) fn index_new_images(gpu: &Gpu, indexer: &Arc<VisionIndexer>, ids: Vec<String>) {
    if !ids.is_empty()
        && !gpu.read_only
        && !indexer.status().paused
        && gpu.nodes().is_ok_and(|nodes| !nodes.is_empty())
    {
        indexer.prioritize(gpu, ids);
    }
}

pub(crate) fn scan_and_index(
    db: &MoraDb,
    gpu: &Gpu,
    indexer: &Arc<VisionIndexer>,
    vault: &str,
    actor: &str,
) -> mora_core::Result<media::ScanReport> {
    let mut report = media::scan_vault_directory(db, vault, actor)?;
    index_new_images(gpu, indexer, std::mem::take(&mut report.new_image_ids));
    Ok(report)
}

fn scan_roots(db: &MoraDb, gpu: &Gpu, indexer: &Arc<VisionIndexer>) {
    let vaults = match db.list_vaults() {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!("listing vaults for scan failed: {e}");
            return;
        }
    };
    for vault in vaults
        .into_iter()
        .filter(|v| v.root_path.as_ref().is_some_and(|p| !p.is_empty()))
    {
        let result = db.list_vault_members(&vault.id).and_then(|members| {
            let actor = members
                .iter()
                .find(|m| m.role.can_manage_vault())
                .or_else(|| members.iter().find(|m| m.role.can_edit_metadata()))
                .ok_or_else(|| MoraError::Forbidden("no vault editor available".into()))?;
            scan_and_index(db, gpu, indexer, &vault.id, &actor.user_id)
        });
        match result {
            Ok(r) => tracing::info!(
                "scanned {}: {} new, {} changed, {} unchanged in {} ms",
                r.root_path,
                r.added,
                r.updated,
                r.unchanged,
                r.elapsed_ms
            ),
            Err(e) => tracing::warn!("scan of {} failed: {e}", vault.id),
        }
    }
}

pub(crate) fn spawn_startup_scan(state: &AppState) {
    let (db, gpu, indexer) = (state.db.clone(), state.gpu.clone(), state.indexer.clone());
    tokio::task::spawn_blocking(move || scan_roots(&db, &gpu, &indexer));
}

pub fn spawn_periodic_vault_scan(
    db: MoraDb,
    gpu: Gpu,
    indexer: Arc<VisionIndexer>,
    interval_secs: u64,
) {
    if interval_secs == 0 || gpu.read_only {
        return;
    }
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(interval_secs)).await;
            let (db, gpu, indexer) = (db.clone(), gpu.clone(), indexer.clone());
            if let Err(e) =
                tokio::task::spawn_blocking(move || scan_roots(&db, &gpu, &indexer)).await
            {
                tracing::warn!("periodic scan task failed: {e}");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn scan_queues_only_new_images_when_enabled_and_resumed() -> mora_core::Result<()> {
        let db = MoraDb::open_in_memory()?;
        let owner = db.create_user("owner@test", "Owner")?;
        let root = std::env::temp_dir().join(format!("mora-index-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let vault = db.create_vault(
            "Photos",
            mora_core::VaultKind::Shared,
            &owner.id,
            Some(root.to_string_lossy().into_owned()),
            false,
        )?;
        let gpu = Gpu {
            db: db.clone(),
            http: reqwest::Client::new(),
            text_embeddings: Default::default(),
            cache_dir: root.clone(),
            nas_gpu_root: None,
            token: None,
            secrets: crate::crypto::Secrets::new(&root),
            read_only: false,
        };
        let indexer = Arc::new(VisionIndexer::default());
        let scan = || scan_and_index(&db, &gpu, &indexer, &vault.id, &owner.id);
        let add = |name: &str| std::fs::write(root.join(name), b"fixture").unwrap();
        add("offline.jpg");
        scan()?;
        assert!(!indexer.status().running);
        db.upsert_compute_node("test", "http://127.0.0.1:0", 1)?;
        indexer.pause();
        add("paused.jpg");
        scan()?;
        assert_eq!(indexer.status().priority_queue, 0);
        indexer.resume();
        scan()?;
        assert!(!indexer.status().running);
        add("video.mov");
        add("fresh.jpg");
        assert_eq!(scan()?.added, 2);
        // No await on this current-thread runtime: inspect before workers run.
        assert_eq!(indexer.status().priority_queue, 1);
        assert!(indexer.status().running);
        std::fs::remove_dir_all(root).unwrap();
        Ok(())
    }
}
