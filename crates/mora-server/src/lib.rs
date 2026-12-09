pub mod media;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use mora_core::{
    ClaimJobsRequest, ComputeNode, MoraDb, MoraError, NewJob, NewReviewProposal, PluginManifest,
    ProposalStatus, RecipeNode, VaultKind, VaultRole,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

#[derive(Clone)]
pub struct AppState {
    pub db: MoraDb,
    pub cache_dir: PathBuf,
    pub http: reqwest::Client,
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
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(90))
        .build()
        .expect("reqwest client");

    let state = AppState {
        db,
        cache_dir,
        http,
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
            "/vaults/{vault_id}/assets",
            get(list_vault_assets).post(create_asset),
        )
        .route("/timeline", get(list_timeline))
        .route("/assets/{asset_id}/original", get(serve_original))
        .route("/assets/{asset_id}/thumb", get(serve_thumbnail))
        .route(
            "/assets/{asset_id}/darkroom/preview",
            post(darkroom_preview),
        )
        .route("/assets/{asset_id}/trash", post(trash_asset))
        .route("/assets/{asset_id}/restore", post(restore_asset))
        .route(
            "/assets/{asset_id}/recipes",
            get(list_recipes).post(save_recipe),
        )
        .route("/compute/nodes", get(list_compute_nodes).post(add_compute_node))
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
        .route("/reviews/{proposal_id}/resolve", post(resolve_review));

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
}

async fn list_users(State(state): State<AppState>) -> ApiResult<Vec<mora_core::User>> {
    Ok(Json(state.db.list_users()?))
}

async fn create_user(
    State(state): State<AppState>,
    Json(body): Json<CreateUserBody>,
) -> ApiResult<mora_core::User> {
    Ok(Json(state.db.create_user(&body.email, &body.display_name)?))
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
    let report = tokio::task::spawn_blocking(move || media::scan_vault_directory(&db, &vid, &actor))
        .await
        .map_err(|e| MoraError::BadRequest(e.to_string()))??;
    Ok(Json(report))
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
) -> ApiResult<Vec<mora_core::Asset>> {
    Ok(Json(state.db.list_vault_assets(&vault_id, q.include_trashed)?))
}

#[derive(Deserialize)]
struct TimelineQuery {
    vault_id: Option<String>,
    #[serde(default)]
    trashed: bool,
}

async fn list_timeline(
    State(state): State<AppState>,
    Query(q): Query<TimelineQuery>,
) -> ApiResult<Vec<mora_core::Asset>> {
    Ok(Json(
        state
            .db
            .list_timeline_assets(q.vault_id.as_deref(), q.trashed)?,
    ))
}

async fn create_asset(
    State(state): State<AppState>,
    Path(vault_id): Path<String>,
    Json(body): Json<CreateAssetBody>,
) -> ApiResult<mora_core::Asset> {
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
}

fn default_darkroom_edge() -> u32 {
    1080
}

async fn darkroom_preview(
    State(state): State<AppState>,
    Path(asset_id): Path<String>,
    Json(body): Json<DarkroomPreviewBody>,
) -> std::result::Result<Response, ApiError> {
    let asset = state.db.get_asset(&asset_id)?;
    let max_edge = body.max_edge.clamp(320, 2048);
    let outcome = media::render_darkroom_preview(
        &state.db,
        &state.http,
        &state.cache_dir,
        &asset,
        &body.params,
        max_edge,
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
) -> ApiResult<mora_core::Asset> {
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
) -> ApiResult<mora_core::Asset> {
    Ok(Json(state.db.restore_asset(&asset_id, &body.actor_user_id)?))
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
// GPU Compute Nodes (LAN / Cloud Endpoints)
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
// Plugins, Pull Queue & Human Review Inbox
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

/// Seed a realistic household setup and optionally scan a real photo directory.
pub fn seed_demo_data(db: &MoraDb, scan_dir: Option<&PathBuf>) -> mora_core::Result<()> {
    if !db.list_users()?.is_empty() {
        return Ok(());
    }
    let lucas = db.create_user("lucas@moraphotos.com", "Lucas (Owner)")?;
    let partner = db.create_user("partner@moraphotos.com", "Partner (Co-Admin)")?;

    let root_str = scan_dir.map(|p| p.to_string_lossy().to_string());
    let family = db.create_vault(
        "Family Shared Archive",
        VaultKind::Shared,
        &lucas.id,
        root_str.clone(),
        true,
    )?;
    db.add_vault_member(&family.id, &partner.id, VaultRole::CoAdmin, true)?;

    let _personal = db.create_vault("Lucas Personal", VaultKind::Personal, &lucas.id, None, false)?;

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
