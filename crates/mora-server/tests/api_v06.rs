//! v0.6 API surface over the real router: tokens, scopes, revocation, docs, stats, pipelines.

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use mora_core::MoraDb;
use serde_json::{Value, json};
use tower::ServiceExt;

fn app() -> (Router, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("mora-api-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let router = mora_server::build_router(
        MoraDb::open_in_memory().unwrap(),
        mora_server::ServerConfig {
            cache_dir: dir.join("cache"),
            data_dir: dir.clone(),
            local_base: "http://127.0.0.1:0".into(),
            ..Default::default()
        },
    );
    (router, dir)
}

async fn call(
    app: &Router,
    method: &str,
    path: &str,
    auth: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, Value, String, axum::http::HeaderMap) {
    let mut req = Request::builder()
        .method(method)
        .uri(format!("/api/v1{path}"));
    for (k, v) in auth {
        req = req.header(*k, *v);
    }
    let req = match body {
        Some(b) => req
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(b.to_string())),
        None => req.body(Body::empty()),
    }
    .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await.unwrap();
    let text = String::from_utf8_lossy(&bytes).to_string();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::Null),
        text,
        headers,
    )
}

#[tokio::test]
async fn tokens_scopes_revocation_docs_stats_and_pipelines() {
    let (app, dir) = app();

    // First-run owner setup -> session cookie.
    let (s, _, _, h) = call(
        &app,
        "POST",
        "/auth/setup",
        &[],
        Some(json!({ "username": "lucas", "password": "correct horse" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let cookie = h[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let session = [("cookie", cookie.as_str())];

    // Unauthenticated requests are rejected.
    assert_eq!(
        call(&app, "GET", "/vaults", &[], None).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&app, "GET", "/auth/tokens", &[], None).await.0,
        StatusCode::UNAUTHORIZED
    );

    // Mint tokens with the browser session.
    let (s, admin, _, _) = call(
        &app,
        "POST",
        "/auth/tokens",
        &session,
        Some(json!({ "name": "cli" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{admin}");
    let admin_tok = admin["token"].as_str().unwrap().to_string();
    assert!(admin_tok.starts_with("mora_pat_"));
    assert_eq!(admin["info"]["scopes"], json!(["admin"]));
    assert_eq!(admin["info"]["prefix"], json!(&admin_tok[..14]));
    let (_, read, _, _) = call(
        &app,
        "POST",
        "/auth/tokens",
        &session,
        Some(json!({ "name": "viewer", "scopes": ["read"], "expires_days": 7 })),
    )
    .await;
    let read_tok = read["token"].as_str().unwrap().to_string();
    assert!(read["info"]["expires_at"].is_string());

    let bearer = format!("Bearer {admin_tok}");
    let admin_auth = [("authorization", bearer.as_str())];
    let read_auth = [("x-api-key", read_tok.as_str())];

    // Bearer and X-API-Key both authenticate.
    let (s, vaults, _, _) = call(&app, "GET", "/vaults", &admin_auth, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(vaults.as_array().unwrap().len(), 1);
    assert_eq!(
        call(&app, "GET", "/vaults", &read_auth, None).await.0,
        StatusCode::OK
    );
    let (_, st, _, _) = call(&app, "GET", "/auth/status", &read_auth, None).await;
    assert_eq!(st["authenticated"], true);
    assert_eq!(st["token"]["name"], "viewer");

    // Scope enforcement: read token cannot write; admin can.
    let album = json!({ "title": "Kyoto" });
    let (s, err, _, _) = call(&app, "POST", "/albums", &read_auth, Some(album.clone())).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert!(
        err["error"].as_str().unwrap().contains("scopes: read"),
        "{err}"
    );
    assert_eq!(
        call(
            &app,
            "POST",
            "/auth/tokens",
            &read_auth,
            Some(json!({ "name": "x" }))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (s, created, _, _) = call(&app, "POST", "/albums", &admin_auth, Some(album)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(created["title"], "Kyoto");

    // Listing never exposes plaintext or hashes.
    let (_, list, text, _) = call(&app, "GET", "/auth/tokens", &admin_auth, None).await;
    assert_eq!(list["tokens"].as_array().unwrap().len(), 2);
    assert!(!text.contains(&read_tok) && !text.contains("token_hash"));

    // Revocation is immediate.
    let id = read["info"]["id"].as_str().unwrap();
    let (s, rev, _, _) = call(
        &app,
        "DELETE",
        &format!("/auth/tokens/{id}"),
        &admin_auth,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(rev, json!({ "revoked": true, "id": id }));
    assert_eq!(
        call(&app, "GET", "/vaults", &read_auth, None).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (_, audit, _, _) = call(&app, "GET", "/audit?limit=20", &admin_auth, None).await;
    let actions: Vec<&str> = audit
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a["action"].as_str())
        .collect();
    assert!(actions.contains(&"api_token.created") && actions.contains(&"api_token.revoked"));

    // Public, read-only discovery.
    let (s, spec, _, _) = call(&app, "GET", "/openapi.json", &[], None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(spec["openapi"], "3.1.0");
    let tags: Vec<&str> = spec["tags"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for t in [
        "auth", "vaults", "assets", "albums", "darkroom", "vision", "prewarm", "ai", "backup",
        "link", "plugins",
    ] {
        assert!(tags.contains(&t), "tag {t}");
    }
    assert!(spec["paths"]["/auth/tokens/{id}"]["delete"].is_object());
    let (s, _, html, h) = call(&app, "GET", "/docs", &[], None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        h[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/html")
    );
    assert!(html.contains("/api/v1/openapi.json") && !html.contains("https://"));
    let (s, caps, _, _) = call(&app, "GET", "/capabilities", &[], None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(caps["auth_methods"], json!(["cookie", "bearer", "api_key"]));
    assert!(caps["endpoints_count"].as_u64().unwrap() > 100);

    // Stats & pipelines.
    let (s, stats, _, _) = call(&app, "GET", "/stats", &admin_auth, None).await;
    assert_eq!(s, StatusCode::OK, "{stats}");
    assert_eq!(stats["library"]["albums"], 1);
    for k in ["thumbs", "videos", "darkroom"] {
        assert!(stats["cache"][k]["bytes"].is_u64());
    }
    assert!(stats["pipelines"]["prewarm"]["thumbs"].is_object());
    assert_eq!(
        call(&app, "GET", "/stats", &[], None).await.0,
        StatusCode::UNAUTHORIZED
    );

    let (s, ps, _, _) = call(&app, "GET", "/prewarm/status", &admin_auth, None).await;
    assert_eq!(s, StatusCode::OK);
    for k in [
        "running",
        "paused",
        "total",
        "completed",
        "skipped",
        "failed",
        "concurrency",
        "rate_per_sec",
        "eta_secs",
        "last_error",
    ] {
        assert!(
            ps["thumbs"].get(k).is_some() && ps["videos"].get(k).is_some(),
            "{k}"
        );
    }
    let (_, t, _, _) = call(
        &app,
        "POST",
        "/prewarm/thumbs",
        &admin_auth,
        Some(json!({ "concurrency": 99 })),
    )
    .await;
    assert_eq!(t["concurrency"], 24);
    let (_, v, _, _) = call(&app, "POST", "/prewarm/videos", &admin_auth, None).await;
    assert_eq!(v["concurrency"], 2);
    let (_, p, _, _) = call(&app, "POST", "/prewarm/pause", &admin_auth, None).await;
    assert_eq!(
        (p["thumbs"]["paused"].clone(), p["videos"]["paused"].clone()),
        (json!(true), json!(true))
    );
    let (_, p, _, _) = call(&app, "POST", "/prewarm/resume", &admin_auth, None).await;
    assert_eq!(p["thumbs"]["paused"], false);
    let (_, p, _, _) = call(&app, "POST", "/prewarm/cancel", &admin_auth, None).await;
    assert_eq!(p["videos"]["running"], false);

    let (s, vi, _, _) = call(
        &app,
        "POST",
        "/vision/index",
        &admin_auth,
        Some(json!({ "concurrency": 5 })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(vi["concurrency"], 5);
    assert!(vi.get("rate_per_sec").is_some() && vi.get("eta_secs").is_some());
    let (_, vi, _, _) = call(
        &app,
        "POST",
        "/vision/index?concurrency=1",
        &admin_auth,
        None,
    )
    .await;
    assert_eq!(vi["concurrency"], 1);
    let (_, vi, _, _) = call(&app, "POST", "/vision/pause", &admin_auth, None).await;
    assert_eq!(vi["paused"], true);
    let (_, vi, _, _) = call(&app, "POST", "/vision/resume", &admin_auth, None).await;
    assert_eq!(vi["paused"], false);
    let _ = std::fs::remove_dir_all(dir);
}
