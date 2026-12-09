//! Mora Link: a pool of outbound WSS tunnels to the mora-cloud relay that
//! replays each tunnelled HTTP request against this server and streams the
//! response back verbatim (Range / 206 / Content-Range pass straight through).

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use mora_core::{MoraError, Result};
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::{ApiResult, AppState};

pub const DEFAULT_RELAY: &str = "wss://relay.moraphotos.com";
const POOL: usize = 4;
const FRAME: usize = 64 * 1024;
const SETTING: &str = "link";
/// Hop-by-hop headers never cross the tunnel.
const HOP: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "host",
    "content-length",
];

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Sink = SplitSink<Ws, Message>;
type Source = SplitStream<Ws>;

#[derive(Serialize, Deserialize, Clone)]
struct LinkConfig {
    relay_url: String,
    slug: String,
    api_key_enc: String,
    enabled: bool,
}

#[derive(Default)]
struct Stats {
    connected: AtomicUsize,
    served: AtomicU64,
    last_error: Mutex<Option<String>>,
}

#[derive(Default)]
pub struct Link {
    stop: Mutex<Option<watch::Sender<bool>>>,
    stats: Arc<Stats>,
}

impl Link {
    pub fn start(&self, relay_url: &str, slug: &str, api_key: String, local_base: String) {
        self.stop();
        let (tx, rx) = watch::channel(false);
        *self.stop.lock().unwrap() = Some(tx);
        *self.stats.last_error.lock().unwrap() = None;
        let mut url = relay_url.trim_end_matches('/').to_string();
        if !url.contains("/ws/register") {
            url.push_str("/ws/register");
        }
        let url = format!("{url}?slug={slug}");
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .build()
            .expect("reqwest client");
        for _ in 0..POOL {
            tokio::spawn(channel_loop(
                url.clone(),
                api_key.clone(),
                local_base.clone(),
                http.clone(),
                self.stats.clone(),
                rx.clone(),
            ));
        }
    }

    pub fn stop(&self) {
        if let Some(tx) = self.stop.lock().unwrap().take() {
            let _ = tx.send(true);
        }
    }

    fn running(&self) -> bool {
        self.stop.lock().unwrap().is_some()
    }
}

struct Connected(Arc<Stats>);

impl Drop for Connected {
    fn drop(&mut self) {
        self.0.connected.fetch_sub(1, Ordering::Relaxed);
    }
}

async fn channel_loop(
    url: String,
    api_key: String,
    local: String,
    http: reqwest::Client,
    stats: Arc<Stats>,
    mut stop: watch::Receiver<bool>,
) {
    let mut backoff = Duration::from_secs(1);
    loop {
        let res = tokio::select! {
            r = run_channel(&url, &api_key, &local, &http, &stats, &mut backoff) => r,
            _ = stop.changed() => return,
        };
        if let Err(e) = res {
            tracing::debug!("mora link channel: {e}");
            *stats.last_error.lock().unwrap() = Some(e);
        }
        let jitter = rand::thread_rng().gen_range(0..=backoff.as_millis() as u64 / 2);
        let wait = backoff + Duration::from_millis(jitter);
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = stop.changed() => return,
        }
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}

async fn run_channel(
    url: &str,
    api_key: &str,
    local: &str,
    http: &reqwest::Client,
    stats: &Arc<Stats>,
    backoff: &mut Duration,
) -> std::result::Result<(), String> {
    let mut req = url.into_client_request().map_err(|e| e.to_string())?;
    req.headers_mut().insert(
        "authorization",
        format!("Bearer {api_key}")
            .parse()
            .map_err(|_| "invalid api key".to_string())?,
    );
    let (ws, _) = tokio_tungstenite::connect_async(req)
        .await
        .map_err(|e| format!("connect {url}: {e}"))?;
    *backoff = Duration::from_secs(1);
    stats.connected.fetch_add(1, Ordering::Relaxed);
    *stats.last_error.lock().unwrap() = None;
    let _guard = Connected(stats.clone());
    let (mut sink, mut source) = ws.split();
    loop {
        match source.next().await {
            Some(Ok(Message::Text(t))) => {
                let v: Value = serde_json::from_str(t.as_str()).unwrap_or(Value::Null);
                if v["type"] == "req_start" {
                    tunnel(&v, &mut sink, &mut source, local, http).await?;
                    stats.served.fetch_add(1, Ordering::Relaxed);
                }
            }
            Some(Ok(Message::Close(_))) | None => return Ok(()),
            Some(Ok(_)) => {}
            Some(Err(e)) => return Err(e.to_string()),
        }
    }
}

async fn send_json(sink: &mut Sink, v: Value) -> std::result::Result<(), String> {
    sink.send(Message::text(v.to_string()))
        .await
        .map_err(|e| e.to_string())
}

enum Control {
    End,
    Cancel,
}

