pub mod ai;
pub mod auth;
pub mod cloud_client;
pub mod crypto;
pub mod darkroom;
pub mod indexer;
pub mod library;
pub mod link;
pub mod media;
pub mod openapi;
pub mod prewarm;
pub mod s3;
pub mod tools;
pub mod vault_backup;
pub mod zip;

use std::collections::HashSet;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router, middleware};
use mora_core::{
    Album, Asset, AssetDetection, AssetPatch, AuditEntry, ClaimJobsRequest, ComputeNode,
    EntityCluster, MapPoint, MergeSuggestion, MoraDb, MoraError, NewJob, NewReviewProposal,
    PluginManifest, ProposalStatus, RecipeNode, SearchFacets, SearchHit, SharedLink, VaultKind,
    VaultRole, WebhookEndpoint,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tower_http::compression::predicate::{DefaultPredicate, NotForContentType, Predicate};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

use crate::auth::{Actor, Reader};
use crate::indexer::{VisionIndexState, VisionIndexer};
use crate::media::Gpu;

/// Runtime options for the HTTP server.
#[derive(Clone, Default)]
pub struct ServerConfig {
    pub cache_dir: PathBuf,
    pub web_dist: Option<PathBuf>,
    /// Offline OSM basemap (Protomaps PMTiles + glyphs + sprites), served at `/maps`.
    pub map_dir: Option<PathBuf>,
    /// GPU-side mount of the NAS archive; enables `source_path` instead of uploads.
    pub nas_gpu_root: Option<String>,
    pub gpu_token: Option<String>,
    /// `--dev-no-auth` / `--demo-seed`: no login, actor falls back to the owner.
    pub auth_disabled: bool,
    /// Archive root attached to the household vault on first-run setup.
    pub scan_dir: Option<PathBuf>,
    /// Directory of the SQLite file: holds `.mora-master.key` and `.mora-vault.key`.
    pub data_dir: PathBuf,
    /// `--read-only-demo`: no login, no writes, cached renders only.
    pub read_only_demo: bool,
    /// How Mora Link reaches this server, e.g. `http://127.0.0.1:8080`.
    pub local_base: String,
}

#[derive(Clone)]
pub struct AppState {
    pub db: MoraDb,
    pub cache_dir: PathBuf,
    pub http: reqwest::Client,
    pub gpu: Gpu,
    pub indexer: Arc<VisionIndexer>,
    pub auth_disabled: bool,
    pub scan_dir: Option<PathBuf>,
    pub data_dir: PathBuf,
    pub read_only_demo: bool,
    pub local_base: String,
    pub link: Arc<link::Link>,
    pub backup: Arc<vault_backup::Backup>,
    pub prewarm: Arc<prewarm::PrewarmManager>,
    /// In-flight interactive requests (thumb, stream, darkroom pipeline); background work yields.
    pub interactive: Arc<AtomicUsize>,
}

impl AppState {
    pub fn interactive_guard(&self) -> prewarm::InteractiveGuard {
        prewarm::InteractiveGuard::new(&self.interactive)
    }
}

pub struct ApiError(pub MoraError);

impl From<MoraError> for ApiError {
    fn from(err: MoraError) -> Self {
        Self(err)
    }
}

impl From<serde_json::Error> for ApiError {
    fn from(err: serde_json::Error) -> Self {
        Self(err.into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match &self.0 {
            MoraError::NotFound(_) => StatusCode::NOT_FOUND,
            MoraError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            MoraError::Forbidden(_) => StatusCode::FORBIDDEN,
            MoraError::BadRequest(_) => StatusCode::BAD_REQUEST,
            MoraError::Conflict(_) => StatusCode::CONFLICT,
            MoraError::Database(_) | MoraError::Serde(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, Json(json!({ "error": self.0.to_string() }))).into_response()
    }
}

pub type ApiResult<T> = std::result::Result<Json<T>, ApiError>;

/// Background scan for callers without a running server/indexer.
pub fn spawn_scan(db: MoraDb, vault_id: String, actor_user_id: String) {
    tokio::task::spawn_blocking(move || {
        if let Err(e) = media::scan_vault_directory(&db, &vault_id, &actor_user_id) {
            tracing::warn!("background scan of {vault_id} failed: {e}");
        }
    });
}

pub fn build_router(db: MoraDb, cfg: ServerConfig) -> Router {
    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(300))
        .build()
        .expect("reqwest client");

    let gpu = Gpu {
        text_embeddings: Default::default(),
        db: db.clone(),
        http: http.clone(),
        cache_dir: cfg.cache_dir.clone(),
        nas_gpu_root: cfg.nas_gpu_root.clone(),
        token: cfg.gpu_token.clone(),
        secrets: crypto::Secrets::new(&cfg.data_dir),
        read_only: cfg.read_only_demo,
    };
    let interactive = Arc::new(AtomicUsize::new(0));
    let state = AppState {
        db,
        cache_dir: cfg.cache_dir.clone(),
        http,
        gpu,
        indexer: Arc::new(VisionIndexer::default()),
        auth_disabled: cfg.auth_disabled || cfg.read_only_demo,
        scan_dir: cfg.scan_dir.clone(),
        data_dir: cfg.data_dir.clone(),
        read_only_demo: cfg.read_only_demo,
        local_base: cfg.local_base.clone(),
        link: Arc::new(link::Link::default()),
        backup: Arc::new(vault_backup::Backup::default()),
        prewarm: Arc::new(prewarm::PrewarmManager::new(interactive.clone())),
        interactive,
    };
    if !cfg.read_only_demo && tokio::runtime::Handle::try_current().is_ok() {
        link::autostart(&state);
        state.indexer.autostart(&state.gpu);
        let db = state.db.clone();
        tokio::task::spawn_blocking(move || match db.backfill_missing_places(256) {
            Ok(n) => tracing::info!("resolved places for {n} assets"),
            Err(e) => tracing::warn!("place backfill failed: {e}"),
        });
        let interval = std::env::var("MORA_AUTOSCAN_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(600);
        library::spawn_startup_scan(&state);
        library::spawn_periodic_vault_scan(
            state.db.clone(),
            state.gpu.clone(),
            state.indexer.clone(),
            interval,
        );
        // Warm the search caches and the GPU text model so the first real search after a restart
        // is not the one paying for the cold load (measured: 13.6 s cold vs 0.2 s warm on the NAS).
        let gpu = state.gpu.clone();
        tokio::spawn(async move {
            let q = tools::SearchParams { q: "photo".into(), ..Default::default() };
            if let Err(e) = tools::search_hits(&gpu, &q).await {
                tracing::warn!("search warm-up failed: {e}");
            }
        });
    }
    let big_body = DefaultBodyLimit::max(200 * 1024 * 1024);
    // 4K MOV/MP4 straight off a phone or camera.
    let upload_body = DefaultBodyLimit::max(2 * 1024 * 1024 * 1024);

    let api = Router::new()
        .route("/health", get(health))
        .route("/auth/status", get(auth::status))
        .route("/auth/setup", post(auth::setup))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/invite", post(auth::create_invite))
        .route("/auth/invite/{token}", get(auth::get_invite))
        .route("/auth/accept-invite", post(auth::accept_invite))
        .route(
            "/auth/tokens",
            get(auth::list_tokens).post(auth::create_token),
        )
        .route("/auth/tokens/{id}", delete(auth::revoke_token))
        .route("/stats", get(openapi::stats))
        .route("/capabilities", get(openapi::capabilities))
        .route("/openapi.json", get(openapi::spec))
        .route("/docs", get(openapi::docs))
        .route("/system/info", get(system_info))
        .route("/users", get(list_users).post(create_user))
        .route("/vaults", get(list_vaults).post(create_vault))
        .route(
            "/vaults/{vault_id}/members",
            get(list_vault_members).post(add_vault_member),
        )
        .route("/vaults/{vault_id}/scan", post(scan_vault))
        .route(
            "/vaults/{vault_id}/scan/dry-run",
            post(library::scan_dry_run),
        )
        .route("/vaults/{vault_id}/timeline", get(library::vault_timeline))
        .route(
            "/vaults/{vault_id}/trash/summary",
            get(library::trash_summary),
        )
        .route(
            "/vaults/{vault_id}/upload",
            post(upload_to_vault).layer(upload_body),
        )
        .route(
            "/vaults/{vault_id}/assets",
            get(list_vault_assets).post(create_asset),
        )
        .route("/timeline", get(list_timeline))
        .route("/map/points", get(list_map_points))
        .route("/search", get(hybrid_search))
        .route("/search/facets", get(search_facets))
        .route("/assets/batch", post(batch_assets))
        .route(
            "/assets/{asset_id}",
            get(get_asset)
                .patch(patch_asset)
                .delete(library::delete_asset),
        )
        .route("/assets/{asset_id}/original", get(library::stream_asset))
        .route("/assets/{asset_id}/stream", get(library::stream_asset))
        .route("/assets/{asset_id}/thumb", get(serve_thumbnail))
        .route(
            "/assets/{asset_id}/darkroom/preview",
            post(darkroom_preview),
        )
        .route("/assets/{asset_id}/trash", post(trash_asset))
        .route("/assets/{asset_id}/restore", post(restore_asset))
        .route("/assets/{asset_id}/purge", delete(library::purge_one))
        .route(
            "/assets/{asset_id}/recipes",
            get(list_recipes).post(save_recipe),
        )
        .route("/assets/{asset_id}/detections", get(list_asset_detections))
        .route("/assets/{asset_id}/albums", get(list_asset_albums))
        .route("/stacks/{stack_id}", get(library::get_stack))
        .route("/stacks/{stack_id}/pin", post(library::pin_stack))
        .route(
            "/stacks/{stack_id}/virtual-copy",
            post(library::create_virtual_copy),
        )
        .route("/trash/restore", post(library::restore))
        .route("/trash/purge", post(library::purge))
        .route("/trash/{asset_id}", delete(library::purge_one))
        .route("/darkroom/manifest", get(darkroom::manifest))
        .route("/darkroom/pipeline", post(darkroom::pipeline))
        .route(
            "/darkroom/bake-lut",
            post(darkroom::bake_lut).layer(big_body),
        )
        .route("/darkroom/preset-luts/{stock}", get(darkroom::preset_lut))
        .route("/darkroom/contact-sheet", post(darkroom::contact_sheet))
        .route(
            "/darkroom/extract-xmp",
            post(darkroom::extract_xmp).layer(big_body),
        )
        .route(
            "/luts",
            get(darkroom::list_luts)
                .post(darkroom::upload_lut)
                .layer(big_body),
        )
        .route(
            "/luts/{name}",
            get(darkroom::get_lut).delete(darkroom::delete_lut),
        )
        .route("/detections/{detection_id}/crop", get(serve_detection_crop))
        .route("/entities", get(list_entities))
        .route("/entities/{entity_id}", patch(rename_entity))
        .route("/entities/{entity_id}/assets", get(list_entity_assets))
        .route(
            "/entities/{source_id}/merge/{target_id}",
            post(merge_entities),
        )
        .route("/places", get(library::places))
        .route("/memories/on-this-day", get(library::memories))
        .route("/library/duplicates", get(library::duplicates))
        .route("/albums/{album_id}/order", put(reorder_album))
        .route("/albums", get(list_albums).post(create_album))
        .route("/albums/auto-from-folders", post(auto_folder_albums))
        .route(
            "/albums/{album_id}",
            get(get_album).patch(update_album).delete(delete_album),
        )
        .route(
            "/albums/{album_id}/assets",
            get(list_album_assets)
                .post(add_album_assets)
                .delete(remove_album_assets),
        )
        .route(
            "/albums/{album_id}/assets/remove",
            post(remove_album_assets),
        )
        .route(
            "/albums/{album_id}/assets/{asset_id}",
            delete(remove_album_asset),
        )
        .route("/download/zip", post(download_zip))
        .route("/share/{token}/download.zip", get(share_download_zip))
        .route(
            "/share-links",
            get(list_shared_links).post(create_shared_link),
        )
        .route("/share-links/{id}", delete(delete_shared_link))
        .route("/public/share/{token}", get(resolve_public_share))
        .route("/vision/index", post(start_vision_index))
        .route("/vision/status", get(get_vision_status))
        .route("/vision/pause", post(pause_vision))
        .route("/vision/resume", post(resume_vision))
        .route("/vision/prioritize", post(library::vision_prioritize))
        .route("/prewarm/thumbs", post(prewarm_thumbs))
        .route("/prewarm/videos", post(prewarm_videos))
        .route("/prewarm/status", get(prewarm_status))
        .route("/prewarm/pause", post(prewarm_pause))
        .route("/prewarm/resume", post(prewarm_resume))
        .route("/prewarm/cancel", post(prewarm_cancel))
        .route("/agent/curate", post(run_ai_curation))
        .route(
            "/compute/nodes",
            get(list_compute_nodes).post(add_compute_node),
        )
        .route("/compute/nodes/{node_id}", delete(delete_compute_node))
        .route("/compute/prewarm/{vault_id}", post(prewarm_vault_thumbs))
        .route("/plugins", get(list_plugins))
        .route("/plugins/register", post(register_plugin))
        .route(
            "/plugins/{plugin_id}",
            get(get_plugin).patch(darkroom::patch_plugin),
        )
        .route("/jobs", get(list_jobs).post(enqueue_job))
        .route("/jobs/claim", post(claim_jobs))
        .route("/jobs/{job_id}/heartbeat", post(heartbeat_job))
        .route("/jobs/{job_id}/complete", post(complete_job))
        .route("/jobs/{job_id}/fail", post(fail_job))
        .route("/reviews", get(list_reviews).post(create_review))
        .route("/reviews/{proposal_id}/resolve", post(resolve_review))
        .route("/webhooks", get(list_webhooks).post(create_webhook))
        .route("/webhooks/{id}", delete(delete_webhook))
        .route("/audit", get(list_audit))
        .route("/cache/{file}", get(serve_cache_file))
        .route("/entities/recluster", post(recluster_entities))
        .route("/entities/merge-suggestions", get(merge_suggestions))
        .route("/detections/{detection_id}", patch(patch_detection))
        .route("/ai/config", get(ai::get_config).put(ai::put_config))
        .route("/ai/curate/estimate", post(ai::curate_estimate))
        .route("/ai/curate", post(ai::curate))
        .route("/ai/assistant", post(ai::assistant))
        .route("/ai/prompts", get(ai::prompts))
        .route("/ai/tools", get(ai::list_tools))
        .route("/ai/tools/{name}", post(ai::call_tool))
        .route("/cloud/status", get(cloud_client::status))
        .route("/cloud/device/start", post(cloud_client::device_start))
        .route("/cloud/device/poll", post(cloud_client::device_poll))
        .route("/cloud/connect-key", post(cloud_client::connect_key))
        .route("/cloud/disconnect", delete(cloud_client::disconnect))
        .route(
            "/cloud/vault/provision",
            post(cloud_client::vault_provision),
        )
        .route("/cloud/settings", patch(cloud_client::patch_settings))
        .route("/cloud/link/status", get(link::status))
        .route("/cloud/link/connect", post(link::connect))
        .route("/cloud/link/disconnect", post(link::disconnect))
        .route(
            "/vault-backup/config",
            get(vault_backup::get_config).put(vault_backup::put_config),
        )
        .route("/vault-backup/init-key", post(vault_backup::init_key))
        .route("/vault-backup/sync", post(vault_backup::sync))
        .route("/vault-backup/status", get(vault_backup::status))
        .route("/vault-backup/drill", post(vault_backup::drill));

    let mut app = Router::new()
        .nest("/api/v1", api)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_session,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::read_only_guard,
        ))
        .layer(
            tower_http::compression::CompressionLayer::new().compress_when(
                DefaultPredicate::new().and(NotForContentType::const_new("application/zip")),
            ),
        )
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    // Outside the compression layer: PMTiles is read with Range requests and its tiles are already gzipped.
    if let Some(map_dir) = cfg.map_dir {
        app = app.nest_service("/maps", ServeDir::new(map_dir));
    }

    if let Some(dist_dir) = cfg.web_dist
        && dist_dir.exists()
    {
        let index = dist_dir.join("index.html");
        let serve = ServeDir::new(dist_dir).not_found_service(ServeFile::new(index));
        app = app.fallback_service(serve);
    }

    app
}

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok", "service": "mora" }))
}

