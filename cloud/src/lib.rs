//! `mora-cloud`: one binary, two listeners.
//!
//! * cloud listener (`cloud.moraphotos.com`): console, auth, device pairing,
//!   billing, vault provisioning, compute gateway, and `/ws/register`.
//! * relay listener (`relay.moraphotos.com`, `*.relay.moraphotos.com`): NAS
//!   tunnel registration and the public reverse proxy into each tunnel.

pub mod auth;
pub mod billing;
pub mod cloud_api;
pub mod compute;
pub mod db;
pub mod relay;
pub mod vault;

use std::future::IntoFuture;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use tokio::net::TcpListener;

#[derive(clap::Args, Clone, Debug)]
pub struct Config {
    /// Listener for cloud.moraphotos.com.
    #[arg(long, env = "MORA_CLOUD_BIND", default_value = "127.0.0.1:2300")]
    pub cloud_bind: SocketAddr,
    /// Listener for relay.moraphotos.com and *.relay.moraphotos.com.
    #[arg(long, env = "MORA_RELAY_BIND", default_value = "127.0.0.1:2301")]
    pub relay_bind: SocketAddr,
    #[arg(long, env = "MORA_CLOUD_DB", default_value = "mora-cloud.db")]
    pub db: PathBuf,
    #[arg(
        long,
        env = "MORA_CLOUD_PUBLIC_URL",
        default_value = "https://cloud.moraphotos.com"
    )]
    pub public_url: String,
    #[arg(
        long,
        env = "MORA_RELAY_DOMAIN",
        default_value = "relay.moraphotos.com"
    )]
    pub relay_domain: String,
    #[arg(long, env = "MORA_STRIPE_SECRET_KEY", hide_env_values = true)]
    pub stripe_secret_key: Option<String>,
    #[arg(long, env = "MORA_STRIPE_WEBHOOK_SECRET", hide_env_values = true)]
    pub stripe_webhook_secret: Option<String>,
    /// Credit top-ups instantly without Stripe (ledger rows are marked `sandbox`).
    #[arg(long, env = "MORA_ALLOW_SANDBOX_BILLING", default_value_t = true, action = clap::ArgAction::Set)]
    pub allow_sandbox_billing: bool,
    #[arg(long, env = "MORA_GARAGE_BIN", default_value = "/usr/local/bin/garage")]
    pub garage_bin: PathBuf,
    #[arg(
        long,
        env = "MORA_GARAGE_ENDPOINT",
        default_value = "https://s3.gaogezh.com"
    )]
    pub garage_endpoint: String,
    /// Shared S3 credentials handed out when the Garage CLI is not installed (dev only).
    #[arg(long, env = "MORA_VAULT_ACCESS_KEY_ID")]
    pub vault_access_key_id: Option<String>,
    #[arg(long, env = "MORA_VAULT_SECRET_ACCESS_KEY", hide_env_values = true)]
    pub vault_secret_access_key: Option<String>,
    /// Always-online GPU worker base URL for the Compute beta.
    #[arg(long, env = "MORA_DEFAULT_GPU_WORKER")]
    pub default_gpu_worker: Option<String>,
    /// Bearer token GPU workers use to register themselves.
    #[arg(long, env = "MORA_CLOUD_WORKER_TOKEN", hide_env_values = true)]
    pub worker_token: Option<String>,
}

pub struct App {
    pub cfg: Config,
    pub db: db::Db,
    pub relay: relay::Relay,
    pub workers: compute::Workers,
    pub http: reqwest::Client,
    pub login_limiter: relay::RateLimiter,
    pub vault_lock: tokio::sync::Mutex<()>,
}

pub type AppState = Arc<App>;

impl App {
    pub fn open(mut cfg: Config) -> rusqlite::Result<AppState> {
        cfg.public_url = cfg.public_url.trim_end_matches('/').to_string();
        cfg.relay_domain = cfg.relay_domain.trim_matches('.').to_ascii_lowercase();
        Ok(Arc::new(App {
            db: db::Db::open(&cfg.db)?,
            relay: relay::Relay::default(),
            workers: compute::Workers::new(cfg.default_gpu_worker.clone()),
            http: reqwest::Client::new(),
            login_limiter: relay::RateLimiter::new(10, std::time::Duration::from_secs(60)),
            vault_lock: tokio::sync::Mutex::new(()),
            cfg,
        }))
    }
}

/// Serve both listeners until one of them fails.
pub async fn run(app: AppState, cloud: TcpListener, relay: TcpListener) -> std::io::Result<()> {
    let cloud_svc = cloud_api::router(app.clone())
        .layer(tower_http::trace::TraceLayer::new_for_http())
        .into_make_service_with_connect_info::<SocketAddr>();
    let relay_svc = relay::router(app).into_make_service_with_connect_info::<SocketAddr>();
    tokio::try_join!(
        axum::serve(cloud, cloud_svc).into_future(),
        axum::serve(relay, relay_svc).into_future(),
    )?;
    Ok(())
}

pub async fn serve(cfg: Config) -> Result<(), Box<dyn std::error::Error>> {
    let cloud = TcpListener::bind(cfg.cloud_bind).await?;
    let relay = TcpListener::bind(cfg.relay_bind).await?;
    let app = App::open(cfg)?;
    tracing::info!(
        cloud = %app.cfg.cloud_bind,
        relay = %app.cfg.relay_bind,
        public_url = %app.cfg.public_url,
        relay_domain = %app.cfg.relay_domain,
        stripe = app.cfg.stripe_secret_key.is_some(),
        sandbox_billing = app.cfg.allow_sandbox_billing,
        "mora-cloud listening"
    );
    run(app, cloud, relay).await?;
    Ok(())
}

/// JSON error: `{"error": "..."}`.
#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub String);

pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    pub fn new(status: StatusCode, msg: impl Into<String>) -> Self {
        Self(status, msg.into())
    }
    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, msg)
    }
    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "not signed in")
    }
    pub fn not_found(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, msg)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(serde_json::json!({ "error": self.1 }))).into_response()
    }
}

impl From<rusqlite::Error> for ApiError {
    fn from(e: rusqlite::Error) -> Self {
        tracing::error!(error = %e, "database error");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "database error")
    }
}
