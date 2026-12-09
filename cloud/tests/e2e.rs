//! End-to-end tests against real listeners on loopback ports.

use std::net::SocketAddr;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::routing::post;
use futures_util::{SinkExt, StreamExt};
use hmac::{Hmac, Mac};
use mora_cloud::{App, AppState, Config};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use sha2::Sha256;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

const WEBHOOK_SECRET: &str = "whsec_test_secret";
const WORKER_TOKEN: &str = "worker-token-123";

struct Env {
    cloud: String,
    relay: SocketAddr,
    http: Client,
    #[allow(dead_code)]
    app: AppState,
}

async fn boot() -> Env {
    let db = std::env::temp_dir().join(format!("mora-cloud-test-{}.db", uuid::Uuid::new_v4()));
    let cfg = Config {
        cloud_bind: "127.0.0.1:0".parse().unwrap(),
        relay_bind: "127.0.0.1:0".parse().unwrap(),
        db,
        public_url: "http://cloud.test".into(),
        relay_domain: "relay.test".into(),
        stripe_secret_key: None,
        stripe_webhook_secret: Some(WEBHOOK_SECRET.into()),
        allow_sandbox_billing: true,
        garage_bin: "/nonexistent/garage".into(),
        garage_endpoint: "https://s3.example.test".into(),
        vault_access_key_id: Some("GKdevkey".into()),
        vault_secret_access_key: Some("devsecret".into()),
        default_gpu_worker: None,
        worker_token: Some(WORKER_TOKEN.into()),
    };
    let cloud = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (cloud_addr, relay_addr) = (cloud.local_addr().unwrap(), relay.local_addr().unwrap());
    let app = App::open(cfg).unwrap();
    tokio::spawn(mora_cloud::run(app.clone(), cloud, relay));
    Env {
        cloud: format!("http://{cloud_addr}"),
        relay: relay_addr,
        http: Client::new(),
        app,
    }
}

