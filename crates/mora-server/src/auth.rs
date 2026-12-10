//! Household authentication: argon2 passwords, `mora_session` cookie sessions, invites.

use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use axum::Json;
use axum::extract::{Extension, FromRequestParts, Path, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use std::collections::HashSet;

use mora_core::{ApiTokenInfo, MoraDb, MoraError, SharedLink, User, VaultKind, VaultRole};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ApiError, ApiResult, AppState};

pub const SESSION_COOKIE: &str = "mora_session";
const SESSION_DAYS: i64 = 365;
const INVITE_DAYS: i64 = 7;

pub fn hash_password(password: &str) -> Result<String, MoraError> {
    let salt = SaltString::encode_b64(uuid::Uuid::new_v4().as_bytes())
        .map_err(|e| MoraError::BadRequest(format!("salt: {e}")))?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| MoraError::BadRequest(format!("password hashing failed: {e}")))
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

fn session_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == SESSION_COOKIE)
        .map(|(_, v)| v.to_string())
}

fn session_user(db: &MoraDb, headers: &HeaderMap) -> Option<User> {
    session_token(headers).and_then(|t| db.session_user(&t).ok().flatten())
}

/// Plaintext PAT from `Authorization: Bearer <token>` or `X-API-Key: <token>`.
fn api_token(headers: &HeaderMap) -> Option<String> {
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        });
    bearer
        .or_else(|| headers.get("x-api-key").and_then(|v| v.to_str().ok()))
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

/// A request authenticated by a Personal Access Token (set by [`require_session`]).
#[derive(Clone)]
pub struct TokenAuth {
    pub user: User,
    pub info: ApiTokenInfo,
}

fn has(scopes: &[String], s: &str) -> bool {
    scopes.iter().any(|x| x == s)
}

/// Scope rules: `admin` grants everything; any scope may read; `read` also allows
/// read-only POSTs (search, estimates, previews); `darkroom` / `ai` own their areas;
/// `write` covers the remaining library mutations. Household administration
/// (tokens, users, invites, cloud, backup, nodes, plugins, webhooks) is `admin` only.
pub fn scope_allows(scopes: &[String], method: &Method, path: &str) -> bool {
    if has(scopes, "admin") {
        return true;
    }
    let p = path.trim_start_matches("/api/v1");
    let seg = |prefix: &str| p == prefix || p.starts_with(&format!("{prefix}/"));
    let reading = matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
        || (*method == Method::POST
            && (p == "/search"
                || p == "/ai/curate/estimate"
                || p == "/darkroom/pipeline"
                || p == "/download/zip"
                || (p.starts_with("/assets/") && p.ends_with("/darkroom/preview"))));
    let admin_only = seg("/auth/tokens")
        || seg("/auth/invite")
        || seg("/users")
        || seg("/cloud")
        || seg("/vault-backup")
        || seg("/compute")
        || seg("/plugins")
        || seg("/webhooks");
    if admin_only && !reading {
        return false;
    }
    if reading {
        return !scopes.is_empty();
    }
    let darkroom = seg("/darkroom")
        || seg("/luts")
        || (p.starts_with("/assets/") && (p.ends_with("/darkroom/preview") || p.ends_with("/recipes")))
        || (p.starts_with("/stacks/") && p.ends_with("/virtual-copy"));
    let ai = seg("/ai") || seg("/vision") || seg("/reviews") || seg("/agent");
    if darkroom && has(scopes, "darkroom") || ai && has(scopes, "ai") {
        return true;
    }
    has(scopes, "write") && !(seg("/darkroom") || seg("/luts") || ai)
}

fn forbidden_scope(info: &ApiTokenInfo, method: &Method, path: &str) -> ApiError {
    MoraError::Forbidden(format!(
        "API token `{}` (scopes: {}) may not {method} {path}",
        info.prefix,
        info.scopes.join(", ")
    ))
    .into()
}

