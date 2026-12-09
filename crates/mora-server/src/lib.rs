pub mod auth;
pub mod darkroom;
pub mod indexer;
pub mod library;
pub mod media;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router, middleware};
use mora_core::{
    Album, Asset, AssetDetection, AssetPatch, AuditEntry, ClaimJobsRequest, ComputeNode,
    EntityCluster, MoraDb, MoraError, NewJob, NewReviewProposal, PluginManifest, ProposalStatus,
    RecipeNode, SearchFacets, SearchHit, SharedLink, VaultKind, VaultRole, WebhookEndpoint,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

use crate::auth::Actor;
use crate::indexer::{VisionIndexState, VisionIndexer};
use crate::media::Gpu;

/// Runtime options for the HTTP server.
#[derive(Clone, Default)]
pub struct ServerConfig {
    pub cache_dir: PathBuf,
    pub web_dist: Option<PathBuf>,
    /// GPU-side mount of the NAS archive; enables `source_path` instead of uploads.
    pub nas_gpu_root: Option<String>,
    pub gpu_token: Option<String>,
    /// `--dev-no-auth` / `--demo-seed`: no login, actor falls back to the owner.
    pub auth_disabled: bool,
    /// Archive root attached to the household vault on first-run setup.
    pub scan_dir: Option<PathBuf>,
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
}

pub struct ApiError(pub MoraError);

impl From<MoraError> for ApiError {
    fn from(err: MoraError) -> Self {
        Self(err)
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

/// Run a vault scan in the background (startup rescan, first-run setup).
pub fn spawn_scan(db: MoraDb, vault_id: String, actor_user_id: String) {
    tokio::task::spawn_blocking(move || {
        match media::scan_vault_directory(&db, &vault_id, &actor_user_id) {
            Ok(r) => tracing::info!(
                "Scanned {}: {} files ({} new, {} changed, {} unchanged), {} stacks in {} ms",
                r.root_path,
                r.scanned,
                r.added,
                r.updated,
                r.unchanged,
                r.stack_stats.total_stacks,
                r.elapsed_ms
            ),
            Err(e) => tracing::warn!("background scan of {vault_id} failed: {e}"),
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
        db: db.clone(),
        http: http.clone(),
        cache_dir: cfg.cache_dir.clone(),
        nas_gpu_root: cfg.nas_gpu_root.clone(),
        token: cfg.gpu_token.clone(),
    };
    let state = AppState {
        db,
        cache_dir: cfg.cache_dir.clone(),
        http,
        gpu,
        indexer: Arc::new(VisionIndexer::default()),
        auth_disabled: cfg.auth_disabled,
        scan_dir: cfg.scan_dir.clone(),
    };
    let big_body = DefaultBodyLimit::max(200 * 1024 * 1024);

    let api = Router::new()
        .route("/health", get(health))
        .route("/auth/status", get(auth::status))
        .route("/auth/setup", post(auth::setup))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/invite", post(auth::create_invite))
        .route("/auth/invite/{token}", get(auth::get_invite))
        .route("/auth/accept-invite", post(auth::accept_invite))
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
            post(upload_to_vault).layer(big_body),
        )
        .route(
            "/vaults/{vault_id}/assets",
            get(list_vault_assets).post(create_asset),
        )
        .route("/timeline", get(list_timeline))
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
        .route("/albums", get(list_albums).post(create_album))
        .route("/albums/auto-from-folders", post(auto_folder_albums))
        .route("/albums/{album_id}", get(get_album).delete(delete_album))
        .route(
            "/albums/{album_id}/assets",
            get(list_album_assets).post(add_album_assets),
        )
        .route(
            "/albums/{album_id}/assets/{asset_id}",
            delete(remove_album_asset),
        )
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
        .route("/audit", get(list_audit));

    let mut app = Router::new()
        .nest("/api/v1", api)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_session,
        ))
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
        .with_state(state);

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

async fn list_vaults(State(state): State<AppState>) -> ApiResult<Vec<mora_core::Vault>> {
    Ok(Json(state.db.list_vaults()?))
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
    actor: Actor,
    Path(vault_id): Path<String>,
    body: Option<Json<ScanVaultBody>>,
) -> ApiResult<media::ScanReport> {
    let actor = actor.pick(body.and_then(|b| b.0.actor_user_id));
    let db = state.db.clone();
    let vid = vault_id.clone();
    let report =
        tokio::task::spawn_blocking(move || media::scan_vault_directory(&db, &vid, &actor))
            .await
            .map_err(|e| MoraError::BadRequest(e.to_string()))??;
    Ok(Json(report))
}

/// Real drag-and-drop multipart file upload into a Vault.
async fn upload_to_vault(
    State(state): State<AppState>,
    actor: Actor,
    Path(vault_id): Path<String>,
    mut multipart: Multipart,
) -> ApiResult<Vec<Asset>> {
    let vault = state.db.get_vault(&vault_id)?;
    let root_dir = match vault.root_path {
        Some(ref p) => PathBuf::from(p),
        None => state.cache_dir.join("uploads").join(&vault_id),
    };
    let upload_subdir = root_dir.join("Uploads");
    tokio::fs::create_dir_all(&upload_subdir)
        .await
        .map_err(|e| MoraError::BadRequest(format!("cannot create upload dir: {e}")))?;

    let mut client_actor = None;
    let mut uploaded_files: Vec<(String, Vec<u8>)> = Vec::new();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| MoraError::BadRequest(format!("multipart error: {e}")))?
    {
        if field.name() == Some("actor_user_id") {
            client_actor = field.text().await.ok();
            continue;
        }
        let fname = field
            .file_name()
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("upload_{}.jpg", chrono::Utc::now().timestamp_millis()));
        let safe_name = PathBuf::from(&fname)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("upload.jpg")
            .to_string();
        let data = field
            .bytes()
            .await
            .map_err(|e| MoraError::BadRequest(format!("read upload error: {e}")))?;
        if !data.is_empty() {
            uploaded_files.push((safe_name, data.to_vec()));
        }
    }
    let actor_user_id = actor.pick(client_actor);

    let mut rel_paths = Vec::new();
    let mut files = Vec::new();
    for (safe_name, bytes) in uploaded_files {
        let dest = upload_subdir.join(&safe_name);
        tokio::fs::write(&dest, &bytes)
            .await
            .map_err(|e| MoraError::BadRequest(format!("write failed: {e}")))?;
        let rel_path = format!("Uploads/{safe_name}");
        let mtime_ms = std::fs::metadata(&dest)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        files.push(media::scan_file(
            &dest,
            &rel_path,
            bytes.len() as i64,
            mtime_ms,
        ));
        rel_paths.push(rel_path);
    }
    state
        .db
        .upsert_scanned_batch(&vault_id, &actor_user_id, &files)?;
    state.db.restack_vault(&vault_id)?;

    let mut saved = Vec::new();
    for rel in rel_paths {
        let asset = state.db.get_asset_by_path(&vault_id, &rel)?;
        // Immediately analyze with GPU Vision if online (best-effort)
        let _ = media::analyze_asset_with_gpu(&state.gpu, &asset).await;
        saved.push(state.db.get_asset(&asset.id)?);
    }
    Ok(Json(saved))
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
    Path(vault_id): Path<String>,
    Query(q): Query<ListAssetsQuery>,
) -> ApiResult<Vec<Asset>> {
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
    Query(q): Query<TimelineQuery>,
) -> ApiResult<Vec<Asset>> {
    Ok(Json(state.db.list_timeline_assets(
        q.vault_id.as_deref(),
        q.trashed,
        q.favorites,
        q.archived,
        q.geotagged,
        q.stacked,
    )?))
}

async fn get_asset(
    State(state): State<AppState>,
    Path(asset_id): Path<String>,
) -> ApiResult<Asset> {
    Ok(Json(state.db.get_asset(&asset_id)?))
}

#[derive(Deserialize)]
struct PatchAssetBody {
    #[serde(default)]
    actor_user_id: Option<String>,
    #[serde(flatten)]
    patch: AssetPatch,
}

async fn patch_asset(
    State(state): State<AppState>,
    actor: Actor,
    Path(asset_id): Path<String>,
    Json(body): Json<PatchAssetBody>,
) -> ApiResult<Asset> {
    Ok(Json(state.db.patch_asset(
        &asset_id,
        &actor.pick(body.actor_user_id),
        body.patch,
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
}

async fn batch_assets(
    State(state): State<AppState>,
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
                state.db.add_assets_to_album(alb_id, &body.asset_ids)?;
                body.asset_ids.len()
            }
            None => 0,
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
    Path(asset_id): Path<String>,
    Query(q): Query<ThumbQuery>,
) -> std::result::Result<Response, ApiError> {
    let asset = state.db.get_asset(&asset_id)?;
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

#[derive(Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
    camera: Option<String>,
    tag: Option<String>,
    vault_id: Option<String>,
    year: Option<String>,
    #[serde(default)]
    favorite: bool,
    #[serde(default)]
    has_recipe: bool,
    #[serde(default = "default_search_limit")]
    limit: usize,
}

fn default_search_limit() -> usize {
    60
}

async fn hybrid_search(
    State(state): State<AppState>,
    Query(q): Query<SearchQuery>,
) -> ApiResult<Vec<SearchHit>> {
    let all_assets = state.db.list_timeline_assets(
        q.vault_id.as_deref(),
        false,
        q.favorite,
        false,
        false,
        true,
    )?;

    let query_str = q.q.trim();
    // Scores are stored per layer; fold them onto stacks so covers match.
    let stack_of = state.db.stack_map()?;
    let lexical_hits: HashSet<String> = if !query_str.is_empty() {
        state
            .db
            .search_lexical_ids(query_str)?
            .into_iter()
            .filter_map(|id| stack_of.get(&id).cloned())
            .collect()
    } else {
        Default::default()
    };

    let mut semantic_scores: HashMap<String, f32> = HashMap::new();
    if !query_str.is_empty()
        && let Some(vec) = media::embed_text_with_gpu(&state.gpu, query_str).await
    {
        for (id, score) in state.db.score_semantic_embeddings(&vec)? {
            if let Some(sid) = stack_of.get(&id) {
                let e = semantic_scores.entry(sid.clone()).or_insert(score);
                *e = e.max(score);
            }
        }
    }

    let max_sem = semantic_scores.values().copied().fold(0.0f32, f32::max);

    let mut hits: Vec<SearchHit> = Vec::new();
    for asset in all_assets {
        if let Some(ref cam) = q.camera
            && !cam.is_empty()
            && asset.camera_model.as_deref() != Some(cam.as_str())
        {
            continue;
        }
        if let Some(ref tag) = q.tag
            && !tag.is_empty()
            && !asset.tags.iter().any(|t| t.eq_ignore_ascii_case(tag))
        {
            continue;
        }
        if let Some(ref yr) = q.year
            && !yr.is_empty()
        {
            let ts = asset.taken_at.unwrap_or(asset.created_at).to_rfc3339();
            if !ts.starts_with(yr.as_str()) {
                continue;
            }
        }
        if q.has_recipe && !asset.has_recipe {
            continue;
        }

        if query_str.is_empty() {
            hits.push(SearchHit {
                asset,
                score: 1.0,
                match_reasons: vec!["filter".into()],
            });
            continue;
        }

        let is_lex = lexical_hits.contains(&asset.stack_id);
        let sem = semantic_scores.get(&asset.stack_id).copied().unwrap_or(0.0);
        let mut reasons = Vec::new();

        let q_lower = query_str.to_lowercase();
        if !asset.ocr_text.is_empty() && asset.ocr_text.to_lowercase().contains(&q_lower) {
            reasons.push("ocr".into());
        }
        if asset.tags.iter().any(|t| t.contains(&q_lower)) {
            reasons.push("tag".into());
        }
        if asset.rel_path.to_lowercase().contains(&q_lower)
            || asset.caption.to_lowercase().contains(&q_lower)
        {
            reasons.push("metadata".into());
        }
        if sem >= (max_sem - 0.045).max(0.06) && sem > 0.05 {
            reasons.push(format!("semantic {:.0}%", (sem * 100.0).clamp(0.0, 99.0)));
        }

        if is_lex || sem >= (max_sem - 0.05).max(0.065) {
            let combined = (sem as f64) + if is_lex { 0.35 } else { 0.0 };
            hits.push(SearchHit {
                asset,
                score: (combined * 1000.0).round() / 1000.0,
                match_reasons: reasons,
            });
        }
    }

    hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    hits.truncate(q.limit.clamp(1, 200));
    Ok(Json(hits))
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
}

async fn list_entities(
    State(state): State<AppState>,
    Query(q): Query<ListEntitiesQuery>,
) -> ApiResult<Vec<EntityCluster>> {
    Ok(Json(state.db.list_entities(q.kind.as_deref())?))
}

#[derive(Deserialize)]
struct RenameEntityBody {
    name: Option<String>,
    hidden: Option<bool>,
}

async fn rename_entity(
    State(state): State<AppState>,
    Path(entity_id): Path<String>,
    Json(body): Json<RenameEntityBody>,
) -> ApiResult<Value> {
    state.db.rename_entity(&entity_id, body.name, body.hidden)?;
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

async fn list_albums(State(state): State<AppState>) -> ApiResult<Vec<Album>> {
    Ok(Json(state.db.list_albums()?))
}

async fn create_album(
    State(state): State<AppState>,
    actor: Actor,
    Json(body): Json<CreateAlbumBody>,
) -> ApiResult<Album> {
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
    Path(album_id): Path<String>,
) -> ApiResult<Album> {
    Ok(Json(state.db.get_album(&album_id)?))
}

async fn delete_album(
    State(state): State<AppState>,
    Path(album_id): Path<String>,
) -> ApiResult<Value> {
    state.db.delete_album(&album_id)?;
    Ok(Json(json!({ "deleted": album_id })))
}

async fn list_album_assets(
    State(state): State<AppState>,
    Path(album_id): Path<String>,
) -> ApiResult<Vec<Asset>> {
    Ok(Json(state.db.list_album_assets(&album_id)?))
}

#[derive(Deserialize)]
struct AddAlbumAssetsBody {
    asset_ids: Vec<String>,
}

async fn add_album_assets(
    State(state): State<AppState>,
    Path(album_id): Path<String>,
    Json(body): Json<AddAlbumAssetsBody>,
) -> ApiResult<Album> {
    Ok(Json(
        state.db.add_assets_to_album(&album_id, &body.asset_ids)?,
    ))
}

async fn remove_album_asset(
    State(state): State<AppState>,
    Path((album_id, asset_id)): Path<(String, String)>,
) -> ApiResult<Album> {
    Ok(Json(
        state.db.remove_asset_from_album(&album_id, &asset_id)?,
    ))
}

#[derive(Deserialize)]
struct AutoAlbumsBody {
    #[serde(default)]
    actor_user_id: Option<String>,
}

async fn auto_folder_albums(
    State(state): State<AppState>,
    actor: Actor,
    body: Option<Json<AutoAlbumsBody>>,
) -> ApiResult<Vec<Album>> {
    let actor_id = actor.pick(body.and_then(|b| b.0.actor_user_id));
    Ok(Json(state.db.sync_folder_albums(&actor_id)?))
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

async fn list_shared_links(State(state): State<AppState>) -> ApiResult<Vec<SharedLink>> {
    Ok(Json(state.db.list_shared_links()?))
}

async fn create_shared_link(
    State(state): State<AppState>,
    actor: Actor,
    Json(body): Json<CreateSharedLinkBody>,
) -> ApiResult<SharedLink> {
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
    Path(id): Path<String>,
) -> ApiResult<Value> {
    state.db.delete_shared_link(&id)?;
    Ok(Json(json!({ "deleted": id })))
}

async fn resolve_public_share(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> ApiResult<Value> {
    let link = state.db.get_shared_link_by_token(&token)?;
    if let Some(exp) = link.expires_at
        && chrono::Utc::now() > exp
    {
        return Err(MoraError::Forbidden("shared link has expired".into()).into());
    }
    let assets = if let Some(ref album_id) = link.album_id {
        state.db.list_album_assets(album_id)?
    } else if let Some(ref asset_id) = link.asset_id {
        vec![state.db.get_asset(asset_id)?]
    } else {
        vec![]
    };
    Ok(Json(json!({ "link": link, "assets": assets })))
}

// ---------------------------------------------------------------------------
// GPU Vision Batch Indexing & Smart AI Curation (Feeds Review Inbox)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct VisionIndexQuery {
    #[serde(default)]
    force: bool,
}

async fn get_vision_status(State(state): State<AppState>) -> ApiResult<VisionIndexState> {
    Ok(Json(state.indexer.status()))
}

/// Index one physical layer per stack (stack covers), resumable via pause/resume.
async fn start_vision_index(
    State(state): State<AppState>,
    Query(q): Query<VisionIndexQuery>,
) -> ApiResult<VisionIndexState> {
    state.indexer.resume();
    state.indexer.start(&state.gpu, q.force);
    Ok(Json(state.indexer.status()))
}

async fn pause_vision(State(state): State<AppState>) -> ApiResult<VisionIndexState> {
    state.indexer.pause();
    Ok(Json(state.indexer.status()))
}

async fn resume_vision(State(state): State<AppState>) -> ApiResult<VisionIndexState> {
    state.indexer.resume();
    state.indexer.start(&state.gpu, false);
    Ok(Json(state.indexer.status()))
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

async fn list_audit(State(state): State<AppState>) -> ApiResult<Vec<AuditEntry>> {
    Ok(Json(state.db.list_audit_log(60)?))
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
