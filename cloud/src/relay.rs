//! Mora Link: outbound WebSocket tunnels from NAS boxes, and the public reverse
//! proxy that forwards `https://{slug}.relay.moraphotos.com/...` into them.
//!
//! # Wire protocol (one HTTP exchange at a time per WebSocket)
//!
//! The NAS opens `GET /ws/register?slug={slug}` with
//! `Authorization: Bearer {api_key}` and usually keeps a pool of ~4 such
//! connections, so parallel browser requests use parallel sockets and no frame
//! needs a stream id.
//!
//! relay -> NAS
//! * text   `{"type":"req_start","id","method","path","query","headers":[[k,v],...]}`
//! * binary request body, at most 64 KiB per frame (none for bodiless requests)
//! * text   `{"type":"req_end","id"}`
//! * text   `{"type":"cancel","id"}` when the browser goes away
//!
//! NAS -> relay
//! * text   `{"type":"res_start","id","status","headers":[[k,v],...]}`
//! * binary response body, at most 64 KiB per frame
//! * text   `{"type":"res_end","id"}`
//!
//! Every request the NAS receives must end with `res_end` for its id, also
//! after a `cancel` (with or without a `res_start` before it). Until then the
//! relay ignores whatever else arrives on that socket; a socket that stays
//! silent for 30 s after a cancel is closed and the NAS is expected to redial.
//! Status and headers pass through verbatim apart from hop-by-hop headers, so
//! `206`/`416`, `Content-Range` and `Content-Length` reach the browser intact.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use axum::Json;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::auth::{self, Auth};
use crate::{ApiError, ApiResult, AppState, cloud_api, db};

const FRAME_BYTES: usize = 64 * 1024;
/// Response frames buffered between the tunnel and a slow browser.
const BODY_CHANNEL_FRAMES: usize = 8;
const RES_START_TIMEOUT: Duration = Duration::from_secs(120);
const DRAIN_TIMEOUT: Duration = Duration::from_secs(30);
const PING_EVERY: Duration = Duration::from_secs(25);

// ---- Pool ------------------------------------------------------------------

/// One proxied HTTP exchange waiting for an idle tunnel socket.
struct Job {
    start: ReqStart,
    body: Body,
    reply: oneshot::Sender<Result<ResHead, ProxyError>>,
}

struct ResHead {
    status: u16,
    headers: Vec<(String, String)>,
    body: mpsc::Receiver<Result<Bytes, io::Error>>,
}

enum ProxyError {
    Disconnected,
    Timeout,
}

/// Every socket of a slug pulls jobs from one shared queue, and only while it
/// is idle, so a request always lands on a free socket.
struct SlugPool {
    conns: Vec<u64>,
    jobs: mpsc::Sender<Job>,
    queue: Arc<tokio::sync::Mutex<mpsc::Receiver<Job>>>,
}

#[derive(Default)]
pub struct Relay {
    pools: RwLock<HashMap<String, SlugPool>>,
    next_conn: AtomicU64,
}

impl Relay {
    fn attach(&self, slug: &str) -> (u64, Arc<tokio::sync::Mutex<mpsc::Receiver<Job>>>) {
        let id = self.next_conn.fetch_add(1, Ordering::Relaxed);
        let mut pools = self.pools.write().unwrap_or_else(|e| e.into_inner());
        let pool = pools.entry(slug.to_string()).or_insert_with(|| {
            let (jobs, rx) = mpsc::channel(64);
            SlugPool {
                conns: Vec::new(),
                jobs,
                queue: Arc::new(tokio::sync::Mutex::new(rx)),
            }
        });
        pool.conns.push(id);
        (id, pool.queue.clone())
    }

    fn detach(&self, slug: &str, id: u64) {
        let mut pools = self.pools.write().unwrap_or_else(|e| e.into_inner());
        if let Some(pool) = pools.get_mut(slug) {
            pool.conns.retain(|c| *c != id);
            if pool.conns.is_empty() {
                pools.remove(slug);
            }
        }
    }

    fn sender(&self, slug: &str) -> Option<mpsc::Sender<Job>> {
        self.pools
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(slug)
            .map(|p| p.jobs.clone())
    }

    /// Live WebSocket connections for `slug`.
    pub fn online(&self, slug: &str) -> usize {
        self.pools
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(slug)
            .map_or(0, |p| p.conns.len())
    }