/// The acting household member, derived from the session cookie or an API token.
/// With auth disabled (`--dev-no-auth` / `--demo-seed`) it falls back to the owner,
/// and a client-supplied `actor_user_id` is honoured (demo user switcher).
#[derive(Clone)]
pub struct Actor {
    pub user_id: String,
    from_session: bool,
    auth_disabled: bool,
}

impl Actor {
    pub fn pick(&self, client: Option<String>) -> String {
        match client.filter(|c| !c.trim().is_empty()) {
            Some(c) if self.auth_disabled && !self.from_session => c,
            _ => self.user_id.clone(),
        }
    }
}

impl FromRequestParts<AppState> for Actor {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let token = match parts.extensions.get::<TokenAuth>() {
            Some(t) => Some(t.clone()),
            None => match api_token(&parts.headers).filter(|_| !state.read_only_demo) {
                Some(plain) => {
                    let Some((user, info)) = state.db.authenticate_api_token(&plain)? else {
                        return Err(
                            MoraError::Unauthorized("invalid, expired or revoked API token".into())
                                .into(),
                        );
                    };
                    let path = parts.uri.path();
                    if !scope_allows(&info.scopes, &parts.method, path) {
                        return Err(forbidden_scope(&info, &parts.method, path));
                    }
                    Some(TokenAuth { user, info })
                }
                None => None,
            },
        };
        if let Some(t) = token {
            return Ok(Actor {
                user_id: t.user.id,
                from_session: true,
                auth_disabled: state.auth_disabled,
            });
        }
        if let Some(user) = session_user(&state.db, &parts.headers) {
            return Ok(Actor {
                user_id: user.id,
                from_session: true,
                auth_disabled: state.auth_disabled,
            });
        }
        if state.auth_disabled
            && let Some(owner) = state.db.first_owner_user()?
        {
            return Ok(Actor {
                user_id: owner.id,
                from_session: false,
                auth_disabled: true,
            });
        }
        Err(MoraError::Unauthorized("sign in required".into()).into())
    }
}

/// Set by [`require_session`] when a request is let in only by a valid `?share=TOKEN`.
#[derive(Clone)]
pub struct ShareGrant;

/// Who is reading the library: everyone (auth disabled / demo), a household member
/// (personal vaults are private to their members), or a share-link visitor whose
/// asset route [`require_session`] has already validated.
pub enum Reader {
    All,
    Member(String),
    Share,
}

impl Reader {
    /// Vaults this reader may list; `None` means unrestricted.
    pub fn vault_ids(&self, db: &MoraDb) -> Result<Option<HashSet<String>>, MoraError> {
        match self {
            Reader::All => Ok(None),
            Reader::Member(user) => Ok(Some(db.accessible_vault_ids(user)?.into_iter().collect())),
            Reader::Share => Ok(Some(HashSet::new())),
        }
    }

    pub fn check_vault(&self, db: &MoraDb, vault_id: &str) -> Result<(), ApiError> {
        match self {
            Reader::Member(user) if !db.user_can_access_vault(user, vault_id)? => {
                Err(MoraError::Forbidden("you do not have access to this vault".into()).into())
            }
            _ => Ok(()),
        }
    }
}

impl FromRequestParts<AppState> for Reader {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        if parts.extensions.get::<ShareGrant>().is_some() {
            return Ok(Reader::Share);
        }
        if state.auth_disabled {
            return Ok(Reader::All);
        }
        let actor = Actor::from_request_parts(parts, state).await?;
        Ok(Reader::Member(actor.user_id))
    }
}

pub(crate) fn is_public(method: &Method, path: &str) -> bool {
    let p = path.trim_start_matches("/api/v1");
    p == "/health"
        || p == "/capabilities"
        || p == "/openapi.json"
        || p == "/docs"
        || (p.starts_with("/auth/") && !p.starts_with("/auth/tokens"))
        || p.starts_with("/public/")
        || (p.starts_with("/share/") && p.ends_with("/download.zip"))
        // GPU / plugin workers (LAN, no browser session)
        || p == "/plugins/register"
        || p == "/jobs/claim"
        || (p.starts_with("/jobs/")
            && (p.ends_with("/heartbeat") || p.ends_with("/complete") || p.ends_with("/fail")))
        || (method == Method::POST && p == "/reviews")
}

