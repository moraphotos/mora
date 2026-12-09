use std::path::PathBuf;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use mora_core::{
    ClaimJobsRequest, MoraDb, MoraError, NewJob, NewReviewProposal, PluginManifest, ProposalStatus,
    RecipeNode, VaultKind, VaultRole,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

#[derive(Clone)]
pub struct AppState {
    pub db: MoraDb,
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

pub fn build_router(db: MoraDb, web_dist: Option<PathBuf>) -> Router {
    let state = AppState { db };

    let api = Router::new()
        .route("/health", get(health))
        .route("/system/info", get(system_info))
        .route("/users", get(list_users).post(create_user))
        .route("/vaults", get(list_vaults).post(create_vault))
        .route("/vaults/{vault_id}/members", post(add_vault_member))
        .route(
            "/vaults/{vault_id}/assets",
            get(list_vault_assets).post(create_asset),
        )
        .route("/assets/{asset_id}/trash", post(trash_asset))
        .route("/assets/{asset_id}/restore", post(restore_asset))
        .route(
            "/assets/{asset_id}/recipes",
            get(list_recipes).post(save_recipe),
        )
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

/// Optional demo data seeder for local exploration (`mora serve --demo-seed`).
pub fn seed_demo_data(db: &MoraDb) -> mora_core::Result<()> {
    if !db.list_users()?.is_empty() {
        return Ok(());
    }
    let alice = db.create_user("alice@moraphotos.com", "Alice")?;
    let bob = db.create_user("bob@moraphotos.com", "Bob")?;

    let family = db.create_vault(
        "Family Archive",
        VaultKind::Shared,
        &alice.id,
        Some("/volume1/PhotosArchive".into()),
        false,
    )?;
    db.add_vault_member(&family.id, &bob.id, VaultRole::CoAdmin, true)?;

    let _personal = db.create_vault("Alice Personal", VaultKind::Personal, &alice.id, None, false)?;

    let sample = db.insert_asset(
        &family.id,
        &alice.id,
        "2026/kyoto-autumn/DSC04218.ARW",
        "image/x-sony-arw",
        None,
        Some(7008),
        Some(4672),
        None,
    )?;

    db.create_proposal(NewReviewProposal {
        vault_id: family.id,
        kind: "apply_recipe".into(),
        target_asset_ids: vec![sample.id],
        payload: json!({
            "plugin_id": "org.moraphotos.spektrafilm",
            "params": {
                "film_stock": "kodak_portra_400",
                "print_paper": "kodak_endura_premier",
                "halation_strength": 0.25
            }
        }),
        rationale: "Golden-hour backlight matches Kodak Portra 400 highlight rolloff well.".into(),
        confidence: Some(0.91),
        created_by_plugin_id: "org.moraphotos.vlm-curator".into(),
    })?;

    Ok(())
}
