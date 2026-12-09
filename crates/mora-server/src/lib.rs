pub mod media;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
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

#[derive(Debug, Clone, Default, Serialize)]
pub struct VisionIndexState {
    pub running: bool,
    pub total: usize,
    pub completed: usize,
    pub failed: usize,
    pub last_error: Option<String>,
    pub elapsed_ms: u128,
}

#[derive(Clone)]
pub struct AppState {
    pub db: MoraDb,
    pub cache_dir: PathBuf,
    pub http: reqwest::Client,
    pub vision_status: Arc<Mutex<VisionIndexState>>,
}

struct ApiError(MoraError);

impl From<MoraError> for ApiError {
    fn from(err: MoraError) -> Self {
        Self(err)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match &self.0 {
            MoraError::NotFound(_) => StatusCode::NOT_FOUND,
            MoraError::Forbidden(_) => StatusCode::FORBIDDEN,
            MoraError::BadRequest(_) => StatusCode::BAD_REQUEST,
            MoraError::Conflict(_) => StatusCode::CONFLICT,
            MoraError::Database(_) | MoraError::Serde(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, Json(json!({ "error": self.0.to_string() }))).into_response()
    }
}

type ApiResult<T> = std::result::Result<Json<T>, ApiError>;

pub fn build_router(db: MoraDb, cache_dir: PathBuf, web_dist: Option<PathBuf>) -> Router {
    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(180))
        .build()
        .expect("reqwest client");

    let state = AppState {
        db,
        cache_dir,
        http,
        vision_status: Arc::new(Mutex::new(VisionIndexState::default())),
    };

    let api = Router::new()
        .route("/health", get(health))
        .route("/system/info", get(system_info))
        .route("/users", get(list_users).post(create_user))
        .route("/vaults", get(list_vaults).post(create_vault))
        .route(
            "/vaults/{vault_id}/members",
            get(list_vault_members).post(add_vault_member),
        )
        .route("/vaults/{vault_id}/scan", post(scan_vault))
        .route(
            "/vaults/{vault_id}/upload",
            post(upload_to_vault).layer(DefaultBodyLimit::max(100 * 1024 * 1024)),
        )
        .route(
            "/vaults/{vault_id}/assets",
            get(list_vault_assets).post(create_asset),
        )
        .route("/timeline", get(list_timeline))
        .route("/search", get(hybrid_search))
        .route("/search/facets", get(search_facets))
        .route("/assets/batch", post(batch_assets))
        .route("/assets/{asset_id}", get(get_asset).patch(patch_asset))
        .route("/assets/{asset_id}/original", get(serve_original))
        .route("/assets/{asset_id}/thumb", get(serve_thumbnail))
        .route(
            "/assets/{asset_id}/darkroom/preview",
            post(darkroom_preview),
        )
        .route("/assets/{asset_id}/trash", post(trash_asset))
        .route("/assets/{asset_id}/restore", post(restore_asset))
        .route("/assets/{asset_id}/purge", delete(purge_asset))
        .route(
            "/assets/{asset_id}/recipes",
            get(list_recipes).post(save_recipe),
        )
        .route("/assets/{asset_id}/detections", get(list_asset_detections))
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
        .route("/agent/curate", post(run_ai_curation))
        .route(
            "/compute/nodes",
            get(list_compute_nodes).post(add_compute_node),
        )
        .route("/compute/nodes/{node_id}", delete(delete_compute_node))
        .route("/compute/prewarm/{vault_id}", post(prewarm_vault_thumbs))
        .route("/plugins", get(list_plugins))
        .route("/plugins/register", post(register_plugin))
        .route("/plugins/{plugin_id}", get(get_plugin))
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
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    if let Some(dist_dir) = web_dist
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
    owner_user_id: String,
    root_path: Option<String>,
    #[serde(default)]
    read_only_fs: bool,
}

async fn list_vaults(State(state): State<AppState>) -> ApiResult<Vec<mora_core::Vault>> {
    Ok(Json(state.db.list_vaults()?))
}