    /// Slugs with at least one live connection.
    pub fn active_tunnels(&self) -> usize {
        self.pools.read().unwrap_or_else(|e| e.into_inner()).len()
    }
}

// ---- Wire messages ---------------------------------------------------------

#[derive(Serialize)]
struct ReqStart {
    #[serde(rename = "type")]
    kind: &'static str,
    id: String,
    method: String,
    path: String,
    query: String,
    headers: Vec<(String, String)>,
}

#[derive(Deserialize)]
struct Control {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    status: u16,
    #[serde(default)]
    headers: Vec<(String, String)>,
}

fn control(msg: &Message) -> Option<Control> {
    match msg {
        Message::Text(t) => serde_json::from_str(t.as_str()).ok(),
        _ => None,
    }
}

pub fn is_hop_by_hop(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
    )
}

pub fn valid_slug(slug: &str) -> bool {
    let b = slug.as_bytes();
    let ok = |c: &u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    (3..=32).contains(&b.len())
        && ok(&b[0])
        && ok(&b[b.len() - 1])
        && b.iter().all(|c| ok(c) || *c == b'-')
}

// ---- Tunnel socket ---------------------------------------------------------

#[derive(Deserialize)]
pub struct RegisterQuery {
    slug: String,
}

pub async fn ws_register(
    State(app): State<AppState>,
    Query(q): Query<RegisterQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    let key = auth::bearer(&headers).ok_or_else(ApiError::unauthorized)?;
    let account_id = auth::api_key_account(&app.db, key)?
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "invalid or revoked API key"))?;
    let slug = q.slug.to_ascii_lowercase();
    if !valid_slug(&slug) {
        return Err(ApiError::bad_request(
            "slug must be 3-32 chars of a-z, 0-9 and inner hyphens",
        ));
    }
    {
        let conn = app.db.lock();
        conn.execute(
            "INSERT INTO relay_slugs (slug, account_id, created_at) VALUES (?1, ?2, ?3) ON CONFLICT(slug) DO NOTHING",
            params![slug, account_id, db::now()],
        )?;
        let owner: String = conn.query_row(
            "SELECT account_id FROM relay_slugs WHERE slug = ?1",
            [&slug],
            |r| r.get(0),
        )?;
        if owner != account_id {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "this slug belongs to another account",
            ));
        }
        conn.execute(
            "UPDATE relay_slugs SET last_connected_at = ?1 WHERE slug = ?2",
            params![db::now(), slug],
        )?;
    }
    Ok(ws.on_upgrade(move |socket| serve_tunnel(app, slug, socket)))
}

type WsTx = SplitSink<WebSocket, Message>;
type WsRx = SplitStream<WebSocket>;

async fn serve_tunnel(app: AppState, slug: String, socket: WebSocket) {
    let (conn_id, queue) = app.relay.attach(&slug);
    tracing::info!(
        slug,
        conn_id,
        online = app.relay.online(&slug),
        "tunnel connected"
    );
    let (mut tx, mut rx) = socket.split();
    let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + PING_EVERY, PING_EVERY);

    enum Idle {
        Job(Job),
        Stop,
        Next,
    }
    loop {
        let event = tokio::select! {
            job = async { queue.lock().await.recv().await } => job.map_or(Idle::Stop, Idle::Job),
            msg = rx.next() => match msg {
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => Idle::Stop,
                Some(Ok(_)) => Idle::Next,
            },
            _ = ping.tick() => match tx.send(Message::Ping(Bytes::new())).await {
                Ok(()) => Idle::Next,
                Err(_) => Idle::Stop,
            },
        };
        let job = match event {
            Idle::Job(job) => job,
            Idle::Next => continue,
            Idle::Stop => break,
        };
        let (bytes, healthy) = run_exchange(&mut tx, &mut rx, job).await;
        if bytes > 0
            && let Err(e) = app.db.lock().execute(
                "UPDATE relay_slugs SET bytes_proxied = bytes_proxied + ?1 WHERE slug = ?2",
                params![bytes as i64, slug],
            )
        {
            tracing::warn!(slug, error = %e, "could not record proxied bytes");
        }
        if !healthy {
            break;
        }
    }
    app.relay.detach(&slug, conn_id);
    let _ = tx.close().await;
    tracing::info!(
        slug,
        conn_id,
        online = app.relay.online(&slug),
        "tunnel disconnected"
    );
}