async fn system_info(State(state): State<AppState>) -> ApiResult<mora_core::SystemStats> {
    Ok(Json(state.db.system_stats()?))
}

#[derive(Deserialize)]
struct CreateUserBody {
    email: String,
    display_name: String,
    #[serde(default = "default_member")]
    role_label: String,
}

fn default_member() -> String {
    "member".to_string()
}

async fn list_users(State(state): State<AppState>) -> ApiResult<Vec<mora_core::User>> {
    Ok(Json(state.db.list_users()?))
}

async fn create_user(
    State(state): State<AppState>,
    Json(body): Json<CreateUserBody>,
) -> ApiResult<mora_core::User> {
    Ok(Json(state.db.create_user_with_role(
        &body.email,
        &body.display_name,
        &body.role_label,
    )?))
}

#[derive(Deserialize)]
struct CreateVaultBody {
    name: String,
    kind: VaultKind,
    #[serde(default)]
    owner_user_id: Option<String>,
    root_path: Option<String>,
    #[serde(default)]
    read_only_fs: bool,
}

async fn list_vaults(
    State(state): State<AppState>,
    reader: Reader,
) -> ApiResult<Vec<mora_core::Vault>> {
    let mut vaults = state.db.list_vaults()?;
    if let Some(ids) = reader.vault_ids(&state.db)? {
        vaults.retain(|v| ids.contains(&v.id));
    }
    Ok(Json(vaults))
}

async fn create_vault(
    State(state): State<AppState>,
    actor: Actor,
    Json(body): Json<CreateVaultBody>,
) -> ApiResult<mora_core::Vault> {
    Ok(Json(state.db.create_vault(
        &body.name,
        body.kind,
        &actor.pick(body.owner_user_id),
        body.root_path,
        body.read_only_fs,
    )?))
}

async fn list_vault_members(
    State(state): State<AppState>,
    Path(vault_id): Path<String>,
) -> ApiResult<Vec<mora_core::VaultMember>> {
    Ok(Json(state.db.list_vault_members(&vault_id)?))
}

#[derive(Deserialize)]
struct AddMemberBody {
    user_id: String,
    role: VaultRole,
    #[serde(default = "default_true")]
    show_in_timeline: bool,
}

fn default_true() -> bool {
    true
}

async fn add_vault_member(
    State(state): State<AppState>,
    Path(vault_id): Path<String>,
    Json(body): Json<AddMemberBody>,
) -> ApiResult<mora_core::VaultMember> {
    Ok(Json(state.db.add_vault_member(
        &vault_id,
        &body.user_id,
        body.role,
        body.show_in_timeline,
    )?))
}

#[derive(Deserialize)]
struct ScanVaultBody {
    actor_user_id: Option<String>,
}

async fn scan_vault(
    State(state): State<AppState>,
    reader: Reader,
    actor: Actor,
    Path(vault_id): Path<String>,
    body: Option<Json<ScanVaultBody>>,
) -> ApiResult<media::ScanReport> {
    reader.check_vault(&state.db, &vault_id)?;
    let actor = actor.pick(body.and_then(|b| b.0.actor_user_id));
    let report = tokio::task::spawn_blocking(move || {
        library::scan_and_index(&state.db, &state.gpu, &state.indexer, &vault_id, &actor)
    })
    .await
    .map_err(|e| MoraError::BadRequest(e.to_string()))??;
    Ok(Json(report))
}

