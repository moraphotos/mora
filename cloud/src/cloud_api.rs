//! Cloud listener routes: console, health, accounts, API keys, device pairing.

use axum::extract::{Path, State};
use axum::http::header::SET_COOKIE;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{AppendHeaders, Html, IntoResponse};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use rand::Rng;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::auth::{self, Auth};
use crate::{ApiError, ApiResult, AppState, billing, compute, db, relay, vault};

const CONSOLE_HTML: &str = include_str!("console.html");
const DEVICE_CODE_TTL_SECS: i64 = 600;

pub fn router(app: AppState) -> Router {
    Router::new()
        .route("/", get(console))
        .route("/device", get(console))
        .route("/health", get(health))
        .route("/v1/auth/register", post(register))
        .route("/v1/auth/login", post(login))
        .route("/v1/auth/logout", post(logout))
        .route("/v1/me", get(me))
        .route("/v1/keys", get(list_keys).post(create_key))
        .route("/v1/keys/{id}", delete(revoke_key))
        .route("/v1/device/start", post(device_start))
        .route("/v1/device/approve", post(device_approve))
        .route("/v1/device/poll", post(device_poll))
        .route("/v1/billing/summary", get(billing::summary))
        .route("/v1/billing/checkout", post(billing::checkout))
        .route("/v1/billing/webhook/stripe", post(billing::stripe_webhook))
        .route("/v1/vault/provision", post(vault::provision))
        .route("/v1/compute/status", get(compute::status))
        .route(
            "/v1/compute/workers/register",
            post(compute::register_worker),
        )
        .route("/v1/compute/render", post(compute::render))
        .route("/v1/link/slugs", get(relay::list_slugs))
        .route("/ws/register", get(relay::ws_register))
        .with_state(app)
}

async fn console() -> Html<&'static str> {
    Html(CONSOLE_HTML)
}

pub async fn health(State(app): State<AppState>) -> Json<Value> {
    Json(json!({
        "service": "mora-cloud",
        "status": "ok",
        "active_tunnels": app.relay.active_tunnels(),
        "compute_workers": app.workers.online().len(),
    }))
}

fn secure_cookies(app: &AppState) -> bool {
    app.cfg.public_url.starts_with("https://")
}

pub fn account_json(conn: &Connection, account_id: &str) -> rusqlite::Result<Value> {
    conn.query_row(
        "SELECT id, email, display_name, plan, balance_cents, created_at FROM accounts WHERE id = ?1",
        [account_id],
        |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "email": r.get::<_, String>(1)?,
                "display_name": r.get::<_, String>(2)?,
                "plan": r.get::<_, String>(3)?,
                "balance_cents": r.get::<_, i64>(4)?,
                "created_at": r.get::<_, String>(5)?,
            }))
        },
    )
}

#[derive(Deserialize)]
struct Credentials {
    email: String,
    password: String,
    #[serde(default)]
    display_name: Option<String>,
}

async fn register(
    State(app): State<AppState>,
    Json(body): Json<Credentials>,
) -> ApiResult<impl IntoResponse> {
    let email = body.email.trim().to_ascii_lowercase();
    if !email.contains('@') || email.len() > 254 {
        return Err(ApiError::bad_request("enter a valid email address"));
    }
    if body.password.chars().count() < 8 {
        return Err(ApiError::bad_request(
            "password must be at least 8 characters",
        ));
    }
    let display_name = body.display_name.unwrap_or_default().trim().to_string();
    let password = body.password;
    let hash = tokio::task::spawn_blocking(move || auth::hash_password(&password))
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "hashing failed"))?;

    let conn = app.db.lock();
    let id = db::new_id();
    let inserted = conn.execute(
        "INSERT INTO accounts (id, email, password_hash, display_name, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(email) DO NOTHING",
        params![id, email, hash, display_name, db::now()],
    )?;
    if inserted == 0 {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "an account with this email already exists",
        ));
    }
    let token = auth::create_session(&conn, &id)?;
    let account = account_json(&conn, &id)?;
    Ok((
        StatusCode::CREATED,
        AppendHeaders([(
            SET_COOKIE,
            auth::session_cookie(&token, secure_cookies(&app)),
        )]),
        Json(account),
    ))
}

