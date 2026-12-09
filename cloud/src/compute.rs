//! Metered Cloud Compute gateway.
//!
//! `POST /v1/compute/render` takes the exact multipart body the Mora server
//! sends to its own GPU node (`/v1/darkroom/pipeline`), reserves the render
//! price from the account balance, streams the request to an online worker,
//! and either settles the reservation (worker 2xx) or refunds it.

use std::collections::HashMap;
use std::sync::RwLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use rusqlite::{TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::auth::{self, Auth};
use crate::db::{self, Entry};
use crate::relay::is_hop_by_hop;
use crate::{ApiError, ApiResult, AppState};

pub const RENDER_PRICE_CENTS: i64 = 2;
/// Registered workers re-POST `/v1/compute/workers/register` as a heartbeat.
const WORKER_STALE_AFTER: Duration = Duration::from_secs(120);

struct Worker {
    url: String,
    /// `None` for the configured default worker, which never goes stale.
    last_seen: Option<Instant>,
}

pub struct Workers {
    map: RwLock<HashMap<String, Worker>>,
    next: AtomicUsize,
}

impl Workers {
    pub fn new(default_worker: Option<String>) -> Self {
        let mut map = HashMap::new();
        if let Some(url) = default_worker {
            map.insert(
                "default".to_string(),
                Worker {
                    url: url.trim_end_matches('/').to_string(),
                    last_seen: None,
                },
            );
        }
        Self {
            map: RwLock::new(map),
            next: AtomicUsize::new(0),
        }
    }

    pub fn upsert(&self, id: &str, url: &str) {
        let worker = Worker {
            url: url.trim_end_matches('/').to_string(),
            last_seen: Some(Instant::now()),
        };
        self.map
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_string(), worker);
    }

    /// Online workers as `(id, base_url)`, sorted by id.
    pub fn online(&self) -> Vec<(String, String)> {
        let map = self.map.read().unwrap_or_else(|e| e.into_inner());
        let mut list: Vec<_> = map
            .iter()
            .filter(|(_, w)| w.last_seen.is_none_or(|t| t.elapsed() < WORKER_STALE_AFTER))
            .map(|(id, w)| (id.clone(), w.url.clone()))
            .collect();
        list.sort();
        list
    }

    fn pick(&self) -> Option<(String, String)> {
        let online = self.online();
        (!online.is_empty())
            .then(|| online[self.next.fetch_add(1, Ordering::Relaxed) % online.len()].clone())
    }
}

pub async fn status(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let queue_depth: i64 = app.db.lock().query_row(
        "SELECT COUNT(*) FROM compute_jobs WHERE status IN ('queued', 'running')",
        [],
        |r| r.get(0),
    )?;
    Ok(Json(json!({
        "mode": "beta",
        "online_workers": app.workers.online().len(),
        "queue_depth": queue_depth,
        "price_per_render_cents": RENDER_PRICE_CENTS,
    })))
}

#[derive(Deserialize)]
pub struct RegisterWorker {
    id: String,
    url: String,
}

pub async fn register_worker(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RegisterWorker>,
) -> ApiResult<Json<Value>> {
    let expected =
        app.cfg.worker_token.as_deref().ok_or_else(|| {
            ApiError::new(StatusCode::FORBIDDEN, "worker registration is disabled")
        })?;
    if !auth::bearer(&headers).is_some_and(|t| auth::secret_eq(t, expected)) {
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid worker token",
        ));
    }
    if body.id.trim().is_empty()
        || !(body.url.starts_with("http://") || body.url.starts_with("https://"))
    {
        return Err(ApiError::bad_request(
            "worker needs an id and an http(s) url",
        ));
    }
    app.workers.upsert(body.id.trim(), &body.url);
    Ok(Json(
        json!({ "ok": true, "online_workers": app.workers.online().len() }),
    ))
}