/// Multipart upload into `Uploads/`. Files whose bytes already live in the vault return
/// the existing asset; a different file with a taken name is saved as `name (2).ext`.
async fn upload_to_vault(
    State(state): State<AppState>,
    actor: Actor,
    reader: Reader,
    Path(vault_id): Path<String>,
    mut multipart: Multipart,
) -> ApiResult<Vec<Asset>> {
    let vault = state.db.get_vault(&vault_id)?;
    reader.check_vault(&state.db, &vault_id)?;
    let root_dir = match vault.root_path {
        Some(ref p) => PathBuf::from(p),
        None => state.cache_dir.join("uploads").join(&vault_id),
    };
    let upload_dir = root_dir.join("Uploads");
    tokio::fs::create_dir_all(&upload_dir)
        .await
        .map_err(|e| MoraError::BadRequest(format!("cannot create upload dir: {e}")))?;

    // Hidden `.part` files (skipped by the scanner) until placed; leftovers removed below.
    let mut parts: Vec<PathBuf> = Vec::new();
    let result = async {
        let mut client_actor = None;
        let mut received = Vec::new();
        while let Some(mut field) = multipart
            .next_field()
            .await
            .map_err(|e| MoraError::BadRequest(format!("multipart error: {e}")))?
        {
            if field.name() == Some("actor_user_id") {
                client_actor = field.text().await.ok();
                continue;
            }
            let fname = field.file_name().map(|s| s.to_string()).unwrap_or_else(|| {
                format!("upload_{}.jpg", chrono::Utc::now().timestamp_millis())
            });
            let safe_name = PathBuf::from(&fname)
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| !n.starts_with('.'))
                .unwrap_or("upload.jpg")
                .to_string();
            let part = upload_dir.join(format!(".mora-upload-{}.part", uuid::Uuid::new_v4()));
            parts.push(part.clone());
            let (sha256, size) = receive_upload(&mut field, &part).await?;
            if size > 0 {
                received.push((part, safe_name, sha256, size));
            }
        }
        let actor_user_id = actor.pick(client_actor);

        let mut saved_ids = Vec::new();
        let mut fresh = Vec::new();
        let mut needs_restack = false;
        for (part, name, sha256, size) in received {
            if let Some(existing) = state.db.find_active_asset_by_sha256(&vault_id, &sha256)? {
                saved_ids.push(existing.id);
                continue;
            }
            let (dest, file_name) = place_upload(&part, &upload_dir, &name)
                .map_err(|e| MoraError::BadRequest(format!("write failed: {e}")))?;
            let rel_path = format!("Uploads/{file_name}");
            let mtime_ms = std::fs::metadata(&dest)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            let file =
                media::scan_file_with_hash(&dest, &rel_path, size as i64, mtime_ms, Some(sha256));
            match state
                .db
                .upsert_scanned_with_ids(&vault_id, &actor_user_id, &[file])
            {
                Ok((_, _, ids)) => fresh.extend(ids),
                Err(e) => {
                    let _ = std::fs::remove_file(&dest);
                    return Err(e.into());
                }
            }
            let asset = state.db.get_asset_by_path(&vault_id, &rel_path)?;
            saved_ids.push(asset.id);
            needs_restack = true;
        }
        Ok::<_, ApiError>((saved_ids, fresh, needs_restack))
    }
    .await;
    for part in &parts {
        let _ = std::fs::remove_file(part);
    }
    let (saved_ids, fresh, needs_restack) = result?;
    if needs_restack {
        state.db.restack_vault(&vault_id)?;
    }

    library::index_new_images(&state.gpu, &state.indexer, fresh);
    let mut saved = Vec::new();
    for id in saved_ids {
        saved.push(state.db.get_asset(&id)?);
    }
    Ok(Json(saved))
}

/// Stream one multipart file to `part` while hashing it: `(sha256 hex, bytes)`.
async fn receive_upload(
    field: &mut axum::extract::multipart::Field<'_>,
    part: &FsPath,
) -> Result<(String, u64), ApiError> {
    use sha2::{Digest, Sha256};
    use tokio::io::AsyncWriteExt;
    let io_err = |e: std::io::Error| MoraError::BadRequest(format!("write failed: {e}"));
    let mut out = tokio::fs::File::create(part).await.map_err(io_err)?;
    let mut hasher = Sha256::new();
    let mut size = 0u64;
    while let Some(chunk) = field
        .chunk()
        .await
        .map_err(|e| MoraError::BadRequest(format!("read upload error: {e}")))?
    {
        hasher.update(&chunk);
        size += chunk.len() as u64;
        out.write_all(&chunk).await.map_err(io_err)?;
    }
    out.flush().await.map_err(io_err)?;
    Ok((format!("{:x}", hasher.finalize()), size))
}