async fn send_json(tx: &mut WsTx, value: &impl Serialize) -> Result<(), axum::Error> {
    tx.send(Message::Text(
        serde_json::to_string(value).expect("serializable").into(),
    ))
    .await
}

/// Run one HTTP exchange over the socket. Returns bytes moved and whether the
/// socket is still in a clean state to reuse.
async fn run_exchange(tx: &mut WsTx, rx: &mut WsRx, job: Job) -> (u64, bool) {
    let Job {
        start,
        body,
        mut reply,
    } = job;
    if reply.is_closed() {
        return (0, true);
    }
    let id = start.id.clone();
    let mut moved = 0u64;

    // Request head and body.
    if send_json(tx, &start).await.is_err() {
        let _ = reply.send(Err(ProxyError::Disconnected));
        return (0, false);
    }
    let mut body = body.into_data_stream();
    while let Some(chunk) = body.next().await {
        let Ok(chunk) = chunk else {
            // The browser aborted its upload.
            return (moved, cancel_and_drain(tx, rx, &id).await);
        };
        for offset in (0..chunk.len()).step_by(FRAME_BYTES) {
            let piece = chunk.slice(offset..chunk.len().min(offset + FRAME_BYTES));
            moved += piece.len() as u64;
            if tx.send(Message::Binary(piece)).await.is_err() {
                let _ = reply.send(Err(ProxyError::Disconnected));
                return (moved, false);
            }
        }
    }
    if send_json(tx, &json!({ "type": "req_end", "id": id }))
        .await
        .is_err()
    {
        let _ = reply.send(Err(ProxyError::Disconnected));
        return (moved, false);
    }

    // Response head.
    enum Wait {
        Head(Control),
        EndedEarly,
        Lost,
        BrowserGone,
        TimedOut,
    }
    let deadline = tokio::time::sleep(RES_START_TIMEOUT);
    tokio::pin!(deadline);
    let wait = loop {
        let msg = tokio::select! {
            msg = rx.next() => msg,
            _ = reply.closed() => break Wait::BrowserGone,
            _ = &mut deadline => break Wait::TimedOut,
        };
        match msg {
            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break Wait::Lost,
            Some(Ok(m)) => match control(&m) {
                Some(c) if c.id == id && c.kind == "res_start" => break Wait::Head(c),
                Some(c) if c.id == id && c.kind == "res_end" => break Wait::EndedEarly,
                _ => {}
            },
        }
    };
    let head = match wait {
        Wait::Head(head) => head,
        Wait::EndedEarly => {
            let _ = reply.send(Err(ProxyError::Disconnected));
            return (moved, true);
        }
        Wait::Lost => {
            let _ = reply.send(Err(ProxyError::Disconnected));
            return (moved, false);
        }
        Wait::BrowserGone => return (moved, cancel_and_drain(tx, rx, &id).await),
        Wait::TimedOut => {
            let _ = reply.send(Err(ProxyError::Timeout));
            return (moved, cancel_and_drain(tx, rx, &id).await);
        }
    };

    // Response body, streamed with backpressure from the browser.
    let (body_tx, body_rx) = mpsc::channel(BODY_CHANNEL_FRAMES);
    let head = ResHead {
        status: head.status,
        headers: head.headers,
        body: body_rx,
    };
    if reply.send(Ok(head)).is_err() {
        return (moved, cancel_and_drain(tx, rx, &id).await);
    }
    loop {
        let msg = tokio::select! {
            msg = rx.next() => msg,
            _ = body_tx.closed() => return (moved, cancel_and_drain(tx, rx, &id).await),
        };
        match msg {
            Some(Ok(Message::Binary(bytes))) => {
                moved += bytes.len() as u64;
                if body_tx.send(Ok(bytes)).await.is_err() {
                    return (moved, cancel_and_drain(tx, rx, &id).await);
                }
            }
            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => {
                let _ = body_tx.try_send(Err(io::Error::other(
                    "Mora Link tunnel closed mid-response",
                )));
                return (moved, false);
            }
            Some(Ok(m)) => {
                if control(&m).is_some_and(|c| c.id == id && c.kind == "res_end") {
                    return (moved, true);
                }
            }
        }
    }
}