/// A share link that exists and has not expired.
pub fn live_share_link(db: &MoraDb, token: &str) -> Result<SharedLink, MoraError> {
    let link = db.get_shared_link_by_token(token)?;
    if link.expires_at.is_some_and(|e| chrono::Utc::now() > e) {
        return Err(MoraError::Forbidden("shared link has expired".into()));
    }
    Ok(link)
}

pub const SHARE_DOWNLOAD_DISABLED: &str = "downloads are disabled for this share link";

/// `GET /assets/{id}/(thumb|original|stream)?share=TOKEN` for public share pages:
/// the link covering this asset and whether the route downloads the original.
fn share_grant(db: &MoraDb, path: &str, query: &str) -> Option<(SharedLink, bool)> {
    let token = query
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == "share")
        .map(|(_, v)| v)?;
    let parts: Vec<&str> = path
        .trim_start_matches("/api/v1/assets/")
        .split('/')
        .collect();
    let [asset_id, kind @ ("thumb" | "original" | "stream")] = parts.as_slice() else {
        return None;
    };
    let link = live_share_link(db, token).ok()?;
    let asset = db.get_asset(asset_id).ok();
    let covered = link.asset_id.as_deref() == Some(*asset_id)
        || match (&link.album_id, asset.as_ref()) {
            (Some(album), Some(asset)) => db
                .album_stack_ids(album)
                .map(|s| s.contains(&asset.stack_id))
                .unwrap_or(false),
            _ => false,
        };
    let wants_original_query = query
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .any(|(k, v)| k == "original" && matches!(v, "1" | "true"));
    let is_video = asset
        .as_ref()
        .map(|a| a.media_type == "video")
        .unwrap_or(false);
    let requires_download = *kind == "original" || (*kind == "stream" && (!is_video || wants_original_query));
    covered.then_some((link, requires_download))
}

/// Gate every `/api/v1` route behind a session or API token unless auth is disabled.
/// API tokens are always checked (and scope-enforced) when presented.
pub async fn require_session(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response {
    let path = req.uri().path().to_string();
    if !path.starts_with("/api/") {
        return next.run(req).await;
    }
    let public = is_public(req.method(), &path);
    if let Some(plain) = api_token(req.headers()).filter(|_| !state.read_only_demo) {
        match state.db.authenticate_api_token(&plain) {
            Ok(Some((user, info))) => {
                if !scope_allows(&info.scopes, req.method(), &path) {
                    return forbidden_scope(&info, req.method(), &path).into_response();
                }
                req.extensions_mut().insert(TokenAuth { user, info });
                return next.run(req).await;
            }
            Ok(None) if !public => {
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({ "error": "unauthorized: invalid, expired or revoked API token" })),
                )
                    .into_response();
            }
            Ok(None) => {}
            Err(e) => return ApiError(e).into_response(),
        }
    }
    if state.auth_disabled || public {
        return next.run(req).await;
    }
    if session_user(&state.db, req.headers()).is_some() {
        return next.run(req).await;
    }
    if req.method() == Method::GET
        && let Some((link, original)) =
            share_grant(&state.db, &path, req.uri().query().unwrap_or(""))
    {
        if original && !link.allow_download {
            return ApiError(MoraError::Forbidden(SHARE_DOWNLOAD_DISABLED.into())).into_response();
        }
        req.extensions_mut().insert(ShareGrant);
        return next.run(req).await;
    }
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "error": "unauthorized: sign in required" })),
    )
        .into_response()
}