/// Move `part` to the first free `name`, `name (2)`, ... in `dir`. The name is claimed
/// with `create_new` first, so an existing file is never overwritten.
fn place_upload(part: &FsPath, dir: &FsPath, name: &str) -> std::io::Result<(PathBuf, String)> {
    for n in 1.. {
        let candidate = zip::numbered_name(name, n);
        let dest = dir.join(&candidate);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest)
        {
            Ok(_) => {
                std::fs::rename(part, &dest)?;
                return Ok((dest, candidate));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!("unbounded range")
}

#[derive(Deserialize)]
struct ListAssetsQuery {
    #[serde(default)]
    include_trashed: bool,
    /// Stack covers only (default). `stacked=false` returns every layer.
    #[serde(default = "default_true")]
    stacked: bool,
}

#[derive(Deserialize)]
struct CreateAssetBody {
    #[serde(default)]
    uploaded_by_user_id: Option<String>,
    rel_path: String,
    mime_type: String,
    sha256: Option<String>,
    width: Option<i64>,
    height: Option<i64>,
}

async fn list_vault_assets(
    State(state): State<AppState>,
    reader: Reader,
    Path(vault_id): Path<String>,
    Query(q): Query<ListAssetsQuery>,
) -> ApiResult<Vec<Asset>> {
    reader.check_vault(&state.db, &vault_id)?;
    Ok(Json(state.db.list_vault_assets(
        &vault_id,
        q.include_trashed,
        q.stacked,
    )?))
}

#[derive(Deserialize)]
struct TimelineQuery {
    vault_id: Option<String>,
    #[serde(default)]
    trashed: bool,
    #[serde(default)]
    favorites: bool,
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    geotagged: bool,
    #[serde(default = "default_true")]
    stacked: bool,
}

async fn list_timeline(
    State(state): State<AppState>,
    reader: Reader,
    Query(q): Query<TimelineQuery>,
) -> ApiResult<Vec<Asset>> {
    if let Some(v) = &q.vault_id {
        reader.check_vault(&state.db, v)?;
    }
    let mut assets = state.db.list_timeline_assets(
        q.vault_id.as_deref(),
        q.trashed,
        q.favorites,
        q.archived,
        q.geotagged,
        q.stacked,
    )?;
    if let Some(ids) = reader.vault_ids(&state.db)? {
        assets.retain(|a| ids.contains(&a.vault_id));
    }
    Ok(Json(assets))
}

#[derive(Deserialize)]
struct MapPointsQuery {
    #[serde(default)]
    vault_id: Option<String>,
}

async fn list_map_points(
    State(state): State<AppState>,
    reader: Reader,
    Query(q): Query<MapPointsQuery>,
) -> ApiResult<Vec<MapPoint>> {
    if let Some(v) = &q.vault_id {
        reader.check_vault(&state.db, v)?;
    }
    let mut points = state.db.list_map_points(q.vault_id.as_deref())?;
    if let Some(ids) = reader.vault_ids(&state.db)? {
        points.retain(|p| ids.contains(&p.vault_id));
    }
    Ok(Json(points))
}

async fn get_asset(
    State(state): State<AppState>,
    reader: Reader,
    Path(asset_id): Path<String>,
) -> ApiResult<Asset> {
    let asset = state.db.get_asset(&asset_id)?;
    reader.check_vault(&state.db, &asset.vault_id)?;
    Ok(Json(asset))
}

async fn list_asset_albums(
    State(state): State<AppState>,
    reader: Reader,
    Path(asset_id): Path<String>,
) -> ApiResult<Vec<Album>> {
    let asset = state.db.get_asset(&asset_id)?;
    reader.check_vault(&state.db, &asset.vault_id)?;
    visible_albums(&state.db, &reader, state.db.albums_for_asset(&asset_id)?)
}

#[derive(Deserialize)]
struct PatchAssetBody {
    #[serde(default)]
    actor_user_id: Option<String>,
    #[serde(default, deserialize_with = "mora_core::double_option")]
    latitude: Option<Option<f64>>,
    #[serde(default, deserialize_with = "mora_core::double_option")]
    longitude: Option<Option<f64>>,
    #[serde(flatten)]
    patch: AssetPatch,
}

async fn patch_asset(
    State(state): State<AppState>,
    actor: Actor,
    Path(asset_id): Path<String>,
    Json(body): Json<PatchAssetBody>,
) -> ApiResult<Asset> {
    let mut patch = body.patch;
    patch.latitude = body.latitude.flatten();
    patch.longitude = body.longitude.flatten();
    patch.clear_location |= body.latitude == Some(None) || body.longitude == Some(None);
    Ok(Json(state.db.patch_asset(
        &asset_id,
        &actor.pick(body.actor_user_id),
        patch,
    )?))
}

#[derive(Deserialize)]
struct BatchAssetsBody {
    #[serde(default)]
    actor_user_id: Option<String>,
    #[serde(default)]
    asset_ids: Vec<String>,
    action: String,
    album_id: Option<String>,
    tags: Option<Vec<String>>,
    recipe_params: Option<Value>,
    /// `trash` / `restore`: `stack` (default) or `layer`
    #[serde(default = "library::default_scope")]
    scope: String,
    /// `apply_recipe`: full multi-stage pipeline
    #[serde(default)]
    stages: Option<Value>,
    #[serde(default)]
    create_virtual_copy: bool,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    grain_seed: Option<i64>,
    /// `apply_recipe` target when `asset_ids` is empty: a whole trip
    #[serde(default)]
    trip_folder: Option<String>,
    #[serde(default)]
    vault_id: Option<String>,
    /// `shift_time_minutes`
    #[serde(default)]
    minutes: Option<i64>,
    /// `set_location`
    #[serde(default, deserialize_with = "mora_core::double_option")]
    latitude: Option<Option<f64>>,
    #[serde(default, deserialize_with = "mora_core::double_option")]
    longitude: Option<Option<f64>>,
}

async fn batch_assets(
    State(state): State<AppState>,
    reader: Reader,
    actor: Actor,
    Json(body): Json<BatchAssetsBody>,
) -> ApiResult<Value> {
    let actor_id = actor.pick(body.actor_user_id.clone());
    let patch_all = |patch: AssetPatch| {
        body.asset_ids
            .iter()
            .filter(|id| state.db.patch_asset(id, &actor_id, patch.clone()).is_ok())
            .count()
    };
    let mut created: Vec<Asset> = Vec::new();
    let affected = match body.action.as_str() {
        "favorite" => patch_all(AssetPatch {
            is_favorite: Some(true),
            ..Default::default()
        }),
        "unfavorite" => patch_all(AssetPatch {
            is_favorite: Some(false),
            ..Default::default()
        }),
        "archive" => patch_all(AssetPatch {
            is_archived: Some(true),
            ..Default::default()
        }),
        "unarchive" => patch_all(AssetPatch {
            is_archived: Some(false),
            ..Default::default()
        }),
        "trash" => state
            .db
            .trash_assets(
                &body.asset_ids,
                &actor_id,
                &body.scope,
                Some("Batch moved to Shared Trash".into()),
            )?
            .len(),
        "restore" => state
            .db
            .restore_assets(&body.asset_ids, &[], &actor_id, &body.scope)?
            .len(),
        "add_to_album" => match &body.album_id {
            Some(alb_id) => {
                checked_album(&state.db, &reader, alb_id)?;
                check_album_inputs(&state.db, &reader, &body.asset_ids)?;
                state.db.add_assets_to_album(alb_id, &body.asset_ids)?;
                body.asset_ids.len()
            }
            None => 0,
        },
        "shift_time_minutes" => {
            let minutes = body
                .minutes
                .ok_or_else(|| MoraError::BadRequest("minutes is required".into()))?;
            body.asset_ids
                .iter()
                .filter(|id| {
                    state.db.get_asset(id).is_ok_and(|a| {
                        let taken = a.taken_at.unwrap_or(a.created_at)
                            + chrono::Duration::minutes(minutes);
                        let patch = AssetPatch {
                            taken_at: Some(Some(taken)),
                            ..Default::default()
                        };
                        state.db.patch_asset(id, &actor_id, patch).is_ok()
                    })
                })
                .count()
        }
        "clear_location" => patch_all(AssetPatch {
            clear_location: true,
            ..Default::default()
        }),
        "set_location" => match (body.latitude, body.longitude) {
            (Some(None), Some(None)) => patch_all(AssetPatch {
                clear_location: true,
                ..Default::default()
            }),
            (Some(Some(lat)), Some(Some(lng))) => patch_all(AssetPatch {
                latitude: Some(lat),
                longitude: Some(lng),
                ..Default::default()
            }),
            _ => {
                return Err(
                    MoraError::BadRequest("latitude and longitude are required".into()).into(),
                );
            }
        },
        "add_tags" => match &body.tags {
            Some(tags) => body
                .asset_ids
                .iter()
                .filter(|id| state.db.add_asset_tags(id, tags, "user").is_ok())
                .count(),
            None => 0,
        },
        "apply_recipe" => {
            let targets: Vec<String> = if !body.asset_ids.is_empty() {
                body.asset_ids.clone()
            } else if let Some(album) = &body.album_id {
                checked_album(&state.db, &reader, album)?;
                state
                    .db
                    .list_album_assets(album)?
                    .into_iter()
                    .map(|a| a.id)
                    .collect()
            } else if let Some(trip) = &body.trip_folder {
                state.db.trip_cover_ids(trip, body.vault_id.as_deref())?
            } else {
                vec![]
            };
            let stock = body
                .recipe_params
                .as_ref()
                .and_then(|p| p.get("film_stock"))
                .and_then(|v| v.as_str())
                .unwrap_or("kodak_portra_400")
                .to_string();
            let name = body
                .name
                .clone()
                .unwrap_or_else(|| format!("Batch · {stock}"));
            let nodes = match (&body.stages, &body.recipe_params) {
                (None, Some(params)) => vec![RecipeNode {
                    id: "n1".into(),
                    plugin_id: "org.moraphotos.gpu-node".into(),
                    plugin_version: env!("CARGO_PKG_VERSION").into(),
                    enabled: true,
                    params: params.clone(),
                }],
                _ => vec![],
            };
            let stages = body.stages.clone().unwrap_or_else(|| json!([]));
            let seed = body.grain_seed.unwrap_or(42);
            let mut n = 0;
            for id in &targets {
                let res = if body.create_virtual_copy {
                    state
                        .db
                        .get_asset(id)
                        .and_then(|a| state.db.darkroom_source(&a.stack_id))
                        .and_then(|src| {
                            state.db.create_virtual_copy(
                                &src.id,
                                &name,
                                stages.clone(),
                                seed,
                                &actor_id,
                            )
                        })
                        .map(|a| created.push(a))
                } else {
                    state
                        .db
                        .save_recipe_full(
                            id,
                            &name,
                            nodes.clone(),
                            stages.clone(),
                            seed,
                            &actor_id,
                            true,
                        )
                        .map(|_| ())
                };
                if res.is_ok() {
                    n += 1;
                }
            }
            n
        }
        other => {
            return Err(MoraError::BadRequest(format!("unknown batch action: {other}")).into());
        }
    };
    Ok(Json(
        json!({ "action": body.action, "affected": affected, "created": created }),
    ))
}

async fn create_asset(
    State(state): State<AppState>,
    actor: Actor,
    Path(vault_id): Path<String>,
    Json(body): Json<CreateAssetBody>,
) -> ApiResult<Asset> {
    Ok(Json(state.db.insert_asset(
        &vault_id,
        &actor.pick(body.uploaded_by_user_id),
        &body.rel_path,
        &body.mime_type,
        body.sha256,
        body.width,
        body.height,
        None,
    )?))
}

#[derive(Deserialize)]
struct ThumbQuery {
    #[serde(default = "default_thumb_size")]
    size: u32,
    #[serde(default)]
    force: bool,
}

fn default_thumb_size() -> u32 {
    480
}

pub(crate) fn render_outcome_to_response(outcome: media::RenderOutcome) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&outcome.content_type)
            .unwrap_or_else(|_| HeaderValue::from_static("image/webp")),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=86400"),
    );
    if let Ok(v) = HeaderValue::from_str(&outcome.compute_node) {
        headers.insert("x-mora-compute-node", v);
    }
    if let Ok(v) = HeaderValue::from_str(&outcome.compute_device) {
        headers.insert("x-mora-compute-device", v);
    }
    if let Ok(v) = HeaderValue::from_str(&outcome.elapsed_ms) {
        headers.insert("x-mora-elapsed-ms", v);
    }
    if let Ok(v) = HeaderValue::from_str(&outcome.cache_status) {
        headers.insert("x-mora-cache", v);
    }
    (StatusCode::OK, headers, Body::from(outcome.bytes)).into_response()
}

async fn serve_thumbnail(
    State(state): State<AppState>,
    reader: Reader,
    Path(asset_id): Path<String>,
    Query(q): Query<ThumbQuery>,
) -> std::result::Result<Response, ApiError> {
    let _interactive = state.interactive_guard();
    let asset = state.db.get_asset(&asset_id)?;
    reader.check_vault(&state.db, &asset.vault_id)?;
    let size = q.size.clamp(128, 2400);
    let outcome = media::get_or_render_thumbnail(&state.gpu, &asset, size, q.force).await?;
    Ok(render_outcome_to_response(outcome))
}

#[derive(Deserialize)]
struct DarkroomPreviewBody {
    #[serde(default)]
    params: Value,
    #[serde(default = "default_darkroom_edge")]
    max_edge: u32,
    #[serde(default = "default_fmt")]
    format: String,
}

fn default_darkroom_edge() -> u32 {
    1080
}

fn default_fmt() -> String {
    "webp".to_string()
}

async fn darkroom_preview(
    State(state): State<AppState>,
    Path(asset_id): Path<String>,
    Json(body): Json<DarkroomPreviewBody>,
) -> std::result::Result<Response, ApiError> {
    let asset = state.db.get_asset(&asset_id)?;
    let max_edge = body.max_edge.clamp(320, 4096);
    let outcome =
        media::render_darkroom_preview(&state.gpu, &asset, &body.params, max_edge, &body.format)
            .await?;
    Ok(render_outcome_to_response(outcome))
}

#[derive(Deserialize, Default)]
struct TrashAssetBody {
    #[serde(default)]
    actor_user_id: Option<String>,
    reason: Option<String>,
    #[serde(default = "library::default_scope")]
    scope: String,
}