/// Tell the NAS to stop and wait for its `res_end`. Returns whether the socket
/// can be reused.
async fn cancel_and_drain(tx: &mut WsTx, rx: &mut WsRx, id: &str) -> bool {
    if send_json(tx, &json!({ "type": "cancel", "id": id }))
        .await
        .is_err()
    {
        return false;
    }
    let drained = tokio::time::timeout(DRAIN_TIMEOUT, async {
        while let Some(Ok(msg)) = rx.next().await {
            if control(&msg).is_some_and(|c| c.id == id && c.kind == "res_end") {
                return true;
            }
            if matches!(msg, Message::Close(_)) {
                return false;
            }
        }
        false
    })
    .await;
    drained.unwrap_or(false)
}

// ---- Public reverse proxy --------------------------------------------------

pub fn router(app: AppState) -> Router {
    Router::new()
        .route("/ws/register", get(ws_register))
        .route("/health", get(cloud_api::health))
        .fallback(apex)
        .layer(middleware::from_fn_with_state(
            app.clone(),
            route_slug_hosts,
        ))
        .with_state(app)
}

fn request_host(req: &Request) -> String {
    let raw = req
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .or_else(|| req.uri().host())
        .unwrap_or("");
    raw.split(':').next().unwrap_or("").to_ascii_lowercase()
}

/// `{slug}.{relay_domain}` -> slug.
fn slug_from_host<'a>(host: &'a str, relay_domain: &str) -> Option<&'a str> {
    let slug = host.strip_suffix(relay_domain)?.strip_suffix('.')?;
    valid_slug(slug).then_some(slug)
}

/// Requests for `{slug}.{relay_domain}` go straight into the tunnel, whatever
/// the path; everything else falls through to the apex routes.
async fn route_slug_hosts(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    let host = request_host(&req);
    if let Some(slug) = slug_from_host(&host, &app.cfg.relay_domain) {
        let slug = slug.to_string();
        let path = req.uri().path().to_string();
        return proxy(&app, &slug, path, true, client_ip(peer, req.headers()), req).await;
    }
    next.run(req).await
}

/// Apex host: `/t/{slug}/...` path routing for local testing. It is refused on
/// the public relay domain because every tunnel would then share one browser
/// origin, letting one NAS read cookies another NAS set.
async fn apex(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
) -> Response {
    let host = request_host(&req);
    let public =
        host == app.cfg.relay_domain || host.ends_with(&format!(".{}", app.cfg.relay_domain));
    if !public && let Some(rest) = req.uri().path().strip_prefix("/t/") {
        let (slug, path) = match rest.split_once('/') {
            Some((slug, path)) => (slug.to_string(), format!("/{path}")),
            None => (rest.to_string(), "/".to_string()),
        };
        if valid_slug(&slug) {
            return proxy(
                &app,
                &slug,
                path,
                false,
                client_ip(peer, req.headers()),
                req,
            )
            .await;
        }
    }
    (
        StatusCode::NOT_FOUND,
        Html(page(
            "Mora Link",
            "Open your library at <code>https://&lt;name&gt;.relay.moraphotos.com</code>.",
        )),
    )
        .into_response()
}

/// The browser's address. Behind a local reverse proxy (Caddy) the peer is
/// loopback and the client is the last `X-Forwarded-For` hop.
fn client_ip(peer: SocketAddr, headers: &HeaderMap) -> IpAddr {
    if peer.ip().is_loopback()
        && let Some(ip) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit(',').next())
            .and_then(|v| v.trim().parse().ok())
    {
        return ip;
    }
    peer.ip()
}