async fn login(
    State(app): State<AppState>,
    Json(body): Json<Credentials>,
) -> ApiResult<impl IntoResponse> {
    let email = body.email.trim().to_ascii_lowercase();
    let row: Option<(String, String)> = app
        .db
        .lock()
        .query_row(
            "SELECT id, password_hash FROM accounts WHERE email = ?1",
            [&email],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let invalid = || ApiError::new(StatusCode::UNAUTHORIZED, "invalid email or password");
    let (id, hash) = row.ok_or_else(invalid)?;
    let password = body.password;
    let ok = tokio::task::spawn_blocking(move || auth::verify_password(&password, &hash))
        .await
        .unwrap_or(false);
    if !ok {
        return Err(invalid());
    }
    let conn = app.db.lock();
    let token = auth::create_session(&conn, &id)?;
    let account = account_json(&conn, &id)?;
    Ok((
        AppendHeaders([(
            SET_COOKIE,
            auth::session_cookie(&token, secure_cookies(&app)),
        )]),
        Json(account),
    ))
}

async fn logout(State(app): State<AppState>, headers: HeaderMap) -> ApiResult<impl IntoResponse> {
    if let Some(token) = auth::cookie(&headers, auth::SESSION_COOKIE) {
        app.db.lock().execute(
            "DELETE FROM sessions WHERE token = ?1",
            [auth::sha256_hex(token)],
        )?;
    }
    Ok((
        AppendHeaders([(SET_COOKIE, auth::clear_cookie(secure_cookies(&app)))]),
        Json(json!({ "ok": true })),
    ))
}

async fn me(State(app): State<AppState>, who: Auth) -> ApiResult<Json<Value>> {
    Ok(Json(account_json(&app.db.lock(), &who.account_id)?))
}

async fn list_keys(State(app): State<AppState>, who: Auth) -> ApiResult<Json<Value>> {
    let conn = app.db.lock();
    let mut stmt = conn.prepare(
        "SELECT id, key_prefix, label, created_at, last_used_at, revoked_at FROM api_keys
         WHERE account_id = ?1 ORDER BY created_at DESC, rowid DESC",
    )?;
    let keys = stmt
        .query_map([&who.account_id], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "key_prefix": r.get::<_, String>(1)?,
                "label": r.get::<_, String>(2)?,
                "created_at": r.get::<_, String>(3)?,
                "last_used_at": r.get::<_, Option<String>>(4)?,
                "revoked_at": r.get::<_, Option<String>>(5)?,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Json(json!({ "keys": keys })))
}

#[derive(Deserialize)]
struct NewKey {
    #[serde(default)]
    label: String,
}

async fn create_key(
    State(app): State<AppState>,
    who: Auth,
    Json(body): Json<NewKey>,
) -> ApiResult<impl IntoResponse> {
    let label = body.label.trim();
    let (id, key, key_prefix) = auth::mint_api_key(&app.db.lock(), &who.account_id, label)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "key": key, "key_prefix": key_prefix, "label": label })),
    ))
}

async fn revoke_key(
    State(app): State<AppState>,
    who: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let n = app.db.lock().execute(
        "UPDATE api_keys SET revoked_at = ?1 WHERE id = ?2 AND account_id = ?3 AND revoked_at IS NULL",
        params![db::now(), id, who.account_id],
    )?;
    if n == 0 {
        return Err(ApiError::not_found("no such active key"));
    }
    Ok(Json(json!({ "ok": true })))
}

// ---- Device-code pairing -------------------------------------------------