/// A control frame (`req_end` / `cancel`) for request `id`, if that is what `msg` is.
fn control(msg: &Message, id: &str) -> Option<Control> {
    let Message::Text(t) = msg else { return None };
    let v: Value = serde_json::from_str(t.as_str()).ok()?;
    if v["id"] != id {
        return None;
    }
    match v["type"].as_str()? {
        "req_end" => Some(Control::End),
        "cancel" => Some(Control::Cancel),
        _ => None,
    }
}

/// Serve one tunnelled request. Always finishes with `res_end`, even after a cancel.
async fn tunnel(
    start: &Value,
    sink: &mut Sink,
    source: &mut Source,
    local: &str,
    http: &reqwest::Client,
) -> std::result::Result<(), String> {
    let id = start["id"].as_str().unwrap_or("").to_string();
    let end = json!({ "type": "res_end", "id": id });

    let mut body = Vec::new();
    loop {
        let msg = source
            .next()
            .await
            .ok_or("relay closed mid-request")?
            .map_err(|e| e.to_string())?;
        match control(&msg, &id) {
            Some(Control::End) => break,
            Some(Control::Cancel) => return send_json(sink, end).await,
            None => match msg {
                Message::Binary(b) => body.extend_from_slice(&b),
                Message::Close(_) => return Err("relay closed mid-request".into()),
                _ => {}
            },
        }
    }

    let path = start["path"].as_str().unwrap_or("/");
    let query = start["query"].as_str().unwrap_or("");
    let method = reqwest::Method::from_bytes(start["method"].as_str().unwrap_or("GET").as_bytes())
        .unwrap_or(reqwest::Method::GET);
    // The path must stay on this host (`/x`, never `@evil/x` or `//evil/x`).
    let response = if !path.starts_with('/') || path.starts_with("//") {
        Err("bad path".to_string())
    } else {
        let url = if query.is_empty() {
            format!("{local}{path}")
        } else {
            format!("{local}{path}?{query}")
        };
        let mut req = http.request(method, url);
        for pair in start["headers"].as_array().into_iter().flatten() {
            if let (Some(k), Some(v)) = (pair[0].as_str(), pair[1].as_str())
                && !HOP.contains(&k.to_ascii_lowercase().as_str())
            {
                req = req.header(k, v);
            }
        }
        if !body.is_empty() {
            req = req.body(body);
        }
        req.send().await.map_err(|e| e.to_string())
    };
    let mut resp = match response {
        Ok(r) => r,
        Err(e) => {
            send_json(
                sink,
                json!({ "type": "res_start", "id": id, "status": 502,
                        "headers": [["content-type", "text/plain"]] }),
            )
            .await?;
            sink.send(Message::binary(format!("Mora Link: {e}").into_bytes()))
                .await
                .map_err(|e| e.to_string())?;
            return send_json(sink, end).await;
        }
    };
    let headers: Vec<Value> = resp
        .headers()
        .iter()
        .filter(|(k, _)| !HOP.contains(&k.as_str()) || k.as_str() == "content-length")
        .filter_map(|(k, v)| Some(json!([k.as_str(), v.to_str().ok()?])))
        .collect();
    send_json(
        sink,
        json!({ "type": "res_start", "id": id, "status": resp.status().as_u16(), "headers": headers }),
    )
    .await?;

    let mut buf: Vec<u8> = Vec::with_capacity(FRAME);
    loop {
        tokio::select! {
            chunk = resp.chunk() => match chunk {
                Ok(Some(c)) => {
                    buf.extend_from_slice(&c);
                    while buf.len() >= FRAME {
                        let rest = buf.split_off(FRAME);
                        let frame = std::mem::replace(&mut buf, rest);
                        sink.send(Message::binary(frame)).await.map_err(|e| e.to_string())?;
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    tracing::debug!("mora link: local body error: {e}");
                    break;
                }
            },
            msg = source.next() => match msg {
                Some(Ok(m)) => {
                    if matches!(control(&m, &id), Some(Control::Cancel)) {
                        return send_json(sink, end).await;
                    }
                    if matches!(m, Message::Close(_)) {
                        return Err("relay closed mid-response".into());
                    }
                }
                Some(Err(e)) => return Err(e.to_string()),
                None => return Err("relay closed mid-response".into()),
            },
        }
    }
    if !buf.is_empty() {
        sink.send(Message::binary(buf))
            .await
            .map_err(|e| e.to_string())?;
    }
    send_json(sink, end).await
}

// ---------------------------------------------------------------------------
// Routes & boot
// ---------------------------------------------------------------------------

fn load_config(state: &AppState) -> Result<Option<LinkConfig>> {
    Ok(state
        .db
        .get_setting(SETTING)?
        .and_then(|v| serde_json::from_value(v).ok()))
}

/// Resume the tunnel on boot if it was left enabled.
pub fn autostart(state: &AppState) {
    match load_config(state) {
        Ok(Some(cfg)) if cfg.enabled => match state.gpu.secrets.open(&cfg.api_key_enc) {
            Ok(key) => {
                tracing::info!("Mora Link: connecting {} as {}", cfg.relay_url, cfg.slug);
                state
                    .link
                    .start(&cfg.relay_url, &cfg.slug, key, state.local_base.clone());
            }
            Err(e) => tracing::warn!("Mora Link not started: {e}"),
        },
        Ok(_) => {}
        Err(e) => tracing::warn!("Mora Link config unreadable: {e}"),
    }
}

/// `wss://relay.example.com` -> `https://{slug}.relay.example.com`. A local
/// relay (IP or localhost) has no wildcard DNS, so it uses the relay's
/// `/t/{slug}/` path routing instead.
fn public_url(relay_url: &str, slug: &str) -> Option<String> {
    let (scheme, rest) = relay_url.split_once("://")?;
    let authority = rest.split('/').next()?;
    let host = authority.rsplit_once(':').map_or(authority, |(h, _)| h);
    let http = if scheme == "wss" { "https" } else { "http" };
    if host == "localhost" || host.parse::<std::net::IpAddr>().is_ok() {
        Some(format!("{http}://{authority}/t/{slug}/"))
    } else {
        Some(format!("{http}://{slug}.{host}"))
    }
}

pub async fn status(State(state): State<AppState>) -> ApiResult<Value> {
    let cfg = load_config(&state)?;
    let stats = &state.link.stats;
    Ok(Json(json!({
        "enabled": cfg.as_ref().is_some_and(|c| c.enabled),
        "running": state.link.running(),
        "relay_url": cfg.as_ref().map(|c| c.relay_url.clone()),
        "slug": cfg.as_ref().map(|c| c.slug.clone()),
        "public_url": cfg.as_ref().and_then(|c| public_url(&c.relay_url, &c.slug)),
        "connected_channels": stats.connected.load(Ordering::Relaxed),
        "pool_size": POOL,
        "requests_served": stats.served.load(Ordering::Relaxed),
        "last_error": stats.last_error.lock().unwrap().clone(),
    })))
}

#[derive(Deserialize)]
pub struct ConnectBody {
    #[serde(default)]
    relay_url: Option<String>,
    /// Defaults to the Mora Cloud key saved by device pairing.
    #[serde(default)]
    api_key: Option<String>,
    slug: String,
}

pub async fn connect(
    State(state): State<AppState>,
    Json(body): Json<ConnectBody>,
) -> ApiResult<Value> {
    let slug = body.slug.trim().to_ascii_lowercase();
    if slug.len() < 3
        || slug.len() > 32
        || !slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        || slug.starts_with('-')
        || slug.ends_with('-')
    {
        return Err(MoraError::BadRequest(
            "slug must be 3-32 chars of a-z, 0-9 and inner hyphens".into(),
        )
        .into());
    }
    let api_key = match body.api_key.filter(|k| !k.trim().is_empty()) {
        Some(k) => k.trim().to_string(),
        None => crate::cloud_client::api_key(&state)?.ok_or_else(|| {
            MoraError::BadRequest("give api_key or connect Mora Cloud first".into())
        })?,
    };
    let relay_url = body
        .relay_url
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_RELAY.into());
    let cfg = LinkConfig {
        relay_url: relay_url.trim().to_string(),
        slug,
        api_key_enc: state.gpu.secrets.seal(&api_key)?,
        enabled: true,
    };
    state
        .db
        .put_setting(SETTING, &serde_json::to_value(&cfg)?)?;
    state
        .link
        .start(&cfg.relay_url, &cfg.slug, api_key, state.local_base.clone());
    status(State(state)).await
}