async fn proxy(
    app: &AppState,
    slug: &str,
    path: String,
    https: bool,
    ip: IpAddr,
    req: Request,
) -> Response {
    if path == "/api/v1/auth/login" && !app.login_limiter.allow(ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "60")],
            Json(json!({ "error": "too many login attempts, try again in a minute" })),
        )
            .into_response();
    }
    let Some(jobs) = app.relay.sender(slug) else {
        return offline(slug);
    };

    let (parts, body) = req.into_parts();
    let host = parts
        .headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("")
        .to_string();
    let mut headers: Vec<(String, String)> = parts
        .headers
        .iter()
        .filter(|(k, _)| {
            let k = k.as_str();
            !is_hop_by_hop(k) && k != "host" && !k.starts_with("x-forwarded-")
        })
        .filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string())))
        .collect();
    headers.push(("x-forwarded-for".into(), ip.to_string()));
    headers.push((
        "x-forwarded-proto".into(),
        if https { "https" } else { "http" }.into(),
    ));
    headers.push(("x-forwarded-host".into(), host));

    let start = ReqStart {
        kind: "req_start",
        id: db::new_id(),
        method: parts.method.to_string(),
        path,
        query: parts.uri.query().unwrap_or("").to_string(),
        headers,
    };
    let (reply, response) = oneshot::channel();
    if jobs.send(Job { start, body, reply }).await.is_err() {
        return offline(slug);
    }
    let head = match response.await {
        Ok(Ok(head)) => head,
        Ok(Err(ProxyError::Timeout)) => {
            return gateway_error(
                StatusCode::GATEWAY_TIMEOUT,
                "Your Mora server took too long to answer.",
            );
        }
        Ok(Err(ProxyError::Disconnected)) => {
            return gateway_error(
                StatusCode::BAD_GATEWAY,
                "The connection to your Mora server dropped.",
            );
        }
        Err(_) => return offline(slug),
    };

    let Ok(status) = StatusCode::from_u16(head.status) else {
        return gateway_error(
            StatusCode::BAD_GATEWAY,
            "Your Mora server sent an invalid status.",
        );
    };
    let mut out = Response::builder().status(status);
    for (k, v) in &head.headers {
        if !is_hop_by_hop(k) {
            out = out.header(k.as_str(), v.as_str());
        }
    }
    let stream = futures_util::stream::unfold(head.body, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    out.body(Body::from_stream(stream)).unwrap_or_else(|_| {
        gateway_error(
            StatusCode::BAD_GATEWAY,
            "Your Mora server sent invalid headers.",
        )
    })
}

fn page(title: &str, message: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{title}</title><style>body{{margin:0;min-height:100vh;display:grid;place-items:center;background:#0c0b0a;color:#e9e4dc;\
         font:16px/1.5 -apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif}}main{{max-width:28rem;padding:2rem;text-align:center}}\
         h1{{font-weight:600;font-size:1.25rem}}p{{color:#a59d92}}code{{color:#e9e4dc}}</style></head>\
         <body><main><h1>{title}</h1><p>{message}</p></main></body></html>"
    )
}

fn offline(slug: &str) -> Response {
    let html = page(
        "This Mora library is offline",
        &format!(
            "<code>{slug}</code> is not connected right now. Check that the Mora server is running and online, then reload."
        ),
    );
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(header::RETRY_AFTER, "30")],
        Html(html),
    )
        .into_response()
}

fn gateway_error(status: StatusCode, message: &str) -> Response {
    (status, Html(page("Mora Link", message))).into_response()
}

// ---- Login rate limit ------------------------------------------------------

/// Fixed-window per-IP counter.
pub struct RateLimiter {
    limit: u32,
    window: Duration,
    hits: Mutex<HashMap<IpAddr, (Instant, u32)>>,
}

impl RateLimiter {
    pub fn new(limit: u32, window: Duration) -> Self {
        Self {
            limit,
            window,
            hits: Mutex::new(HashMap::new()),
        }
    }

    pub fn allow(&self, ip: IpAddr) -> bool {
        let now = Instant::now();
        let mut hits = self.hits.lock().unwrap_or_else(|e| e.into_inner());
        if hits.len() > 4096 {
            hits.retain(|_, (start, _)| now.duration_since(*start) < self.window);
        }
        let entry = hits.entry(ip).or_insert((now, 0));
        if now.duration_since(entry.0) >= self.window {
            *entry = (now, 0);
        }
        entry.1 += 1;
        entry.1 <= self.limit
    }
}

// ---- Console API -----------------------------------------------------------

pub async fn list_slugs(State(app): State<AppState>, who: Auth) -> ApiResult<Json<Value>> {
    let conn = app.db.lock();
    let mut stmt = conn.prepare(
        "SELECT slug, created_at, last_connected_at, bytes_proxied FROM relay_slugs WHERE account_id = ?1 ORDER BY slug",
    )?;
    let slugs = stmt
        .query_map([&who.account_id], |r| {
            let slug: String = r.get(0)?;
            Ok(json!({
                "online_connections": app.relay.online(&slug),
                "url": format!("https://{slug}.{}", app.cfg.relay_domain),
                "slug": slug,
                "created_at": r.get::<_, String>(1)?,
                "last_connected_at": r.get::<_, Option<String>>(2)?,
                "bytes_proxied": r.get::<_, i64>(3)?,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Json(json!({ "slugs": slugs })))
}