/// Public demo: everything under `/api` is read-only, except cached darkroom renders.
pub fn demo_blocks(method: &Method, path: &str) -> bool {
    if !path.starts_with("/api/") || matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
    {
        return false;
    }
    !(*method == Method::POST && path.trim_start_matches("/api/v1") == "/darkroom/pipeline")
}

pub async fn read_only_guard(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if state.read_only_demo && demo_blocks(req.method(), req.uri().path()) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "read-only demo mode" })),
        )
            .into_response();
    }
    next.run(req).await
}

fn with_cookie(body: Value, token: Option<&str>) -> Response {
    let cookie = match token {
        Some(t) => {
            format!("{SESSION_COOKIE}={t}; HttpOnly; SameSite=Lax; Path=/; Max-Age=31536000")
        }
        None => format!("{SESSION_COOKIE}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0"),
    };
    let mut resp = Json(body).into_response();
    if let Ok(v) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, v);
    }
    resp
}

fn start_session(state: &AppState, user: &User, headers: &HeaderMap) -> Result<Response, ApiError> {
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok());
    let token = state.db.create_session(&user.id, ua, SESSION_DAYS)?;
    Ok(with_cookie(json!({ "user": user }), Some(&token)))
}

fn check_password(pw: &str) -> Result<(), ApiError> {
    if pw.chars().count() < 8 {
        return Err(MoraError::BadRequest("password must be at least 8 characters".into()).into());
    }
    Ok(())
}

pub async fn status(
    State(state): State<AppState>,
    token: Option<Extension<TokenAuth>>,
    headers: HeaderMap,
) -> ApiResult<Value> {
    let via_token = token.as_ref().map(|t| t.info.clone());
    let session = token
        .map(|t| t.0.user)
        .or_else(|| session_user(&state.db, &headers));
    let user = match (&session, state.auth_disabled) {
        (Some(u), _) => Some(u.clone()),
        (None, true) => state.db.first_owner_user()?,
        _ => None,
    };
    Ok(Json(json!({
        "setup_needed": !state.db.any_password_set()?,
        "authenticated": session.is_some(),
        "user": user,
        "token": via_token,
        "auth_disabled": state.auth_disabled,
        "read_only_demo": state.read_only_demo,
    })))
}

#[derive(Deserialize)]
pub struct SetupBody {
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    username: Option<String>,
    #[serde(default)]
    display_name: Option<String>,
    password: String,
}

/// Create (or claim) the first `owner` account. Only allowed before any password exists.
pub async fn setup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<SetupBody>,
) -> Result<Response, ApiError> {
    if state.db.any_password_set()? {
        return Err(
            MoraError::Conflict("household is already set up; sign in instead".into()).into(),
        );
    }
    check_password(&body.password)?;
    let name = body
        .display_name
        .or(body.username.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Owner".into());
    let email = body
        .email
        .or(body.username)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("{}@mora.local", name.to_lowercase().replace(' ', "")));
    let hash = hash_password(&body.password)?;

    // Claim an existing (pre-auth) owner so their vaults and uploads stay theirs.
    let existing = match state.db.find_login(&email)? {
        Some((u, _)) => Some(u),
        None => state.db.first_owner_user()?,
    };
    let user = match existing {
        Some(u) => u,
        None => state.db.create_user_with_role(&email, &name, "owner")?,
    };
    let user = state
        .db
        .set_user_credentials(&user.id, &email, &name, "owner", &hash)?;

    let vaults = state.db.list_vaults()?;
    if vaults.is_empty() {
        let root = state
            .scan_dir
            .as_ref()
            .map(|p| p.to_string_lossy().to_string());
        let vault = state.db.create_vault(
            "Family Shared Archive",
            VaultKind::Shared,
            &user.id,
            root.clone(),
            false,
        )?;
        if root.is_some() {
            crate::spawn_scan(state.db.clone(), vault.id, user.id.clone());
        }
    } else {
        for v in vaults {
            if !state
                .db
                .list_vault_members(&v.id)?
                .iter()
                .any(|m| m.user_id == user.id)
            {
                state
                    .db
                    .add_vault_member(&v.id, &user.id, VaultRole::Owner, true)?;
            }
        }
    }
    start_session(&state, &user, &headers)
}