pub async fn disconnect(State(state): State<AppState>) -> ApiResult<Value> {
    state.link.stop();
    if let Some(mut cfg) = load_config(&state)? {
        cfg.enabled = false;
        state
            .db
            .put_setting(SETTING, &serde_json::to_value(&cfg)?)?;
    }
    status(State(state)).await
}

pub fn slug(state: &AppState) -> Option<String> {
    load_config(state).ok().flatten().map(|c| c.slug)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_frames_match_only_their_request() {
        let end = Message::text(json!({ "type": "req_end", "id": "r1" }).to_string());
        assert!(matches!(control(&end, "r1"), Some(Control::End)));
        assert!(control(&end, "r2").is_none());
        let cancel = Message::text(json!({ "type": "cancel", "id": "r1" }).to_string());
        assert!(matches!(control(&cancel, "r1"), Some(Control::Cancel)));
        assert!(control(&Message::binary(vec![1, 2]), "r1").is_none());
        assert_eq!(
            public_url("wss://relay.moraphotos.com", "lucas").as_deref(),
            Some("https://lucas.relay.moraphotos.com")
        );
        assert_eq!(
            public_url("ws://127.0.0.1:2301", "lucas").as_deref(),
            Some("http://127.0.0.1:2301/t/lucas/")
        );
    }
}