/// Register an account; returns (account id, session cookie header value).
async fn signup(env: &Env, email: &str) -> (String, String) {
    let resp = env
        .http
        .post(format!("{}/v1/auth/register", env.cloud))
        .json(&json!({ "email": email, "password": "correct horse", "display_name": "Lucas" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let set_cookie = resp.headers()["set-cookie"].to_str().unwrap().to_string();
    assert!(
        set_cookie.contains("HttpOnly") && !set_cookie.contains("Domain="),
        "{set_cookie}"
    );
    let cookie = set_cookie.split(';').next().unwrap().to_string();
    let body: Value = resp.json().await.unwrap();
    (body["id"].as_str().unwrap().to_string(), cookie)
}

async fn new_key(env: &Env, cookie: &str) -> String {
    let body: Value = env
        .http
        .post(format!("{}/v1/keys", env.cloud))
        .header("cookie", cookie)
        .json(&json!({ "label": "test" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    body["key"].as_str().unwrap().to_string()
}

async fn get_json(env: &Env, path: &str, auth: (&str, &str)) -> Value {
    env.http
        .get(format!("{}{path}", env.cloud))
        .header(auth.0, auth.1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

fn sign(payload: &str, t: i64) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(WEBHOOK_SECRET.as_bytes()).unwrap();
    mac.update(format!("{t}.{payload}").as_bytes());
    format!("t={t},v1={}", hex::encode(mac.finalize().into_bytes()))
}

async fn post_webhook(env: &Env, payload: &str, signature: &str) -> reqwest::Response {
    env.http
        .post(format!("{}/v1/billing/webhook/stripe", env.cloud))
        .header("stripe-signature", signature)
        .header("content-type", "application/json")
        .body(payload.to_string())
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn health_and_console() {
    let env = boot().await;
    let health: Value = env
        .http
        .get(format!("{}/health", env.cloud))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        health,
        json!({ "service": "mora-cloud", "status": "ok", "active_tunnels": 0, "compute_workers": 0 })
    );
    let html = env
        .http
        .get(format!("{}/device?code=MORA-ABCD", env.cloud))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(html.contains("Approve &amp; Connect NAS"));
}

#[tokio::test]
async fn stripe_webhook_is_signed_and_idempotent() {
    let env = boot().await;
    let (account, cookie) = signup(&env, "pay@example.com").await;
    let now = chrono::Utc::now().timestamp();

    let topup = json!({
        "id": "evt_topup_1", "type": "checkout.session.completed", "livemode": true,
        "data": { "object": {
            "id": "cs_1", "mode": "payment", "payment_status": "paid", "amount_total": 2500,
            "client_reference_id": account, "customer": "cus_123",
            "metadata": { "account_id": account, "kind": "topup" }
        }}
    })
    .to_string();

    // Wrong secret, stale timestamp, and missing header are all rejected.
    let forged = sign(&topup.replace("2500", "999999"), now);
    assert_eq!(
        post_webhook(&env, &topup, &forged).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        post_webhook(&env, &topup, &sign(&topup, now - 3600))
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        post_webhook(&env, &topup, "").await.status(),
        StatusCode::BAD_REQUEST
    );

    // The same event delivered twice credits once.
    let first: Value = post_webhook(&env, &topup, &sign(&topup, now))
        .await
        .json()
        .await
        .unwrap();
    let second: Value = post_webhook(&env, &topup, &sign(&topup, now))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(first["applied"], true);
    assert_eq!(second["applied"], false);

    let summary = get_json(&env, "/v1/billing/summary", ("cookie", &cookie)).await;
    assert_eq!(summary["balance_cents"], 2500);
    let ledger = summary["ledger"].as_array().unwrap();
    assert_eq!(ledger.len(), 1);
    assert_eq!(ledger[0]["event_id"], "evt_topup_1");
    assert_eq!(ledger[0]["mode"], "live");
    assert_eq!(ledger[0]["kind"], "topup");

    // Pro subscription, then cancellation via the stored Stripe customer.
    let pro = json!({
        "id": "evt_pro_1", "type": "checkout.session.completed", "livemode": true,
        "data": { "object": { "payment_status": "paid", "amount_total": 500, "customer": "cus_123",
                              "metadata": { "account_id": account, "kind": "pro" } } }
    })
    .to_string();
    post_webhook(&env, &pro, &sign(&pro, now)).await;
    assert_eq!(
        get_json(&env, "/v1/me", ("cookie", &cookie)).await["plan"],
        "pro"
    );

    let ended = json!({
        "id": "evt_sub_del_1", "type": "customer.subscription.deleted", "livemode": true,
        "data": { "object": { "customer": "cus_123" } }
    })
    .to_string();
    post_webhook(&env, &ended, &sign(&ended, now)).await;
    let me = get_json(&env, "/v1/me", ("cookie", &cookie)).await;
    assert_eq!(me["plan"], "free");
    assert_eq!(me["balance_cents"], 2500);
}

#[tokio::test]
async fn sandbox_checkout_and_vault_fallback() {
    let env = boot().await;
    let (_, cookie) = signup(&env, "sbx@example.com").await;
    let r: Value = env
        .http
        .post(format!("{}/v1/billing/checkout", env.cloud))
        .header("cookie", &cookie)
        .json(&json!({ "kind": "topup", "amount_cents": 1000 }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        r,
        json!({ "ok": true, "mode": "sandbox", "balance_cents": 1000, "plan": "free" })
    );

    let vault = || async {
        env.http
            .post(format!("{}/v1/vault/provision", env.cloud))
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };
    let first = vault().await;
    assert_eq!(first["endpoint_url"], "https://s3.example.test");
    assert_eq!(first["region"], "garage");
    assert!(first["bucket"].as_str().unwrap().starts_with("mora-vault-"));
    assert_eq!(first["access_key_id"], "GKdevkey");
    assert_eq!(
        vault().await,
        first,
        "second provision returns the same bucket"
    );
}

#[tokio::test]
async fn device_code_pairing() {
    let env = boot().await;
    let (_, cookie) = signup(&env, "nas@example.com").await;
    let start: Value = env
        .http
        .post(format!("{}/v1/device/start", env.cloud))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let device_code = start["device_code"].as_str().unwrap();
    let user_code = start["user_code"].as_str().unwrap();
    assert!(user_code.starts_with("MORA-") && user_code.len() == 9);
    assert_eq!(
        start["verify_url"],
        format!("http://cloud.test/device?code={user_code}")
    );
    assert_eq!(start["expires_in"], 600);

    let poll = || async {
        env.http
            .post(format!("{}/v1/device/poll", env.cloud))
            .json(&json!({ "device_code": device_code }))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };
    assert_eq!(poll().await, json!({ "status": "pending" }));

    // Approval needs a signed-in user.
    let anon = env
        .http
        .post(format!("{}/v1/device/approve", env.cloud))
        .json(&json!({ "user_code": user_code }))
        .send()
        .await
        .unwrap();
    assert_eq!(anon.status(), StatusCode::UNAUTHORIZED);
    let approved = env
        .http
        .post(format!("{}/v1/device/approve", env.cloud))
        .header("cookie", &cookie)
        .json(&json!({ "user_code": user_code.to_lowercase() }))
        .send()
        .await
        .unwrap();
    assert_eq!(approved.status(), StatusCode::OK);

    let delivered = poll().await;
    assert_eq!(delivered["status"], "approved");
    assert_eq!(delivered["account_email"], "nas@example.com");
    assert_eq!(delivered["cloud_url"], "http://cloud.test");
    let key = delivered["api_key"].as_str().unwrap();
    assert!(key.starts_with("mc_live_"));

    // Delivered exactly once; the plaintext is gone afterwards.
    assert_eq!(poll().await, json!({ "status": "consumed" }));
    let me = get_json(&env, "/v1/me", ("authorization", &format!("Bearer {key}"))).await;
    assert_eq!(me["email"], "nas@example.com");
    let keys = get_json(&env, "/v1/keys", ("cookie", &cookie)).await;
    assert_eq!(keys["keys"][0]["label"], format!("NAS ({user_code})"));
}

/// A fake GPU worker: 200 with image bytes, unless the body asks it to fail.
async fn spawn_worker() -> String {
    let app = Router::new().route(
        "/v1/darkroom/pipeline",
        post(|body: Bytes| async move {
            if body.windows(4).any(|w| w == b"FAIL") {
                (
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                    "spektra crashed",
                )
                    .into_response()
            } else {
                (
                    [("content-type", "image/jpeg"), ("x-mora-elapsed-ms", "12")],
                    "JPEGBYTES",
                )
                    .into_response()
            }
        }),
    );
    use axum::response::IntoResponse;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test]
async fn compute_reserves_settles_and_refunds() {
    let env = boot().await;
    let (_, cookie) = signup(&env, "gpu@example.com").await;
    let key = new_key(&env, &cookie).await;
    let bearer = format!("Bearer {key}");
    let render = |body: &'static str| {
        env.http
            .post(format!("{}/v1/compute/render", env.cloud))
            .header("authorization", &bearer)
            .header("content-type", "multipart/form-data; boundary=x")
            .body(body)
            .send()
    };

    // No worker yet: refuse without charging.
    assert_eq!(
        render("ok").await.unwrap().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );

    let worker = spawn_worker().await;
    let reg = |token: &str| {
        env.http
            .post(format!("{}/v1/compute/workers/register", env.cloud))
            .bearer_auth(token)
            .json(&json!({ "id": "lucaspc", "url": worker }))
            .send()
    };
    assert_eq!(
        reg("wrong").await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(reg(WORKER_TOKEN).await.unwrap().status(), StatusCode::OK);
    let status: Value = env
        .http
        .get(format!("{}/v1/compute/status", env.cloud))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        status,
        json!({ "mode": "beta", "online_workers": 1, "queue_depth": 0, "price_per_render_cents": 2 })
    );

    // Empty balance -> 402 with the numbers the client needs.
    let resp = render("ok").await.unwrap();
    assert_eq!(resp.status(), StatusCode::PAYMENT_REQUIRED);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["balance_cents"], 0);
    assert_eq!(body["required_cents"], 2);

    env.http
        .post(format!("{}/v1/billing/checkout", env.cloud))
        .header("cookie", &cookie)
        .json(&json!({ "kind": "topup", "amount_cents": 100 }))
        .send()
        .await
        .unwrap();

    // Success: charged 2 cents, worker bytes and headers pass through.
    let ok = render("ok").await.unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    assert_eq!(ok.headers()["content-type"], "image/jpeg");
    assert_eq!(ok.headers()["x-mora-cost-cents"], "2");
    assert_eq!(ok.text().await.unwrap(), "JPEGBYTES");
    let summary = get_json(&env, "/v1/billing/summary", ("cookie", &cookie)).await;
    assert_eq!(summary["balance_cents"], 98);

    // Worker failure: the reservation is refunded.
    let failed = render("FAIL").await.unwrap();
    assert_eq!(failed.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(failed.headers()["x-mora-cost-cents"], "0");
    let summary = get_json(&env, "/v1/billing/summary", ("cookie", &cookie)).await;
    assert_eq!(summary["balance_cents"], 98);
    let kinds: Vec<&str> = summary["ledger"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "compute_release",
            "compute_reserve",
            "compute_settle",
            "compute_reserve",
            "topup"
        ]
    );
}

// ---- Mora Link -------------------------------------------------------------

const PHOTO: &[u8] = b"0123456789";

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn dial(
    relay: SocketAddr,
    slug: &str,
    key: &str,
) -> Result<Ws, tokio_tungstenite::tungstenite::Error> {
    let mut req = format!("ws://{relay}/ws/register?slug={slug}")
        .into_client_request()
        .unwrap();
    req.headers_mut()
        .insert("authorization", format!("Bearer {key}").parse().unwrap());
    tokio_tungstenite::connect_async(req)
        .await
        .map(|(ws, _)| ws)
}

fn text(v: Value) -> Message {
    Message::Text(v.to_string().into())
}

/// A minimal NAS speaking the tunnel protocol:
/// * `GET /photo.jpg` with `Range: bytes=2-5` -> 206 + Content-Range
/// * `POST /echo` -> 200 echoing the body in 64 KiB frames
/// * `GET /stream` -> endless frames until `cancel`, then `res_end`
/// * anything else -> 200 `ok`
async fn fake_nas(ws: Ws) {
    let (mut tx, mut rx) = ws.split();
    while let Some(Ok(msg)) = rx.next().await {
        let Message::Text(t) = msg else { continue };
        let start: Value = serde_json::from_str(t.as_str()).unwrap();
        if start["type"] != "req_start" {
            continue;
        }
        let id = start["id"].as_str().unwrap().to_string();
        let mut body = Vec::new();
        while let Some(Ok(m)) = rx.next().await {
            match m {
                Message::Binary(b) => {
                    assert!(b.len() <= 64 * 1024);
                    body.extend_from_slice(&b);
                }
                Message::Text(t) if t.as_str().contains("req_end") => break,
                _ => {}
            }
        }
        let header = |name: &str| {
            start["headers"]
                .as_array()
                .unwrap()
                .iter()
                .find(|h| h[0] == name)
                .map(|h| h[1].as_str().unwrap().to_string())
        };
        let path = start["path"].as_str().unwrap();
        match path {
            "/photo.jpg" => {
                assert_eq!(header("range").as_deref(), Some("bytes=2-5"));
                assert_eq!(start["query"], "size=thumb");
                tx.send(text(
                    json!({ "type": "res_start", "id": id, "status": 206, "headers": [
                    ["content-type", "image/jpeg"], ["content-range", "bytes 2-5/10"],
                    ["content-length", "4"], ["accept-ranges", "bytes"]] }),
                ))
                .await
                .unwrap();
                tx.send(Message::Binary(Bytes::from_static(&PHOTO[2..6])))
                    .await
                    .unwrap();
            }
            "/echo" => {
                tx.send(text(json!({ "type": "res_start", "id": id, "status": 200,
                    "headers": [["content-length", body.len().to_string()]] })))
                    .await
                    .unwrap();
                for chunk in body.chunks(64 * 1024) {
                    tx.send(Message::Binary(Bytes::copy_from_slice(chunk)))
                        .await
                        .unwrap();
                }
            }
            "/stream" => {
                tx.send(text(
                    json!({ "type": "res_start", "id": id, "status": 200, "headers": [] }),
                ))
                .await
                .unwrap();
                loop {
                    tokio::select! {
                        m = rx.next() => {
                            if let Some(Ok(Message::Text(t))) = m && t.as_str().contains("cancel") { break; }
                        }
                        r = tx.send(Message::Binary(Bytes::from(vec![7u8; 64 * 1024]))) => r.unwrap(),
                    }
                }
            }
            _ => {
                tx.send(text(json!({ "type": "res_start", "id": id, "status": 200, "headers": [["content-type", "text/plain"]] })))
                    .await
                    .unwrap();
                tx.send(Message::Binary(Bytes::from_static(b"ok")))
                    .await
                    .unwrap();
            }
        }
        tx.send(text(json!({ "type": "res_end", "id": id })))
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn link_relay_forwards_range_requests_end_to_end() {
    let env = boot().await;
    let (_, cookie) = signup(&env, "link@example.com").await;
    let key = new_key(&env, &cookie).await;
    let relay = env.relay;
    let get = |host: &str, path: &str| {
        env.http
            .get(format!("http://{relay}{path}"))
            .header("host", host.to_string())
    };

    // Offline tunnel -> friendly 503 page.
    let offline = get("lucas-nas.relay.test", "/").send().await.unwrap();
    assert_eq!(offline.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(offline.text().await.unwrap().contains("offline"));

    // Bad key and bad slug are refused at the handshake.
    assert!(dial(relay, "lucas-nas", "mc_live_nope").await.is_err());
    assert!(dial(relay, "-bad", &key).await.is_err());

    // A single tunnel socket, so cancel/reuse is exercised on the same connection.
    let ws = dial(relay, "lucas-nas", &key).await.unwrap();
    tokio::spawn(fake_nas(ws));
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Another account cannot take over the slug.
    let (_, other_cookie) = signup(&env, "other@example.com").await;
    let other_key = new_key(&env, &other_cookie).await;
    assert!(dial(relay, "lucas-nas", &other_key).await.is_err());

    // 206 Partial Content survives the tunnel byte-for-byte.
    let resp = get("lucas-nas.relay.test", "/photo.jpg?size=thumb")
        .header("range", "bytes=2-5")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(resp.headers()["content-range"], "bytes 2-5/10");
    assert_eq!(resp.headers()["content-length"], "4");
    assert_eq!(resp.headers()["content-type"], "image/jpeg");
    assert_eq!(resp.bytes().await.unwrap().as_ref(), &PHOTO[2..6]);

    // Same via the local-testing path prefix.
    let resp = get(
        &format!("127.0.0.1:{}", relay.port()),
        "/t/lucas-nas/photo.jpg?size=thumb",
    )
    .header("range", "bytes=2-5")
    .send()
    .await
    .unwrap();
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(resp.bytes().await.unwrap().as_ref(), &PHOTO[2..6]);
    // ...but not on the public relay domain, where tunnels would share an origin.
    assert_eq!(
        get("relay.test", "/t/lucas-nas/photo.jpg")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );

    // Multi-frame request and response bodies.
    let payload: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let echoed = env
        .http
        .post(format!("http://{relay}/echo"))
        .header("host", "lucas-nas.relay.test")
        .body(payload.clone())
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(echoed.as_ref(), payload.as_slice());

    // Browser drops an endless stream: the relay cancels and the socket is reused.
    let mut stream = get("lucas-nas.relay.test", "/stream").send().await.unwrap();
    assert!(stream.chunk().await.unwrap().is_some());
    drop(stream);
    let after = tokio::time::timeout(
        Duration::from_secs(10),
        get("lucas-nas.relay.test", "/after-cancel").send(),
    )
    .await
    .expect("tunnel reusable after cancel")
    .unwrap();
    assert_eq!(after.text().await.unwrap(), "ok");

    // Console sees the tunnel online with traffic recorded.
    let slugs = get_json(&env, "/v1/link/slugs", ("cookie", &cookie)).await;
    assert_eq!(slugs["slugs"][0]["slug"], "lucas-nas");
    assert_eq!(slugs["slugs"][0]["online_connections"], 1);
    assert_eq!(slugs["slugs"][0]["url"], "https://lucas-nas.relay.test");
    assert!(slugs["slugs"][0]["bytes_proxied"].as_i64().unwrap() > 400_000);
    let health: Value = env
        .http
        .get(format!("{}/health", env.cloud))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["active_tunnels"], 1);

    // Login brute-force guard: 10 per minute per IP, then 429.
    for _ in 0..10 {
        let r = env
            .http
            .post(format!("http://{relay}/api/v1/auth/login"))
            .header("host", "lucas-nas.relay.test")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }
    let limited = env
        .http
        .post(format!("http://{relay}/api/v1/auth/login"))
        .header("host", "lucas-nas.relay.test")
        .send()
        .await
        .unwrap();
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn link_pool_serves_parallel_requests() {
    let env = boot().await;
    let (_, cookie) = signup(&env, "pool@example.com").await;
    let key = new_key(&env, &cookie).await;
    for _ in 0..4 {
        tokio::spawn(fake_nas(dial(env.relay, "pool-nas", &key).await.unwrap()));
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let slugs = get_json(&env, "/v1/link/slugs", ("cookie", &cookie)).await;
    assert_eq!(slugs["slugs"][0]["online_connections"], 4);

    let relay = env.relay;
    let requests = (0..16).map(|_| {
        env.http
            .get(format!("http://{relay}/photo.jpg?size=thumb"))
            .header("host", "pool-nas.relay.test")
            .header("range", "bytes=2-5")
            .send()
    });
    for resp in futures_util::future::join_all(requests).await {
        let resp = resp.unwrap();
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(resp.bytes().await.unwrap().as_ref(), &PHOTO[2..6]);
    }
}