#[derive(Deserialize)]
pub struct LoginBody {
    #[serde(alias = "email", alias = "username")]
    login: String,
    password: String,
}

pub async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<LoginBody>,
) -> Result<Response, ApiError> {
    match state.db.find_login(&body.login)? {
        Some((user, Some(hash))) if verify_password(&body.password, &hash) => {
            start_session(&state, &user, &headers)
        }
        _ => Err(MoraError::Unauthorized("wrong username or password".into()).into()),
    }
}

pub async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if let Some(t) = session_token(&headers) {
        state.db.delete_session(&t)?;
    }
    Ok(with_cookie(json!({ "ok": true }), None))
}

#[derive(Deserialize, Default)]
pub struct InviteBody {
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    display_hint: Option<String>,
}

pub async fn create_invite(
    State(state): State<AppState>,
    actor: Actor,
    body: Option<Json<InviteBody>>,
) -> ApiResult<Value> {
    let body = body.map(|b| b.0).unwrap_or_default();
    let can_manage = state.db.list_vaults()?.iter().any(|v| {
        state
            .db
            .list_vault_members(&v.id)
            .map(|ms| {
                ms.iter()
                    .any(|m| m.user_id == actor.user_id && m.role.can_manage_vault())
            })
            .unwrap_or(false)
    });
    if !can_manage {
        return Err(MoraError::Forbidden("only owner or co_admin can invite".into()).into());
    }
    let role = body
        .role
        .as_deref()
        .and_then(VaultRole::parse)
        .filter(|r| *r != VaultRole::Owner)
        .unwrap_or(VaultRole::CoAdmin);
    let invite = state.db.create_invite(
        role.as_str(),
        &actor.user_id,
        body.display_hint,
        INVITE_DAYS,
    )?;
    Ok(Json(json!({
        "token": invite.token,
        "invite_path": format!("/invite/{}", invite.token),
        "role": invite.role,
        "expires_at": invite.expires_at,
    })))
}

pub async fn get_invite(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> ApiResult<Value> {
    let inv = state.db.get_open_invite(&token)?;
    Ok(Json(json!({
        "valid": true,
        "role": inv.role,
        "display_hint": inv.display_hint,
        "expires_at": inv.expires_at,
    })))
}

#[derive(Deserialize)]
pub struct AcceptInviteBody {
    token: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(alias = "username")]
    display_name: String,
    password: String,
}

pub async fn accept_invite(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<AcceptInviteBody>,
) -> Result<Response, ApiError> {
    check_password(&body.password)?;
    let name = body.display_name.trim().to_string();
    if name.is_empty() {
        return Err(MoraError::BadRequest("display_name is required".into()).into());
    }
    let email = body
        .email
        .filter(|e| !e.trim().is_empty())
        .unwrap_or_else(|| {
            format!(
                "{}-{}@mora.local",
                name.to_lowercase().replace(' ', ""),
                &body.token[..6]
            )
        });
    let hash = hash_password(&body.password)?;
    let user = state.db.accept_invite(&body.token, &email, &name, &hash)?;
    start_session(&state, &user, &headers)
}

// ---------------------------------------------------------------------------
// Personal Access Tokens
// ---------------------------------------------------------------------------

pub async fn list_tokens(State(state): State<AppState>, _actor: Actor) -> ApiResult<Value> {
    Ok(Json(json!({ "tokens": state.db.list_api_tokens()? })))
}

#[derive(Deserialize)]
pub struct CreateTokenBody {
    name: String,
    #[serde(default)]
    scopes: Option<Vec<String>>,
    #[serde(default)]
    expires_days: Option<i64>,
}