pub async fn render(
    State(app): State<AppState>,
    who: Auth,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    let (worker_id, worker_url) = app.workers.pick().ok_or_else(|| {
        ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "no compute workers online")
    })?;
    let job_id = db::new_id();

    // Reserve the price atomically; nothing is charged if the balance is short.
    {
        let mut conn = app.db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let balance_cents: i64 = tx.query_row(
            "SELECT balance_cents FROM accounts WHERE id = ?1",
            [&who.account_id],
            |r| r.get(0),
        )?;
        if balance_cents < RENDER_PRICE_CENTS {
            return Ok((
                StatusCode::PAYMENT_REQUIRED,
                Json(json!({
                    "error": "insufficient balance for a cloud render",
                    "balance_cents": balance_cents,
                    "required_cents": RENDER_PRICE_CENTS,
                })),
            )
                .into_response());
        }
        tx.execute(
            "INSERT INTO compute_jobs (id, account_id, status, worker_id, created_at) VALUES (?1, ?2, 'running', ?3, ?4)",
            params![job_id, who.account_id, worker_id, db::now()],
        )?;
        db::apply(
            &tx,
            &Entry {
                account_id: &who.account_id,
                event_id: &format!("res_{job_id}"),
                mode: "live",
                kind: "compute_reserve",
                amount_cents: -RENDER_PRICE_CENTS,
                description: &format!("Cloud render {} reserved", &job_id[..8]),
            },
        )?;
        tx.commit()?;
    }

    let mut req = app.http.post(format!("{worker_url}/v1/darkroom/pipeline"));
    if let Some(ct) = headers.get(CONTENT_TYPE) {
        req = req.header(CONTENT_TYPE, ct);
    }
    let result = req
        .body(reqwest::Body::wrap_stream(body.into_data_stream()))
        .send()
        .await;

    let ok = matches!(&result, Ok(resp) if resp.status().is_success());
    finish_job(&app, &who.account_id, &job_id, &worker_id, ok)?;

    let resp = match result {
        Ok(resp) => resp,
        Err(e) => {
            tracing::warn!(job_id, worker_id, error = %e, "compute worker unreachable");
            return Err(ApiError::new(
                StatusCode::BAD_GATEWAY,
                "compute worker unreachable; render refunded",
            ));
        }
    };
    let mut out = Response::builder().status(resp.status().as_u16());
    for (name, value) in resp.headers() {
        if !is_hop_by_hop(name.as_str()) {
            out = out.header(name, value);
        }
    }
    let cost = if ok { RENDER_PRICE_CENTS } else { 0 };
    out = out
        .header(
            "x-mora-job-id",
            HeaderValue::from_str(&job_id).expect("hex id"),
        )
        .header("x-mora-cost-cents", cost);
    out.body(Body::from_stream(resp.bytes_stream()))
        .map_err(|_| ApiError::new(StatusCode::BAD_GATEWAY, "invalid worker response"))
}

/// Settle (`done`) or refund (`failed`) a reserved render in one transaction.
fn finish_job(
    app: &AppState,
    account_id: &str,
    job_id: &str,
    worker_id: &str,
    ok: bool,
) -> rusqlite::Result<()> {
    let mut conn = app.db.lock();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "UPDATE compute_jobs SET status = ?1, cost_cents = ?2, finished_at = ?3 WHERE id = ?4",
        params![
            if ok { "done" } else { "failed" },
            if ok { RENDER_PRICE_CENTS } else { 0 },
            db::now(),
            job_id
        ],
    )?;
    let short = &job_id[..8];
    if ok {
        db::apply(
            &tx,
            &Entry {
                account_id,
                event_id: &format!("set_{job_id}"),
                mode: "live",
                kind: "compute_settle",
                amount_cents: 0,
                description: &format!("Cloud render {short} done on {worker_id}"),
            },
        )?;
    } else {
        db::apply(
            &tx,
            &Entry {
                account_id,
                event_id: &format!("rel_{job_id}"),
                mode: "live",
                kind: "compute_release",
                amount_cents: RENDER_PRICE_CENTS,
                description: &format!("Cloud render {short} failed, refunded"),
            },
        )?;
    }
    tx.commit()
}