async fn trash_asset(
    State(state): State<AppState>,
    actor: Actor,
    Path(asset_id): Path<String>,
    body: Option<Json<TrashAssetBody>>,
) -> ApiResult<Asset> {
    let body = body.map(|b| b.0).unwrap_or(TrashAssetBody {
        scope: "stack".into(),
        ..Default::default()
    });
    state.db.trash_assets(
        std::slice::from_ref(&asset_id),
        &actor.pick(body.actor_user_id),
        &body.scope,
        body.reason,
    )?;
    Ok(Json(state.db.get_asset(&asset_id)?))
}

async fn restore_asset(
    State(state): State<AppState>,
    actor: Actor,
    Path(asset_id): Path<String>,
    body: Option<Json<TrashAssetBody>>,
) -> ApiResult<Asset> {
    let body = body.map(|b| b.0).unwrap_or(TrashAssetBody {
        scope: "stack".into(),
        ..Default::default()
    });
    state.db.restore_assets(
        std::slice::from_ref(&asset_id),
        &[],
        &actor.pick(body.actor_user_id),
        &body.scope,
    )?;
    Ok(Json(state.db.get_asset(&asset_id)?))
}

#[derive(Deserialize)]
struct SaveRecipeBody {
    name: String,
    #[serde(default)]
    nodes: Vec<RecipeNode>,
    #[serde(default)]
    stages: Option<Value>,
    #[serde(default)]
    grain_seed: Option<i64>,
    #[serde(default)]
    created_by_user_id: Option<String>,
    #[serde(default = "default_true")]
    is_active: bool,
}

async fn list_recipes(
    State(state): State<AppState>,
    Path(asset_id): Path<String>,
) -> ApiResult<Vec<mora_core::Recipe>> {
    Ok(Json(state.db.list_recipes_for_asset(&asset_id)?))
}

async fn save_recipe(
    State(state): State<AppState>,
    actor: Actor,
    Path(asset_id): Path<String>,
    Json(body): Json<SaveRecipeBody>,
) -> ApiResult<mora_core::Recipe> {
    Ok(Json(state.db.save_recipe_full(
        &asset_id,
        &body.name,
        body.nodes,
        body.stages.unwrap_or_else(|| json!([])),
        body.grain_seed.unwrap_or(42),
        &actor.pick(body.created_by_user_id),
        body.is_active,
    )?))
}

// ---------------------------------------------------------------------------
// Hybrid Multilingual Semantic + Lexical + EXIF Search
// ---------------------------------------------------------------------------

async fn hybrid_search(
    State(state): State<AppState>,
    reader: Reader,
    Query(mut q): Query<tools::SearchParams>,
) -> ApiResult<Vec<SearchHit>> {
    if let Some(v) = &q.vault_id {
        reader.check_vault(&state.db, v)?;
    }
    q.vault_ids = reader.vault_ids(&state.db)?;
    Ok(Json(tools::search_hits(&state.gpu, &q).await?))
}

async fn search_facets(State(state): State<AppState>) -> ApiResult<SearchFacets> {
    Ok(Json(state.db.search_facets()?))
}

// ---------------------------------------------------------------------------
// People & Pets Clustering + Cropped Avatars
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct ListEntitiesQuery {
    kind: Option<String>,
    #[serde(default)]
    include_hidden: bool,
}

async fn list_entities(
    State(state): State<AppState>,
    Query(q): Query<ListEntitiesQuery>,
) -> ApiResult<Vec<EntityCluster>> {
    Ok(Json(
        state
            .db
            .list_entities_filtered(q.kind.as_deref(), q.include_hidden)?,
    ))
}

#[derive(Deserialize)]
struct RenameEntityBody {
    name: Option<String>,
    hidden: Option<bool>,
    cover_detection_id: Option<String>,
}

async fn rename_entity(
    State(state): State<AppState>,
    Path(entity_id): Path<String>,
    Json(body): Json<RenameEntityBody>,
) -> ApiResult<Value> {
    state.db.rename_entity(&entity_id, body.name, body.hidden)?;
    if let Some(cov) = body.cover_detection_id {
        state.db.set_entity_cover(&entity_id, &cov)?;
    }
    Ok(Json(json!({ "updated": entity_id })))
}

async fn merge_entities(
    State(state): State<AppState>,
    Path((source_id, target_id)): Path<(String, String)>,
) -> ApiResult<Value> {
    state.db.merge_entities(&source_id, &target_id)?;
    Ok(Json(json!({ "merged": source_id, "into": target_id })))
}

async fn list_entity_assets(
    State(state): State<AppState>,
    Path(entity_id): Path<String>,
) -> ApiResult<Vec<Asset>> {
    Ok(Json(state.db.list_entity_assets(&entity_id)?))
}

#[derive(Deserialize)]
struct ReclusterBody {
    kind: String,
    #[serde(default)]
    threshold: Option<f32>,
}

/// Re-cluster unlocked detections at a new cosine threshold (0.5–0.95).
async fn recluster_entities(
    State(state): State<AppState>,
    Json(body): Json<ReclusterBody>,
) -> ApiResult<Vec<EntityCluster>> {
    let kind = match body.kind.as_str() {
        k @ ("person" | "pet") => k.to_string(),
        _ => return Err(MoraError::BadRequest("kind must be person or pet".into()).into()),
    };
    let default = if kind == "person" { 0.60 } else { 0.72 };
    let threshold = body.threshold.unwrap_or(default).clamp(0.5, 0.95);
    let db = state.db.clone();
    let out = tokio::task::spawn_blocking(move || db.recluster_entities(&kind, threshold))
        .await
        .map_err(|e| MoraError::BadRequest(e.to_string()))??;
    Ok(Json(out))
}

#[derive(Deserialize)]
struct MergeSuggestionsQuery {
    #[serde(default = "default_kind")]
    kind: String,
    #[serde(default = "default_suggestions")]
    limit: usize,
}

fn default_kind() -> String {
    "person".into()
}

fn default_suggestions() -> usize {
    20
}

async fn merge_suggestions(
    State(state): State<AppState>,
    Query(q): Query<MergeSuggestionsQuery>,
) -> ApiResult<Vec<MergeSuggestion>> {
    Ok(Json(state.db.entity_merge_suggestions(
        &q.kind,
        0.45,
        q.limit.clamp(1, 100),
    )?))
}

#[derive(Deserialize)]
struct PatchDetectionBody {
    #[serde(default)]
    entity_id: Option<String>,
    #[serde(default)]
    new_name: Option<String>,
    #[serde(default)]
    exclude_entity_id: Option<String>,
}

async fn patch_detection(
    State(state): State<AppState>,
    Path(detection_id): Path<String>,
    Json(body): Json<PatchDetectionBody>,
) -> ApiResult<AssetDetection> {
    Ok(Json(state.db.patch_detection(
        &detection_id,
        body.entity_id,
        body.new_name,
        body.exclude_entity_id,
    )?))
}

/// Rendered exports (contact sheets) saved by tools: `/api/v1/cache/{file}`.
async fn serve_cache_file(
    State(state): State<AppState>,
    Path(file): Path<String>,
) -> std::result::Result<Response, ApiError> {
    let safe = !file.is_empty()
        && !file.starts_with('.')
        && file
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if !safe {
        return Err(MoraError::BadRequest("invalid file name".into()).into());
    }
    let bytes = tokio::fs::read(state.cache_dir.join("exports").join(&file))
        .await
        .map_err(|_| MoraError::NotFound(format!("cache file {file}")))?;
    let ct = match file.rsplit('.').next().unwrap_or("") {
        "png" => "image/png",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        _ => "image/jpeg",
    };
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=31536000, immutable"),
    );
    Ok((StatusCode::OK, headers, Body::from(bytes)).into_response())
}

async fn list_asset_detections(
    State(state): State<AppState>,
    Path(asset_id): Path<String>,
) -> ApiResult<Vec<AssetDetection>> {
    Ok(Json(state.db.list_asset_detections(&asset_id)?))
}

async fn serve_detection_crop(
    State(state): State<AppState>,
    Path(detection_id): Path<String>,
) -> std::result::Result<Response, ApiError> {
    let det = state.db.get_detection(&detection_id)?;
    let bytes = media::get_or_render_detection_crop(&state.gpu, &det).await?;
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/webp"));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=86400"),
    );
    Ok((StatusCode::OK, headers, Body::from(bytes)).into_response())
}

// ---------------------------------------------------------------------------
// Albums & Public Share Links
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct CreateAlbumBody {
    title: String,
    #[serde(default)]
    description: String,
    vault_id: Option<String>,
    #[serde(default)]
    created_by_user_id: Option<String>,
    #[serde(default)]
    asset_ids: Vec<String>,
}

fn visible_albums(db: &MoraDb, reader: &Reader, mut albums: Vec<Album>) -> ApiResult<Vec<Album>> {
    if let Some(vaults) = reader.vault_ids(db)? {
        let denied = db.restricted_albums(&vaults)?;
        albums.retain(|a| !denied.contains(&a.id));
    }
    Ok(Json(albums))
}

fn checked_album(db: &MoraDb, reader: &Reader, id: &str) -> Result<Album, ApiError> {
    let album = db.get_album(id)?;
    if let Some(vault) = &album.vault_id {
        reader.check_vault(db, vault)?;
    }
    if let Some(vaults) = reader.vault_ids(db)?
        && db.restricted_albums(&vaults)?.contains(id)
    {
        return Err(MoraError::Forbidden("inaccessible album".into()).into());
    }
    Ok(album)
}

fn check_album_inputs(db: &MoraDb, reader: &Reader, ids: &[String]) -> Result<(), ApiError> {
    if !ids.is_empty()
        && let Some(vaults) = reader.vault_ids(db)?
    {
        db.check_album_inputs(&vaults, ids)?;
    }
    Ok(())
}