pub async fn create_token(
    State(state): State<AppState>,
    actor: Actor,
    Json(body): Json<CreateTokenBody>,
) -> ApiResult<Value> {
    let (token, info) = state.db.create_api_token(
        &actor.user_id,
        &body.name,
        &body.scopes.unwrap_or_default(),
        body.expires_days,
    )?;
    Ok(Json(json!({ "token": token, "info": info })))
}

pub async fn revoke_token(
    State(state): State<AppState>,
    actor: Actor,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    if !state.db.revoke_api_token(&id, &actor.user_id)? {
        return Err(MoraError::NotFound(format!("active API token {id}")).into());
    }
    Ok(Json(json!({ "revoked": true, "id": id })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_demo_guard_blocks_every_write_but_cached_pipeline() {
        for (m, p) in [
            (Method::POST, "/api/v1/auth/login"),
            (Method::PATCH, "/api/v1/assets/a1"),
            (Method::DELETE, "/api/v1/albums/x"),
            (Method::PUT, "/api/v1/ai/config"),
            (Method::POST, "/api/v1/ai/assistant"),
            (Method::POST, "/api/v1/darkroom/pipeline/x"),
        ] {
            assert!(demo_blocks(&m, p), "{m} {p} must be blocked");
        }
        for (m, p) in [
            (Method::GET, "/api/v1/timeline"),
            (Method::GET, "/api/v1/assets/a1/thumb"),
            (Method::HEAD, "/api/v1/assets/a1/original"),
            (Method::POST, "/api/v1/darkroom/pipeline"),
            (Method::POST, "/index.html"),
        ] {
            assert!(!demo_blocks(&m, p), "{m} {p} must pass");
        }
    }

    #[test]
    fn token_scopes() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let read = s(&["read"]);
        assert!(scope_allows(&read, &Method::GET, "/api/v1/vaults"));
        assert!(scope_allows(&read, &Method::POST, "/api/v1/ai/curate/estimate"));
        assert!(scope_allows(&read, &Method::POST, "/api/v1/darkroom/pipeline"));
        assert!(scope_allows(&read, &Method::POST, "/api/v1/assets/a1/darkroom/preview"));
        assert!(!scope_allows(&read, &Method::POST, "/api/v1/albums"));
        assert!(!scope_allows(&read, &Method::PATCH, "/api/v1/assets/a1"));
        let write = s(&["write"]);
        assert!(scope_allows(&write, &Method::POST, "/api/v1/albums"));
        assert!(scope_allows(&write, &Method::PATCH, "/api/v1/assets/a1"));
        assert!(!scope_allows(&write, &Method::POST, "/api/v1/auth/tokens"));
        assert!(!scope_allows(&write, &Method::POST, "/api/v1/ai/curate"));
        assert!(!scope_allows(&write, &Method::POST, "/api/v1/luts"));
        let darkroom = s(&["darkroom"]);
        assert!(scope_allows(&darkroom, &Method::POST, "/api/v1/darkroom/bake-lut"));
        assert!(scope_allows(&darkroom, &Method::DELETE, "/api/v1/luts/x"));
        assert!(!scope_allows(&darkroom, &Method::POST, "/api/v1/albums"));
        let ai = s(&["ai"]);
        assert!(scope_allows(&ai, &Method::POST, "/api/v1/vision/index"));
        assert!(scope_allows(&ai, &Method::POST, "/api/v1/reviews/p1/resolve"));
        assert!(!scope_allows(&ai, &Method::DELETE, "/api/v1/albums/x"));
        let admin = s(&["admin"]);
        assert!(scope_allows(&admin, &Method::POST, "/api/v1/auth/tokens"));
        assert!(scope_allows(&admin, &Method::PUT, "/api/v1/vault-backup/config"));
    }

    #[test]
    fn password_roundtrip() {
        let h = hash_password("correct horse").unwrap();
        assert!(verify_password("correct horse", &h));
        assert!(!verify_password("wrong", &h));
    }
}