fn new_user_code() -> String {
    // No 0/O/1/I so codes read cleanly off a screen.
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
    let mut rng = rand::thread_rng();
    let tail: String = (0..4)
        .map(|_| ALPHABET[rng.gen_range(0..ALPHABET.len())] as char)
        .collect();
    format!("MORA-{tail}")
}

async fn device_start(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock();
    conn.execute(
        "DELETE FROM device_codes WHERE expires_at < ?1",
        [db::now()],
    )?;
    let device_code = auth::random_hex(32);
    // The user-code space is large; retry only covers a rare collision.
    for _ in 0..8 {
        let user_code = new_user_code();
        let inserted = conn.execute(
            "INSERT INTO device_codes (device_code, user_code, expires_at, created_at)
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT(user_code) DO NOTHING",
            params![
                device_code,
                user_code,
                db::in_secs(DEVICE_CODE_TTL_SECS),
                db::now()
            ],
        )?;
        if inserted == 1 {
            return Ok(Json(json!({
                "device_code": device_code,
                "user_code": user_code,
                "verify_url": format!("{}/device?code={user_code}", app.cfg.public_url),
                "expires_in": DEVICE_CODE_TTL_SECS,
            })));
        }
    }
    Err(ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "could not allocate a pairing code, try again",
    ))
}

#[derive(Deserialize)]
struct ApproveBody {
    user_code: String,
}

async fn device_approve(
    State(app): State<AppState>,
    who: Auth,
    Json(body): Json<ApproveBody>,
) -> ApiResult<Json<Value>> {
    let mut code = body.user_code.trim().to_ascii_uppercase();
    if !code.starts_with("MORA-") {
        code = format!("MORA-{code}");
    }
    let mut conn = app.db.lock();
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let found: Option<String> = tx
        .query_row(
            "SELECT device_code FROM device_codes WHERE user_code = ?1 AND status = 'pending' AND expires_at > ?2",
            params![code, db::now()],
            |r| r.get(0),
        )
        .optional()?;
    let device_code = found
        .ok_or_else(|| ApiError::not_found("this code is unknown, expired, or already used"))?;
    let (_, key, _) = auth::mint_api_key(&tx, &who.account_id, &format!("NAS ({code})"))?;
    tx.execute(
        "UPDATE device_codes SET status = 'approved', account_id = ?1, issued_key_plain = ?2 WHERE device_code = ?3",
        params![who.account_id, key, device_code],
    )?;
    tx.commit()?;
    Ok(Json(json!({ "ok": true, "user_code": code })))
}

#[derive(Deserialize)]
struct PollBody {
    device_code: String,
}

async fn device_poll(
    State(app): State<AppState>,
    Json(body): Json<PollBody>,
) -> ApiResult<Json<Value>> {
    let mut conn = app.db.lock();
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let row: Option<(String, String, Option<String>, Option<String>)> = tx
        .query_row(
            "SELECT status, expires_at, issued_key_plain, account_id FROM device_codes WHERE device_code = ?1",
            [&body.device_code],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((status, expires_at, key, account_id)) = row else {
        return Err(ApiError::not_found("unknown device code"));
    };
    match (status.as_str(), key, account_id) {
        ("approved", Some(api_key), Some(account_id)) => {
            // Hand the key over exactly once, then forget the plaintext.
            tx.execute(
                "UPDATE device_codes SET status = 'consumed', issued_key_plain = NULL WHERE device_code = ?1",
                [&body.device_code],
            )?;
            let email: String = tx.query_row(
                "SELECT email FROM accounts WHERE id = ?1",
                [&account_id],
                |r| r.get(0),
            )?;
            tx.commit()?;
            Ok(Json(json!({
                "status": "approved",
                "api_key": api_key,
                "account_email": email,
                "cloud_url": app.cfg.public_url,
            })))
        }
        ("pending", _, _) if expires_at <= db::now() => Ok(Json(json!({ "status": "expired" }))),
        (status, _, _) => Ok(Json(json!({ "status": status }))),
    }
}