async fn list_albums(State(state): State<AppState>, reader: Reader) -> ApiResult<Vec<Album>> {
    visible_albums(&state.db, &reader, state.db.list_albums()?)
}

async fn reorder_album(
    State(state): State<AppState>,
    _actor: Actor,
    reader: Reader,
    Path(album_id): Path<String>,
    Json(body): Json<AlbumAssetsBody>,
) -> ApiResult<Album> {
    checked_album(&state.db, &reader, &album_id)?;
    check_album_inputs(&state.db, &reader, &body.asset_ids)?;
    Ok(Json(state.db.reorder_album(&album_id, &body.asset_ids)?))
}

async fn create_album(
    State(state): State<AppState>,
    reader: Reader,
    actor: Actor,
    Json(body): Json<CreateAlbumBody>,
) -> ApiResult<Album> {
    if let Some(vault) = &body.vault_id {
        reader.check_vault(&state.db, vault)?;
    }
    check_album_inputs(&state.db, &reader, &body.asset_ids)?;
    Ok(Json(state.db.create_album(
        &body.title,
        &body.description,
        body.vault_id,
        &actor.pick(body.created_by_user_id),
        &body.asset_ids,
    )?))
}

async fn get_album(
    State(state): State<AppState>,
    reader: Reader,
    Path(album_id): Path<String>,
) -> ApiResult<Album> {
    Ok(Json(checked_album(&state.db, &reader, &album_id)?))
}

#[derive(Deserialize)]
struct UpdateAlbumBody {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    /// `null` clears the explicit cover (falls back to the first photo).
    #[serde(default, deserialize_with = "mora_core::double_option")]
    cover_asset_id: Option<Option<String>>,
    /// `newest` | `oldest` | `custom`
    #[serde(default)]
    sort_order: Option<String>,
}

async fn update_album(
    State(state): State<AppState>,
    _actor: Actor,
    reader: Reader,
    Path(album_id): Path<String>,
    Json(body): Json<UpdateAlbumBody>,
) -> ApiResult<Album> {
    checked_album(&state.db, &reader, &album_id)?;
    if let Some(Some(id)) = &body.cover_asset_id {
        check_album_inputs(&state.db, &reader, std::slice::from_ref(id))?;
    }
    Ok(Json(state.db.update_album(
        &album_id,
        body.title,
        body.description,
        body.cover_asset_id,
        body.sort_order,
    )?))
}

async fn delete_album(
    State(state): State<AppState>,
    _actor: Actor,
    reader: Reader,
    Path(album_id): Path<String>,
) -> ApiResult<Value> {
    checked_album(&state.db, &reader, &album_id)?;
    state.db.delete_album(&album_id)?;
    Ok(Json(json!({ "deleted": album_id })))
}

async fn list_album_assets(
    State(state): State<AppState>,
    reader: Reader,
    Path(album_id): Path<String>,
) -> ApiResult<Vec<Asset>> {
    checked_album(&state.db, &reader, &album_id)?;
    Ok(Json(state.db.list_album_assets(&album_id)?))
}

#[derive(Deserialize)]
struct AlbumAssetsBody {
    asset_ids: Vec<String>,
}

async fn add_album_assets(
    State(state): State<AppState>,
    _actor: Actor,
    reader: Reader,
    Path(album_id): Path<String>,
    Json(body): Json<AlbumAssetsBody>,
) -> ApiResult<Album> {
    checked_album(&state.db, &reader, &album_id)?;
    check_album_inputs(&state.db, &reader, &body.asset_ids)?;
    Ok(Json(
        state.db.add_assets_to_album(&album_id, &body.asset_ids)?,
    ))
}

async fn remove_album_asset(
    State(state): State<AppState>,
    _actor: Actor,
    reader: Reader,
    Path((album_id, asset_id)): Path<(String, String)>,
) -> ApiResult<Album> {
    checked_album(&state.db, &reader, &album_id)?;
    Ok(Json(
        state.db.remove_asset_from_album(&album_id, &asset_id)?,
    ))
}

/// Remove photos (whole stacks) from an album.
async fn remove_album_assets(
    State(state): State<AppState>,
    _actor: Actor,
    reader: Reader,
    Path(album_id): Path<String>,
    Json(body): Json<AlbumAssetsBody>,
) -> ApiResult<Value> {
    checked_album(&state.db, &reader, &album_id)?;
    let removed = state
        .db
        .remove_assets_from_album(&album_id, &body.asset_ids)?;
    Ok(Json(json!({ "removed": removed })))
}

#[derive(Deserialize)]
struct AutoAlbumsBody {
    #[serde(default)]
    actor_user_id: Option<String>,
}

async fn auto_folder_albums(
    State(state): State<AppState>,
    reader: Reader,
    actor: Actor,
    body: Option<Json<AutoAlbumsBody>>,
) -> ApiResult<Vec<Album>> {
    let actor_id = actor.pick(body.and_then(|b| b.0.actor_user_id));
    visible_albums(&state.db, &reader, state.db.sync_folder_albums(&actor_id)?)
}

#[derive(Deserialize)]
struct CreateSharedLinkBody {
    title: String,
    album_id: Option<String>,
    asset_id: Option<String>,
    #[serde(default = "default_true")]
    allow_download: bool,
    expires_in_days: Option<i64>,
    #[serde(default)]
    created_by_user_id: Option<String>,
}

// A private album's existing share token is as sensitive as its contents.
// Public visitors who already have that token still use resolve_public_share.
async fn list_shared_links(
    State(state): State<AppState>,
    reader: Reader,
) -> ApiResult<Vec<SharedLink>> {
    let mut links = state.db.list_shared_links()?;
    if let Some(vaults) = reader.vault_ids(&state.db)? {
        let denied = state.db.restricted_albums(&vaults)?;
        links.retain(|link| {
            link.album_id.as_ref().is_none_or(|id| !denied.contains(id))
                && link.asset_id.as_ref().is_none_or(|id| {
                    state
                        .db
                        .check_album_inputs(&vaults, std::slice::from_ref(id))
                        .is_ok()
                })
        });
    }
    Ok(Json(links))
}

async fn create_shared_link(
    State(state): State<AppState>,
    reader: Reader,
    actor: Actor,
    Json(body): Json<CreateSharedLinkBody>,
) -> ApiResult<SharedLink> {
    if let Some(id) = &body.album_id {
        checked_album(&state.db, &reader, id)?;
    }
    if let Some(id) = &body.asset_id {
        check_album_inputs(&state.db, &reader, std::slice::from_ref(id))?;
    }
    Ok(Json(state.db.create_shared_link(
        &body.title,
        body.album_id,
        body.asset_id,
        body.allow_download,
        body.expires_in_days,
        &actor.pick(body.created_by_user_id),
    )?))
}

async fn delete_shared_link(
    State(state): State<AppState>,
    reader: Reader,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    if let Some(link) = state
        .db
        .list_shared_links()?
        .into_iter()
        .find(|l| l.id == id)
    {
        if let Some(album) = link.album_id {
            checked_album(&state.db, &reader, &album)?;
        }
        if let Some(asset) = link.asset_id {
            check_album_inputs(&state.db, &reader, &[asset])?;
        }
    }
    state.db.delete_shared_link(&id)?;
    Ok(Json(json!({ "deleted": id })))
}

fn shared_assets(db: &MoraDb, link: &SharedLink) -> mora_core::Result<Vec<Asset>> {
    if let Some(album_id) = &link.album_id {
        db.list_album_assets(album_id)
    } else if let Some(asset_id) = &link.asset_id {
        Ok(vec![db.get_asset(asset_id)?])
    } else {
        Ok(vec![])
    }
}

