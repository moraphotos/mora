//! Passwords, sessions, API keys, and the `Auth` extractor.
//!
//! A request is authenticated by either `Authorization: Bearer mc_...` (NAS,
//! CLI) or the host-only `mora_cloud_session` cookie (web console).

use argon2::Argon2;
use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use axum::extract::FromRequestParts;
use axum::http::HeaderMap;
use axum::http::request::Parts;
use rand::RngCore;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::db::{self, Db};
use crate::{ApiError, AppState};

pub const SESSION_COOKIE: &str = "mora_cloud_session";
pub const SESSION_DAYS: i64 = 30;
pub const KEY_PREFIX: &str = "mc_live_";

pub fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

pub fn sha256_hex(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

/// Comparison whose timing does not depend on where the inputs differ.
pub fn secret_eq(a: &str, b: &str) -> bool {
    Sha256::digest(a.as_bytes()) == Sha256::digest(b.as_bytes())
}

pub fn hash_password(password: &str) -> String {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .expect("argon2 hashing with default params")
        .to_string()
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .map(|h| {
            Argon2::default()
                .verify_password(password.as_bytes(), &h)
                .is_ok()
        })
        .unwrap_or(false)
}

/// Create an API key for `account_id`. Returns `(id, plaintext key, prefix)`;
/// only the SHA-256 of the key is stored.
pub fn mint_api_key(
    conn: &Connection,
    account_id: &str,
    label: &str,
) -> rusqlite::Result<(String, String, String)> {
    let id = db::new_id();
    let plain = format!("{KEY_PREFIX}{}", random_hex(20));
    let prefix = plain[..KEY_PREFIX.len() + 4].to_string();
    conn.execute(
        "INSERT INTO api_keys (id, account_id, key_hash, key_prefix, label, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![id, account_id, sha256_hex(&plain), prefix, label, db::now()],
    )?;
    Ok((id, plain, prefix))
}

/// Resolve a plaintext API key to its account, recording `last_used_at`.
pub fn api_key_account(db: &Db, key: &str) -> rusqlite::Result<Option<String>> {
    let conn = db.lock();
    let hash = sha256_hex(key);
    let account: Option<String> = conn
        .query_row(
            "SELECT account_id FROM api_keys WHERE key_hash = ?1 AND revoked_at IS NULL",
            [&hash],
            |r| r.get(0),
        )
        .optional()?;
    if account.is_some() {
        conn.execute(
            "UPDATE api_keys SET last_used_at = ?1 WHERE key_hash = ?2",
            params![db::now(), hash],
        )?;
    }
    Ok(account)
}

/// Create a session and return the cookie value.
pub fn create_session(conn: &Connection, account_id: &str) -> rusqlite::Result<String> {
    let token = random_hex(32);
    conn.execute("DELETE FROM sessions WHERE expires_at < ?1", [db::now()])?;
    conn.execute(
        "INSERT INTO sessions (token, account_id, expires_at, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![
            sha256_hex(&token),
            account_id,
            db::in_secs(SESSION_DAYS * 86_400),
            db::now()
        ],
    )?;
    Ok(token)
}

pub fn session_cookie(token: &str, secure: bool) -> String {
    format!(
        "{SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{}",
        SESSION_DAYS * 86_400,
        if secure { "; Secure" } else { "" }
    )
}

pub fn clear_cookie(secure: bool) -> String {
    format!(
        "{SESSION_COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{}",
        if secure { "; Secure" } else { "" }
    )
}

pub fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
}

pub fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|pair| {
            let (k, v) = pair.trim().split_once('=')?;
            (k == name).then_some(v)
        })
}

/// The authenticated account behind a request.
pub struct Auth {
    pub account_id: String,
}

impl FromRequestParts<AppState> for Auth {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, app: &AppState) -> Result<Self, ApiError> {
        if let Some(key) = bearer(&parts.headers) {
            return api_key_account(&app.db, key)?
                .map(|account_id| Auth { account_id })
                .ok_or_else(|| {
                    ApiError::new(
                        axum::http::StatusCode::UNAUTHORIZED,
                        "invalid or revoked API key",
                    )
                });
        }
        if let Some(token) = cookie(&parts.headers, SESSION_COOKIE) {
            let account: Option<String> = app
                .db
                .lock()
                .query_row(
                    "SELECT account_id FROM sessions WHERE token = ?1 AND expires_at > ?2",
                    params![sha256_hex(token), db::now()],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(account_id) = account {
                return Ok(Auth { account_id });
            }
        }
        Err(ApiError::unauthorized())
    }
}