async fn create_vault(
    State(state): State<AppState>,
    Json(body): Json<CreateVaultBody>,
) -> ApiResult<mora_core::Vault> {
    Ok(Json(state.db.create_vault(
        &body.name,
        body.kind,
        &body.owner_user_id,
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
    Path(vault_id): Path<String>,
    body: Option<Json<ScanVaultBody>>,
) -> ApiResult<media::ScanReport> {
    let actor = match body.and_then(|b| b.0.actor_user_id) {
        Some(id) => id,
        None => state
            .db
            .list_vault_members(&vault_id)?
            .into_iter()
            .next()
            .map(|m| m.user_id)
            .ok_or_else(|| MoraError::BadRequest("vault has no members".to_string()))?,
    };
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

    let mut actor_user_id = state
        .db
        .list_vault_members(&vault_id)?
        .into_iter()
        .next()
        .map(|m| m.user_id)
        .ok_or_else(|| MoraError::BadRequest("vault has no members".to_string()))?;

    let mut uploaded_files: Vec<(String, Vec<u8>)> = Vec::new();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| MoraError::BadRequest(format!("multipart error: {e}")))?
    {
        let field_name = field.name().unwrap_or("").to_string();
        if field_name == "actor_user_id" {
            if let Ok(txt) = field.text().await
                && !txt.trim().is_empty()
            {
                actor_user_id = txt.trim().to_string();
            }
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

    let mut saved = Vec::new();
    for (safe_name, bytes) in uploaded_files {
        let dest = upload_subdir.join(&safe_name);
        tokio::fs::write(&dest, &bytes)
            .await
            .map_err(|e| MoraError::BadRequest(format!("write failed: {e}")))?;

        let rel_path = format!("Uploads/{safe_name}");
        let (mime, media_type) = media::guess_mime_and_kind(&dest);
        let hash = media::sha256_file(&dest).ok();
        let dims = image::image_dimensions(&dest).ok();
        let meta = media::extract_exif_metadata(&dest);

        let (asset, _) = state.db.upsert_scanned_asset(
            &vault_id,
            &actor_user_id,
            &rel_path,
            mime,
            media_type,
            hash,
            dims.map(|(w, _)| w as i64),
            dims.map(|(_, h)| h as i64),
            meta.camera_make,
            meta.camera_model,
            meta.exif,
            meta.latitude,
            meta.longitude,
            meta.taken_at,
        )?;
        // Immediately analyze with GPU Vision if online (best-effort)
        let _ = media::analyze_asset_with_gpu(&state.db, &state.http, &state.cache_dir, &asset).await;
        saved.push(state.db.get_asset(&asset.id)?);
    }

    Ok(Json(saved))
}

#[derive(Deserialize)]
struct ListAssetsQuery {
    #[serde(default)]
    include_trashed: bool,
}

#[derive(Deserialize)]
struct CreateAssetBody {
    uploaded_by_user_id: String,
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
    Ok(Json(
        state.db.list_vault_assets(&vault_id, q.include_trashed)?,
    ))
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
    actor_user_id: String,
    #[serde(flatten)]
    patch: AssetPatch,
}

async fn patch_asset(
    State(state): State<AppState>,
    Path(asset_id): Path<String>,
    Json(body): Json<PatchAssetBody>,
) -> ApiResult<Asset> {
    Ok(Json(state.db.patch_asset(
        &asset_id,
        &body.actor_user_id,
        body.patch,
    )?))
}

#[derive(Deserialize)]
struct BatchAssetsBody {
    actor_user_id: String,
    asset_ids: Vec<String>,
    action: String,
    album_id: Option<String>,
    tags: Option<Vec<String>>,
    recipe_params: Option<Value>,
}

async fn batch_assets(
    State(state): State<AppState>,
    Json(body): Json<BatchAssetsBody>,
) -> ApiResult<Value> {
    let mut affected = 0usize;
    match body.action.as_str() {
        "favorite" => {
            for id in &body.asset_ids {
                if state
                    .db
                    .patch_asset(
                        id,
                        &body.actor_user_id,
                        AssetPatch {
                            is_favorite: Some(true),
                            ..Default::default()
                        },
                    )
                    .is_ok()
                {
                    affected += 1;
                }
            }
        }
        "unfavorite" => {
            for id in &body.asset_ids {
                if state
                    .db
                    .patch_asset(
                        id,
                        &body.actor_user_id,
                        AssetPatch {
                            is_favorite: Some(false),
                            ..Default::default()
                        },
                    )
                    .is_ok()
                {
                    affected += 1;
                }
            }
        }
        "archive" => {
            for id in &body.asset_ids {
                if state
                    .db
                    .patch_asset(
                        id,
                        &body.actor_user_id,
                        AssetPatch {
                            is_archived: Some(true),
                            ..Default::default()
                        },
                    )
                    .is_ok()
                {
                    affected += 1;
                }
            }
        }
        "unarchive" => {
            for id in &body.asset_ids {
                if state
                    .db
                    .patch_asset(
                        id,
                        &body.actor_user_id,
                        AssetPatch {
                            is_archived: Some(false),
                            ..Default::default()
                        },
                    )
                    .is_ok()
                {
                    affected += 1;
                }
            }
        }
        "trash" => {
            for id in &body.asset_ids {
                if state
                    .db
                    .trash_asset(id, &body.actor_user_id, Some("Batch moved to Shared Trash".into()))
                    .is_ok()
                {
                    affected += 1;
                }
            }
        }
        "restore" => {
            for id in &body.asset_ids {
                if state.db.restore_asset(id, &body.actor_user_id).is_ok() {
                    affected += 1;
                }
            }
        }
        "add_to_album" => {
            if let Some(alb_id) = body.album_id {
                state.db.add_assets_to_album(&alb_id, &body.asset_ids)?;
                affected = body.asset_ids.len();
            }
        }
        "add_tags" => {
            if let Some(tags) = body.tags {
                for id in &body.asset_ids {
                    if state.db.add_asset_tags(id, &tags, "user").is_ok() {
                        affected += 1;
                    }
                }
            }
        }
        "apply_recipe" => {
            if let Some(params) = body.recipe_params {
                let stock = params
                    .get("film_stock")
                    .and_then(|v| v.as_str())
                    .unwrap_or("kodak_portra_400")
                    .to_string();
                let node = RecipeNode {
                    id: "n1".into(),
                    plugin_id: "org.moraphotos.gpu-node".into(),
                    plugin_version: "0.3.0".into(),
                    enabled: true,
                    params,
                };
                for id in &body.asset_ids {
                    if state
                        .db
                        .save_recipe(
                            id,
                            &format!("Batch · {stock}"),
                            vec![node.clone()],
                            &body.actor_user_id,
                            true,
                        )
                        .is_ok()
                    {
                        affected += 1;
                    }
                }
            }
        }
        other => {
            return Err(MoraError::BadRequest(format!("unknown batch action: {other}")).into());
        }
    }
    Ok(Json(json!({ "action": body.action, "affected": affected })))
}

async fn create_asset(
    State(state): State<AppState>,
    Path(vault_id): Path<String>,
    Json(body): Json<CreateAssetBody>,
) -> ApiResult<Asset> {
    Ok(Json(state.db.insert_asset(
        &vault_id,
        &body.uploaded_by_user_id,
        &body.rel_path,
        &body.mime_type,
        body.sha256,
        body.width,
        body.height,
        None,
    )?))
}

async fn serve_original(
    State(state): State<AppState>,
    Path(asset_id): Path<String>,
) -> std::result::Result<Response, ApiError> {
    let asset = state.db.get_asset(&asset_id)?;
    let path = media::resolve_asset_file_path(&state.db, &asset)?;
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|e| MoraError::NotFound(format!("cannot read original: {e}")))?;

    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&asset.mime_type)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=3600"),
    );
    Ok((StatusCode::OK, headers, Body::from(bytes)).into_response())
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

fn render_outcome_to_response(outcome: media::RenderOutcome) -> Response {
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
    let outcome = media::get_or_render_thumbnail(
        &state.db,
        &state.http,
        &state.cache_dir,
        &asset,
        size,
        q.force,
    )
    .await?;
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
    let outcome = media::render_darkroom_preview(
        &state.db,
        &state.http,
        &state.cache_dir,
        &asset,
        &body.params,
        max_edge,
        &body.format,
    )
    .await?;
    Ok(render_outcome_to_response(outcome))
}

#[derive(Deserialize)]
struct TrashAssetBody {
    actor_user_id: String,
    reason: Option<String>,
}

async fn trash_asset(
    State(state): State<AppState>,
    Path(asset_id): Path<String>,
    Json(body): Json<TrashAssetBody>,
) -> ApiResult<Asset> {
    Ok(Json(state.db.trash_asset(
        &asset_id,
        &body.actor_user_id,
        body.reason,
    )?))
}

#[derive(Deserialize)]
struct RestoreAssetBody {
    actor_user_id: String,
}

async fn restore_asset(
    State(state): State<AppState>,
    Path(asset_id): Path<String>,
    Json(body): Json<RestoreAssetBody>,
) -> ApiResult<Asset> {
    Ok(Json(state.db.restore_asset(&asset_id, &body.actor_user_id)?))
}

#[derive(Deserialize)]
struct PurgeQuery {
    actor_user_id: String,
}

async fn purge_asset(
    State(state): State<AppState>,
    Path(asset_id): Path<String>,
    Query(q): Query<PurgeQuery>,
) -> ApiResult<Value> {
    state.db.purge_trashed_asset(&asset_id, &q.actor_user_id)?;
    Ok(Json(json!({ "purged": asset_id })))
}

#[derive(Deserialize)]
struct SaveRecipeBody {
    name: String,
    nodes: Vec<RecipeNode>,
    created_by_user_id: String,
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
    Path(asset_id): Path<String>,
    Json(body): Json<SaveRecipeBody>,
) -> ApiResult<mora_core::Recipe> {
    Ok(Json(state.db.save_recipe(
        &asset_id,
        &body.name,
        body.nodes,
        &body.created_by_user_id,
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
    let all_assets = state
        .db
        .list_timeline_assets(q.vault_id.as_deref(), false, q.favorite, false, false)?;

    let query_str = q.q.trim();
    let lexical_hits = if !query_str.is_empty() {
        state.db.search_lexical_ids(query_str)?
    } else {
        Default::default()
    };

    let semantic_scores: HashMap<String, f32> = if !query_str.is_empty() {
        if let Some(vec) = media::embed_text_with_gpu(&state.db, &state.http, query_str).await {
            state.db.score_semantic_embeddings(&vec)?
        } else {
            HashMap::new()
        }
    } else {
        HashMap::new()
    };

    let max_sem = semantic_scores
        .values()
        .copied()
        .fold(0.0f32, f32::max);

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

        let is_lex = lexical_hits.contains(&asset.id);
        let sem = semantic_scores.get(&asset.id).copied().unwrap_or(0.0);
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
    let bytes =
        media::get_or_render_detection_crop(&state.db, &state.http, &state.cache_dir, &det).await?;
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
    created_by_user_id: String,
    #[serde(default)]
    asset_ids: Vec<String>,
}

async fn list_albums(State(state): State<AppState>) -> ApiResult<Vec<Album>> {
    Ok(Json(state.db.list_albums()?))
}

async fn create_album(
    State(state): State<AppState>,
    Json(body): Json<CreateAlbumBody>,
) -> ApiResult<Album> {
    Ok(Json(state.db.create_album(
        &body.title,
        &body.description,
        body.vault_id,
        &body.created_by_user_id,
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
    actor_user_id: String,
}

async fn auto_folder_albums(
    State(state): State<AppState>,
    Json(body): Json<AutoAlbumsBody>,
) -> ApiResult<Vec<Album>> {
    Ok(Json(state.db.sync_folder_albums(&body.actor_user_id)?))
}

#[derive(Deserialize)]
struct CreateSharedLinkBody {
    title: String,
    album_id: Option<String>,
    asset_id: Option<String>,
    #[serde(default = "default_true")]
    allow_download: bool,
    expires_in_days: Option<i64>,
    created_by_user_id: String,
}

async fn list_shared_links(State(state): State<AppState>) -> ApiResult<Vec<SharedLink>> {
    Ok(Json(state.db.list_shared_links()?))
}

async fn create_shared_link(
    State(state): State<AppState>,
    Json(body): Json<CreateSharedLinkBody>,
) -> ApiResult<SharedLink> {
    Ok(Json(state.db.create_shared_link(
        &body.title,
        body.album_id,
        body.asset_id,
        body.allow_download,
        body.expires_in_days,
        &body.created_by_user_id,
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
    Ok(Json(state.vision_status.lock().unwrap().clone()))
}

async fn start_vision_index(
    State(state): State<AppState>,
    Query(q): Query<VisionIndexQuery>,
) -> ApiResult<VisionIndexState> {
    {
        let guard = state.vision_status.lock().unwrap();
        if guard.running {
            return Ok(Json(guard.clone()));
        }
    }

    let assets: Vec<Asset> = state
        .db
        .list_timeline_assets(None, false, false, false, false)?
        .into_iter()
        .filter(|a| a.media_type == "image" && (q.force || a.vision_indexed_at.is_none()))
        .collect();

    let total = assets.len();
    {
        let mut guard = state.vision_status.lock().unwrap();
        *guard = VisionIndexState {
            running: total > 0,
            total,
            completed: 0,
            failed: 0,
            last_error: None,
            elapsed_ms: 0,
        };
    }

    if total == 0 {
        return Ok(Json(state.vision_status.lock().unwrap().clone()));
    }

    let db = state.db.clone();
    let http = state.http.clone();
    let cache_dir = state.cache_dir.clone();
    let status_arc = state.vision_status.clone();

    tokio::spawn(async move {
        let t0 = Instant::now();
        for asset in assets {
            match media::analyze_asset_with_gpu(&db, &http, &cache_dir, &asset).await {
                Ok(_) => {
                    let mut g = status_arc.lock().unwrap();
                    g.completed += 1;
                    g.elapsed_ms = t0.elapsed().as_millis();
                }
                Err(err) => {
                    let mut g = status_arc.lock().unwrap();
                    g.failed += 1;
                    g.last_error = Some(err.to_string());
                    g.elapsed_ms = t0.elapsed().as_millis();
                }
            }
        }
        let mut g = status_arc.lock().unwrap();
        g.running = false;
        g.elapsed_ms = t0.elapsed().as_millis();
    });

    Ok(Json(state.vision_status.lock().unwrap().clone()))
}

/// Smart AI Curation pass: inspects vision-indexed quality/tags/scenes and submits
/// safe, human-approvable proposals into the Review Inbox.
async fn run_ai_curation(State(state): State<AppState>) -> ApiResult<Vec<mora_core::ReviewProposal>> {
    let assets = state.db.list_timeline_assets(None, false, false, false, false)?;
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
                && (a.tags.iter().any(|t| t == "snow" || t == "portrait" || t == "architecture"))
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
            rationale: "Low focus sharpness detected — review before moving to Shared Trash.".into(),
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
) {
    let url = format!("{}/v1/manifest", endpoint_url.trim_end_matches('/'));
    if let Ok(resp) = http.get(&url).timeout(Duration::from_secs(3)).send().await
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
            .http
            .get(&url)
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
    sync_compute_node_manifest(&state.db, &state.http, &node.endpoint_url).await;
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
    let assets = state.db.list_vault_assets(&vault_id, false)?;
    let mut gpu_count = 0usize;
    let mut cpu_count = 0usize;
    let mut cache_hits = 0usize;
    let mut devices = Vec::new();

    for asset in &assets {
        let outcome = media::get_or_render_thumbnail(
            &state.db,
            &state.http,
            &state.cache_dir,
            asset,
            q.size.clamp(128, 2400),
            q.force,
        )
        .await?;
        if outcome.cache_status == "HIT" {
            cache_hits += 1;
        } else if outcome.compute_device.contains("CUDA") || outcome.compute_device.contains("GPU") {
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
    actor_user_id: String,
    approve: bool,
}

async fn resolve_review(
    State(state): State<AppState>,
    Path(proposal_id): Path<String>,
    Json(body): Json<ResolveReviewBody>,
) -> ApiResult<mora_core::ReviewProposal> {
    Ok(Json(state.db.resolve_proposal(
        &proposal_id,
        &body.actor_user_id,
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

async fn delete_webhook(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Value> {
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

    let _personal =
        db.create_vault("Lucas Personal", VaultKind::Personal, &lucas.id, None, false)?;

    let first_asset_id = if let Some(dir) = scan_dir
        && dir.exists()
    {
        let report = media::scan_vault_directory(db, &family.id, &lucas.id)?;
        tracing::info!(
            "Scanned {} photos from {} ({} added)",
            report.scanned,
            report.root_path,
            report.added
        );
        let _ = db.sync_folder_albums(&lucas.id);
        db.list_vault_assets(&family.id, false)?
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