async fn resolve_public_share(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> ApiResult<Value> {
    let link = auth::live_share_link(&state.db, &token)?;
    let assets = shared_assets(&state.db, &link)?;
    Ok(Json(json!({ "link": link, "assets": assets })))
}

// ---------------------------------------------------------------------------
// ZIP downloads (stored, streamed from disk)
// ---------------------------------------------------------------------------

/// Stream the original files behind `assets` (virtual copies -> their source,
/// each file once, missing files skipped) as `{name}.zip`.
fn zip_response(db: &MoraDb, assets: Vec<Asset>, name: &str) -> Result<Response, ApiError> {
    let mut seen = HashSet::new();
    let entries: Vec<zip::ZipEntry> = assets
        .iter()
        .filter_map(|a| media::resolve_asset_file_path(db, a).ok())
        .filter(|p| seen.insert(p.clone()))
        .map(|path| zip::ZipEntry {
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "photo".into()),
            path,
        })
        .collect();
    if entries.is_empty() {
        return Err(MoraError::NotFound("no downloadable files".into()).into());
    }
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/zip"));
    if let Ok(v) = HeaderValue::from_str(&zip::content_disposition(name)) {
        headers.insert(header::CONTENT_DISPOSITION, v);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok((StatusCode::OK, headers, zip::stream(entries)).into_response())
}

#[derive(Deserialize)]
struct DownloadZipBody {
    #[serde(default)]
    asset_ids: Vec<String>,
    #[serde(default)]
    album_id: Option<String>,
    #[serde(default)]
    filename: Option<String>,
}

/// Selected photos and/or a whole album; assets in vaults the caller cannot read are left out.
async fn download_zip(
    State(state): State<AppState>,
    reader: Reader,
    Json(body): Json<DownloadZipBody>,
) -> Result<Response, ApiError> {
    let mut assets = Vec::new();
    for id in &body.asset_ids {
        match state.db.get_asset(id) {
            Ok(a) => assets.push(a),
            Err(MoraError::NotFound(_)) => {}
            Err(e) => return Err(e.into()),
        }
    }
    let mut title = None;
    if let Some(album_id) = &body.album_id {
        title = Some(checked_album(&state.db, &reader, album_id)?.title);
        assets.extend(state.db.list_album_assets(album_id)?);
    }
    if let Some(ids) = reader.vault_ids(&state.db)? {
        assets.retain(|a| ids.contains(&a.vault_id));
    }
    let name = body.filename.or(title).unwrap_or_else(|| "Mora photos".into());
    zip_response(&state.db, assets, &name)
}

/// Public: everything behind a share link, only when the link allows downloads.
async fn share_download_zip(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    let link = auth::live_share_link(&state.db, &token)?;
    if !link.allow_download {
        return Err(MoraError::Forbidden(auth::SHARE_DOWNLOAD_DISABLED.into()).into());
    }
    let assets = shared_assets(&state.db, &link)?;
    zip_response(&state.db, assets, &link.title)
}

// ---------------------------------------------------------------------------
// GPU Vision Batch Indexing & Smart AI Curation (Feeds Review Inbox)
// ---------------------------------------------------------------------------

#[derive(Deserialize, Default)]
struct VisionIndexQuery {
    #[serde(default)]
    force: bool,
    #[serde(default)]
    concurrency: Option<usize>,
}

async fn get_vision_status(State(state): State<AppState>) -> ApiResult<VisionIndexState> {
    Ok(Json(state.indexer.status()))
}

/// Index one physical layer per stack (stack covers), resumable via pause/resume.
/// Query (`?force=&concurrency=`) or JSON body `{ force?, concurrency? }`.
async fn start_vision_index(
    State(state): State<AppState>,
    Query(q): Query<VisionIndexQuery>,
    body: Option<Json<VisionIndexQuery>>,
) -> ApiResult<VisionIndexState> {
    let b = body.map(|b| b.0).unwrap_or_default();
    if let Some(n) = b.concurrency.or(q.concurrency) {
        state.indexer.set_concurrency(n);
    }
    state.indexer.resume();
    state.indexer.persist(&state.db, true);
    state.indexer.start(&state.gpu, q.force || b.force);
    Ok(Json(state.indexer.status()))
}

async fn pause_vision(State(state): State<AppState>) -> ApiResult<VisionIndexState> {
    state.indexer.pause();
    state.indexer.persist(&state.db, false);
    Ok(Json(state.indexer.status()))
}

async fn resume_vision(State(state): State<AppState>) -> ApiResult<VisionIndexState> {
    state.indexer.resume();
    state.indexer.persist(&state.db, true);
    state.indexer.start(&state.gpu, false);
    Ok(Json(state.indexer.status()))
}

// ---------------------------------------------------------------------------
// Background cache prewarming (thumbnails + video proxies)
// ---------------------------------------------------------------------------

async fn prewarm_thumbs(
    State(state): State<AppState>,
    body: Option<Json<prewarm::ThumbsRequest>>,
) -> ApiResult<prewarm::PrewarmPipelineState> {
    let req = body.map(|b| b.0).unwrap_or_default();
    Ok(Json(state.prewarm.start_thumbs(&state.gpu, req)?))
}

async fn prewarm_videos(
    State(state): State<AppState>,
    body: Option<Json<prewarm::VideosRequest>>,
) -> ApiResult<prewarm::PrewarmPipelineState> {
    let req = body.map(|b| b.0).unwrap_or_default();
    Ok(Json(state.prewarm.start_videos(&state.gpu, req)?))
}

async fn prewarm_status(State(state): State<AppState>) -> ApiResult<prewarm::PrewarmStatus> {
    Ok(Json(state.prewarm.status()))
}

async fn prewarm_pause(State(state): State<AppState>) -> ApiResult<prewarm::PrewarmStatus> {
    Ok(Json(state.prewarm.pause()))
}

async fn prewarm_resume(State(state): State<AppState>) -> ApiResult<prewarm::PrewarmStatus> {
    Ok(Json(state.prewarm.resume()))
}

async fn prewarm_cancel(State(state): State<AppState>) -> ApiResult<prewarm::PrewarmStatus> {
    Ok(Json(state.prewarm.cancel()))
}

/// Smart AI Curation pass: inspects vision-indexed quality/tags/scenes and submits
/// safe, human-approvable proposals into the Review Inbox.
async fn run_ai_curation(
    State(state): State<AppState>,
) -> ApiResult<Vec<mora_core::ReviewProposal>> {
    let assets = state
        .db
        .list_timeline_assets(None, false, false, false, false, true)?;
    if assets.is_empty() {
        return Ok(Json(vec![]));
    }
    let default_vault = assets[0].vault_id.clone();
    let mut created = Vec::new();

    // 1. Propose "Hero Shots" album from top-quality sharp frames
    let mut scored: Vec<&Asset> = assets
        .iter()
        .filter(|a| a.quality_score.unwrap_or(0.0) >= 65.0 && !a.is_blurry)
        .collect();
    scored.sort_by(|a, b| {
        b.quality_score
            .unwrap_or(0.0)
            .partial_cmp(&a.quality_score.unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let hero_ids: Vec<String> = scored.iter().take(6).map(|a| a.id.clone()).collect();
    if hero_ids.len() >= 3 {
        created.push(state.db.create_proposal(NewReviewProposal {
            vault_id: default_vault.clone(),
            kind: "create_album".into(),
            target_asset_ids: hero_ids,
            payload: json!({ "title": "AI Picks · Sharpest Highlights" }),
            rationale: "Selected highest-clarity frames with balanced exposure across your recent trips.".into(),
            confidence: Some(0.91),
            created_by_plugin_id: "org.moraphotos.vlm-curator".into(),
        })?);
    }

    // 2. Propose Kodak Portra 400 / Vision3 500T film looks for snow/street/portrait shots
    let film_candidates: Vec<String> = assets
        .iter()
        .filter(|a| {
            !a.has_recipe
                && (a
                    .tags
                    .iter()
                    .any(|t| t == "snow" || t == "portrait" || t == "architecture"))
        })
        .take(3)
        .map(|a| a.id.clone())
        .collect();
    if !film_candidates.is_empty() {
        created.push(state.db.create_proposal(NewReviewProposal {
            vault_id: default_vault.clone(),
            kind: "apply_recipe".into(),
            target_asset_ids: film_candidates,
            payload: json!({
                "plugin_id": "org.moraphotos.gpu-node",
                "params": {
                    "film_stock": "kodak_portra_400",
                    "print_paper": "kodak_endura_premier",
                    "halation_amount": 1.1,
                    "grain_amount": 0.9
                }
            }),
            rationale: "Detected winter architecture & portrait tones well-suited to Kodak Portra 400 optical print emulation.".into(),
            confidence: Some(0.89),
            created_by_plugin_id: "org.moraphotos.vlm-curator".into(),
        })?);
    }

    // 3. Flag any blurry low-clarity frames as safe `suggest_trash` proposals (never auto-deleted!)
    let blurry_ids: Vec<String> = assets
        .iter()
        .filter(|a| a.is_blurry)
        .take(5)
        .map(|a| a.id.clone())
        .collect();
    if !blurry_ids.is_empty() {
        created.push(state.db.create_proposal(NewReviewProposal {
            vault_id: default_vault,
            kind: "suggest_trash".into(),
            target_asset_ids: blurry_ids,
            payload: json!({ "reason": "low_sharpness" }),
            rationale:
                "Low focus sharpness detected — review before moving to Shared Trash.".into(),
            confidence: Some(0.82),
            created_by_plugin_id: "org.moraphotos.vlm-curator".into(),
        })?);
    }

    Ok(Json(created))
}

// ---------------------------------------------------------------------------
// GPU Compute Nodes
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct ComputeNodeStatus {
    #[serde(flatten)]
    node: ComputeNode,
    online: bool,
    latency_ms: Option<u64>,
    health: Option<Value>,
}

#[derive(Deserialize)]
struct AddComputeNodeBody {
    name: String,
    endpoint_url: String,
    #[serde(default = "default_node_priority")]
    priority: i64,
}

fn default_node_priority() -> i64 {
    10
}

pub async fn sync_compute_node_manifest(
    db: &MoraDb,
    http: &reqwest::Client,
    endpoint_url: &str,
    token: Option<&str>,
) {
    let url = format!("{}/v1/manifest", endpoint_url.trim_end_matches('/'));
    let mut req = http.get(&url).timeout(Duration::from_secs(3));
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    if let Ok(resp) = req.send().await
        && resp.status().is_success()
        && let Ok(mut manifest) = resp.json::<PluginManifest>().await
    {
        manifest.endpoint_url = Some(endpoint_url.trim_end_matches('/').to_string());
        let _ = db.register_plugin(manifest);
    }
}

async fn list_compute_nodes(State(state): State<AppState>) -> ApiResult<Vec<ComputeNodeStatus>> {
    let nodes = state.db.list_compute_nodes()?;
    let mut results = Vec::with_capacity(nodes.len());
    for node in nodes {
        let t0 = Instant::now();
        let url = format!("{}/v1/health", node.endpoint_url);
        let probe = state
            .gpu
            .authed(state.http.get(&url))
            .timeout(Duration::from_secs(2))
            .send()
            .await;
        match probe {
            Ok(resp) if resp.status().is_success() => {
                let latency_ms = Some(t0.elapsed().as_millis() as u64);
                let health = resp.json::<Value>().await.ok();
                results.push(ComputeNodeStatus {
                    node,
                    online: true,
                    latency_ms,
                    health,
                });
            }
            _ => {
                results.push(ComputeNodeStatus {
                    node,
                    online: false,
                    latency_ms: None,
                    health: None,
                });
            }
        }
    }
    Ok(Json(results))
}

async fn add_compute_node(
    State(state): State<AppState>,
    Json(body): Json<AddComputeNodeBody>,
) -> ApiResult<ComputeNode> {
    let node = state
        .db
        .upsert_compute_node(&body.name, &body.endpoint_url, body.priority)?;
    sync_compute_node_manifest(
        &state.db,
        &state.http,
        &node.endpoint_url,
        state.gpu.token.as_deref(),
    )
    .await;
    Ok(Json(node))
}

async fn delete_compute_node(
    State(state): State<AppState>,
    Path(node_id): Path<String>,
) -> ApiResult<Value> {
    state.db.delete_compute_node(&node_id)?;
    Ok(Json(json!({ "deleted": node_id })))
}

#[derive(Deserialize)]
struct PrewarmQuery {
    #[serde(default = "default_thumb_size")]
    size: u32,
    #[serde(default)]
    force: bool,
}

async fn prewarm_vault_thumbs(
    State(state): State<AppState>,
    Path(vault_id): Path<String>,
    Query(q): Query<PrewarmQuery>,
) -> ApiResult<Value> {
    let t0 = Instant::now();
    let assets = state.db.list_vault_assets(&vault_id, false, true)?;
    let mut gpu_count = 0usize;
    let mut cpu_count = 0usize;
    let mut cache_hits = 0usize;
    let mut devices = Vec::new();

    for asset in &assets {
        let outcome =
            media::get_or_render_thumbnail(&state.gpu, asset, q.size.clamp(128, 2400), q.force)
                .await?;
        if outcome.cache_status == "HIT" {
            cache_hits += 1;
        } else if outcome.compute_device.contains("CUDA") || outcome.compute_device.contains("GPU")
        {
            gpu_count += 1;
        } else {
            cpu_count += 1;
        }
        if !devices.contains(&outcome.compute_device) {
            devices.push(outcome.compute_device);
        }
    }

    Ok(Json(json!({
        "vault_id": vault_id,
        "total_assets": assets.len(),
        "gpu_rendered": gpu_count,
        "cpu_fallback": cpu_count,
        "cache_hits": cache_hits,
        "devices": devices,
        "total_elapsed_ms": t0.elapsed().as_millis(),
    })))
}

// ---------------------------------------------------------------------------
// Plugins, Pull Queue, Review Inbox, Webhooks & Audit Log
// ---------------------------------------------------------------------------

async fn list_plugins(State(state): State<AppState>) -> ApiResult<Vec<mora_core::PluginRecord>> {
    Ok(Json(state.db.list_plugins()?))
}

async fn register_plugin(
    State(state): State<AppState>,
    Json(manifest): Json<PluginManifest>,
) -> ApiResult<mora_core::PluginRecord> {
    Ok(Json(state.db.register_plugin(manifest)?))
}

async fn get_plugin(
    State(state): State<AppState>,
    Path(plugin_id): Path<String>,
) -> ApiResult<mora_core::PluginRecord> {
    Ok(Json(state.db.get_plugin(&plugin_id)?))
}

#[derive(Deserialize)]
struct ListJobsQuery {
    #[serde(default = "default_job_limit")]
    limit: i64,
}

fn default_job_limit() -> i64 {
    50
}

async fn list_jobs(
    State(state): State<AppState>,
    Query(q): Query<ListJobsQuery>,
) -> ApiResult<Vec<mora_core::Job>> {
    Ok(Json(state.db.list_jobs(q.limit)?))
}

async fn enqueue_job(
    State(state): State<AppState>,
    Json(req): Json<NewJob>,
) -> ApiResult<mora_core::Job> {
    Ok(Json(state.db.enqueue_job(req)?))
}

async fn claim_jobs(
    State(state): State<AppState>,
    Json(req): Json<ClaimJobsRequest>,
) -> ApiResult<Vec<mora_core::Job>> {
    Ok(Json(state.db.claim_jobs(req)?))
}

#[derive(Deserialize)]
struct HeartbeatBody {
    worker_id: String,
    #[serde(default = "default_lease")]
    lease_seconds: i64,
}

fn default_lease() -> i64 {
    120
}

async fn heartbeat_job(
    State(state): State<AppState>,
    Path(job_id): Path<String>,
    Json(body): Json<HeartbeatBody>,
) -> ApiResult<mora_core::Job> {
    Ok(Json(state.db.heartbeat_job(
        &job_id,
        &body.worker_id,
        body.lease_seconds,
    )?))
}

#[derive(Deserialize)]
struct CompleteJobBody {
    worker_id: String,
    #[serde(default)]
    result: Value,
}

async fn complete_job(
    State(state): State<AppState>,
    Path(job_id): Path<String>,
    Json(body): Json<CompleteJobBody>,
) -> ApiResult<mora_core::Job> {
    Ok(Json(state.db.complete_job(
        &job_id,
        &body.worker_id,
        body.result,
    )?))
}

#[derive(Deserialize)]
struct FailJobBody {
    worker_id: String,
    error: String,
    #[serde(default = "default_true")]
    retryable: bool,
}

async fn fail_job(
    State(state): State<AppState>,
    Path(job_id): Path<String>,
    Json(body): Json<FailJobBody>,
) -> ApiResult<mora_core::Job> {
    Ok(Json(state.db.fail_job(
        &job_id,
        &body.worker_id,
        &body.error,
        body.retryable,
    )?))
}

#[derive(Deserialize)]
struct ListReviewsQuery {
    status: Option<ProposalStatus>,
}

async fn list_reviews(
    State(state): State<AppState>,
    Query(q): Query<ListReviewsQuery>,
) -> ApiResult<Vec<mora_core::ReviewProposal>> {
    Ok(Json(state.db.list_proposals(q.status)?))
}

async fn create_review(
    State(state): State<AppState>,
    Json(req): Json<NewReviewProposal>,
) -> ApiResult<mora_core::ReviewProposal> {
    Ok(Json(state.db.create_proposal(req)?))
}

#[derive(Deserialize)]
struct ResolveReviewBody {
    #[serde(default)]
    actor_user_id: Option<String>,
    approve: bool,
}

async fn resolve_review(
    State(state): State<AppState>,
    actor: Actor,
    Path(proposal_id): Path<String>,
    Json(body): Json<ResolveReviewBody>,
) -> ApiResult<mora_core::ReviewProposal> {
    Ok(Json(state.db.resolve_proposal(
        &proposal_id,
        &actor.pick(body.actor_user_id),
        body.approve,
    )?))
}

#[derive(Deserialize)]
struct CreateWebhookBody {
    name: String,
    url: String,
    #[serde(default = "default_secret")]
    secret: String,
    #[serde(default)]
    events: Vec<String>,
}

fn default_secret() -> String {
    "mora_whsec_demo".to_string()
}

async fn list_webhooks(State(state): State<AppState>) -> ApiResult<Vec<WebhookEndpoint>> {
    Ok(Json(state.db.list_webhooks()?))
}

async fn create_webhook(
    State(state): State<AppState>,
    Json(body): Json<CreateWebhookBody>,
) -> ApiResult<WebhookEndpoint> {
    Ok(Json(state.db.create_webhook(
        &body.name,
        &body.url,
        &body.secret,
        body.events,
    )?))
}

async fn delete_webhook(State(state): State<AppState>, Path(id): Path<String>) -> ApiResult<Value> {
    state.db.delete_webhook(&id)?;
    Ok(Json(json!({ "deleted": id })))
}

#[derive(Deserialize)]
struct AuditQuery {
    #[serde(default = "default_audit_limit")]
    limit: i64,
}

fn default_audit_limit() -> i64 {
    60
}

async fn list_audit(
    State(state): State<AppState>,
    Query(q): Query<AuditQuery>,
) -> ApiResult<Vec<AuditEntry>> {
    Ok(Json(state.db.list_audit_log(q.limit)?))
}

/// Seed household users, Family Shared Archive, folder albums, and sample AI review proposal.
pub fn seed_demo_data(db: &MoraDb, scan_dir: Option<&PathBuf>) -> mora_core::Result<()> {
    if !db.list_users()?.is_empty() {
        return Ok(());
    }
    let lucas = db.create_user_with_role("lucas@moraphotos.com", "Lucas (Owner)", "owner")?;
    let partner =
        db.create_user_with_role("partner@moraphotos.com", "Partner (Co-Admin)", "co_admin")?;

    let root_str = scan_dir.map(|p| p.to_string_lossy().to_string());
    let family = db.create_vault(
        "Family Shared Archive",
        VaultKind::Shared,
        &lucas.id,
        root_str.clone(),
        false,
    )?;
    db.add_vault_member(&family.id, &partner.id, VaultRole::CoAdmin, true)?;

    let _personal = db.create_vault(
        "Lucas Personal",
        VaultKind::Personal,
        &lucas.id,
        None,
        false,
    )?;

    let first_asset_id = if let Some(dir) = scan_dir
        && dir.exists()
    {
        let report = media::scan_vault_directory(db, &family.id, &lucas.id)?;
        tracing::info!(
            "Scanned {} photos from {} ({} added, {} stacks)",
            report.scanned,
            report.root_path,
            report.added,
            report.stack_stats.total_stacks
        );
        db.list_vault_assets(&family.id, false, true)?
            .into_iter()
            .next()
            .map(|a| a.id)
    } else {
        None
    };

    if let Some(asset_id) = first_asset_id {
        db.create_proposal(NewReviewProposal {
            vault_id: family.id,
            kind: "apply_recipe".into(),
            target_asset_ids: vec![asset_id],
            payload: json!({
                "plugin_id": "org.moraphotos.gpu-node",
                "params": {
                    "film_stock": "kodak_portra_400",
                    "print_paper": "kodak_endura_premier",
                    "halation_amount": 1.2
                }
            }),
            rationale: "Natural daylight contrast pairs cleanly with Kodak Portra 400 + Endura Premier print curve.".into(),
            confidence: Some(0.93),
            created_by_plugin_id: "org.moraphotos.vlm-curator".into(),
        })?;
    }

    Ok(())
}
