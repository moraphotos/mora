//! Discovery, album access and incremental scans through real storage and HTTP handlers.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use mora_core::{Asset, AssetPatch, MoraDb, ScannedFile, VaultKind};
use mora_server::{ServerConfig, build_router, media::scan_vault_directory};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

struct Library {
    db: MoraDb,
    app: Router,
    owner: String,
    shared: String,
    private: String,
    member_key: String,
    owner_key: String,
    read_key: String,
}

impl Library {
    fn new() -> Self {
        let db = MoraDb::open_in_memory().unwrap();
        let owner = db
            .create_user_with_role("owner@test", "Owner", "owner")
            .unwrap()
            .id;
        let member = db.create_user("member@test", "Member").unwrap().id;
        let shared = db
            .create_vault("Shared", VaultKind::Shared, &owner, None, false)
            .unwrap()
            .id;
        let private = db
            .create_vault("Private", VaultKind::Personal, &owner, None, false)
            .unwrap()
            .id;
        let key = |user, scope: &str| {
            db.create_api_token(user, "test", &[scope.to_string()], None)
                .unwrap()
                .0
        };
        let member_key = key(&member, "write");
        let owner_key = key(&owner, "write");
        let read_key = key(&owner, "read");
        let app = build_router(db.clone(), ServerConfig::default());
        Self {
            db,
            app,
            owner,
            shared,
            private,
            member_key,
            owner_key,
            read_key,
        }
    }

    fn photo(&self, vault: &str, path: &str, time: &str, hash: &str, size: i64) -> Asset {
        let f = ScannedFile {
            rel_path: path.into(),
            mime_type: "image/jpeg".into(),
            media_type: "image".into(),
            stack_role: mora_core::stack::classify_role(path).into(),
            sha256: Some(hash.into()),
            file_size: size,
            taken_at: Some(time.parse().unwrap()),
            ..Default::default()
        };
        self.db
            .upsert_scanned_batch(vault, &self.owner, &[f])
            .unwrap();
        self.db.restack_vault(vault).unwrap();
        self.db.get_asset_by_path(vault, path).unwrap()
    }

    async fn call(
        &self,
        method: &str,
        path: &str,
        token: &str,
        body: Value,
        expected: StatusCode,
    ) -> Value {
        let req = Request::builder()
            .uri(format!("/api/v1{path}"))
            .method(method)
            .header("x-api-key", token)
            .header("content-type", "application/json")
            .body(if body.is_null() {
                Body::empty()
            } else {
                Body::from(body.to_string())
            })
            .unwrap();
        let resp = self.app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), 4 << 20).await.unwrap();
        assert_eq!(
            status,
            expected,
            "{method} {path}: {}",
            String::from_utf8_lossy(&bytes)
        );
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    async fn get(&self, path: &str) -> Value {
        self.call("GET", path, &self.member_key, Value::Null, StatusCode::OK)
            .await
    }
}

#[tokio::test]
async fn memories_wrap_year_and_geotags_follow_patch_batch_and_clear() {
    let h = Library::new();
    let photo = |p, t| h.photo(&h.shared, p, t, "", 1);
    let jan = photo("jan.jpg", "2024-01-01T05:00:00Z");
    let dec = photo("dec.jpg", "2024-12-30T00:00:00Z");
    photo("Kyoto/older.jpg", "2023-01-02T00:00:00Z");
    photo("out.jpg", "2024-12-28T00:00:00Z");
    photo("now.jpg", "2025-01-01T00:00:00Z");
    let trash = photo("trash.jpg", "2024-01-01T01:00:00Z");
    let archived = photo("archive.jpg", "2024-01-01T01:00:00Z");
    let hidden = h.photo(&h.private, "hidden.jpg", "2024-01-01T00:00:00Z", "", 1);
    h.db.trash_asset(&trash.id, &h.owner, None).unwrap();
    h.db.patch_asset(
        &archived.id,
        &h.owner,
        AssetPatch {
            is_archived: Some(true),
            is_favorite: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    h.call(
        "POST",
        "/assets/batch",
        &h.owner_key,
        json!({"action":"set_location",
        "asset_ids":[jan.id,dec.id,hidden.id,archived.id],"latitude":-45.03,"longitude":168.66}),
        StatusCode::OK,
    )
    .await;
    let places = h.get("/places?limit=1").await;
    assert_eq!(places[0]["count"], 2);
    assert_eq!(places[0]["country_code"], "NZ");
    assert_eq!(places[0]["place_name_zh"], "皇后镇 · 新西兰");
    for query in ["皇后", "新西兰", "qUEenstown", "new ZEALAND"] {
        assert!(h.db.search_lexical_ids(query).unwrap().contains(&jan.id));
    }
    let result = h
        .get("/memories/on-this-day?date=2025-01-01&per_year=1")
        .await;
    assert_eq!(result["window_days"], 3);
    assert_eq!(result["groups"].as_array().unwrap().len(), 2);
    let g = &result["groups"][0];
    assert_eq!(g["total_count"], 2);
    assert_eq!(g["title_en"], "1 year ago · 2024");
    assert_eq!(g["subtitle_zh"], "皇后镇 · 新西兰");
    assert_eq!(g["cover_asset_id"], jan.id);
    assert_eq!(g["items"].as_array().unwrap().len(), 1);
    assert_eq!(g["items"][0]["place_name"], "Queenstown, New Zealand");
    assert_eq!(result["groups"][1]["subtitle_en"], "Kyoto");
    let reverse = h
        .get("/memories/on-this-day?date=2025-12-31&window_days=1")
        .await;
    assert_eq!(reverse["groups"][0]["total_count"], 2);
    let path = format!("/assets/{}", jan.id);
    let changed = h
        .call(
            "PATCH",
            &path,
            &h.owner_key,
            json!({"latitude":35.68,"longitude":139.76}),
            StatusCode::OK,
        )
        .await;
    assert_eq!(changed["place_name_zh"], "东京 · 日本");
    assert!(
        h.get("/map/points")
            .await
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["place_name"] == "Tokyo, Japan")
    );
    let cleared = h
        .call(
            "PATCH",
            &path,
            &h.owner_key,
            json!({"latitude":null,"longitude":null}),
            StatusCode::OK,
        )
        .await;
    for k in [
        "latitude",
        "longitude",
        "place_city",
        "place_country",
        "place_country_code",
        "place_name",
        "place_name_zh",
    ] {
        assert_eq!(cleared.get(k), Some(&Value::Null));
    }
    h.call(
        "POST",
        "/assets/batch",
        &h.owner_key,
        json!({"action":"clear_location","asset_ids":[dec.id]}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(h.get("/places").await, json!([]));
    h.call(
        "GET",
        "/memories/on-this-day?date=2025-02-29",
        &h.owner_key,
        Value::Null,
        StatusCode::BAD_REQUEST,
    )
    .await;
}

#[tokio::test]
async fn duplicates_use_visible_covers_transitive_bursts_and_quality_priority() {
    let h = Library::new();
    let time = "2024-05-02T15:00:00Z";
    let raw = h.photo(&h.shared, "pair.dng", time, "same", 350);
    let jpeg = h.photo(&h.shared, "pair.jpg", time, "same", 20);
    assert_eq!(raw.stack_id, jpeg.stack_id);
    assert_eq!(h.get("/library/duplicates").await["total_groups"], 0);
    let copy = h.photo(&h.shared, "copy.jpg", time, "same", 5);
    h.db.patch_asset(
        &copy.id,
        &h.owner,
        AssetPatch {
            is_favorite: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    h.photo(&h.private, "secret.jpg", time, "same", 170);
    let a = h.photo(&h.shared, "a.jpg", time, "a", 30);
    let b = h.photo(&h.shared, "b-edit.jpg", "2024-05-02T15:00:40Z", "b", 10);
    let c = h.photo(&h.shared, "c.jpg", "2024-05-02T15:01:20Z", "c", 40);
    let drift = h.photo(&h.shared, "drift.jpg", "2024-05-02T15:01:55Z", "drift", 25);
    let d = h.photo(&h.shared, "late.jpg", "2024-05-02T16:00:00Z", "d", 12);
    let archived = h.photo(&h.shared, "archive.jpg", time, "same", 90);
    h.db.patch_asset(
        &archived.id,
        &h.owner,
        AssetPatch {
            is_archived: Some(true),
            is_favorite: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    // a, b, c all match anchor a (>= 0.975); drift matches c but NOT anchor a (~0.94),
    // proving anchor-bounded clustering avoids single-linkage snowball chaining.
    for (asset, vector) in [
        (&a, [1.0, 0.0]),
        (&b, [0.99, 0.14]),
        (&c, [0.985, 0.17]),
        (&drift, [0.94, 0.34]),
        (&d, [0.985, 0.17]),
    ] {
        h.db.store_vision_result(
            &asset.id,
            "siglip2",
            &vector,
            "",
            None,
            None,
            false,
            &[],
            &[],
        )
        .unwrap();
    }
    let v = h.get("/library/duplicates").await;
    assert_eq!(v["total_groups"], 2, "{v}");
    assert_eq!(v["total_reclaimable_bytes"], 90);
    let exact = &v["groups"][0];
    assert_eq!(exact["kind"], "exact");
    assert_eq!(exact["recommended_keep_id"], copy.id);
    assert_eq!(exact["items"].as_array().unwrap().len(), 2);
    assert_eq!(exact["items"][1]["id"], jpeg.id);
    assert_eq!(exact["items"][1]["stack_count"], 2);
    let near = &v["groups"][1];
    assert_eq!(near["kind"], "similar");
    assert_eq!(near["recommended_keep_id"], b.id);
    assert_eq!(near["items"].as_array().unwrap().len(), 3);
    assert_eq!(
        h.get("/library/duplicates?mode=similar").await["groups"][0]["id"],
        near["id"]
    );
    let limited = h.get("/library/duplicates?limit=1").await;
    assert_eq!(limited["groups"].as_array().unwrap().len(), 1);
    assert_eq!(limited["total_reclaimable_bytes"], 90);
    assert_eq!(
        h.get("/library/duplicates?mode=exact").await["total_groups"],
        1
    );
    assert_eq!(
        h.get("/library/duplicates?window_secs=30&mode=similar")
            .await["total_groups"],
        0
    );
}

#[tokio::test]
async fn album_privacy_scope_and_partial_stack_order() {
    let h = Library::new();
    let photo = |path, time| h.photo(&h.private, path, time, "", 10);
    let a = photo("a.jpg", "2021-01-01T01:00:00Z");
    let raw = photo("a.dng", "2021-01-01T01:00:00Z");
    let b = photo("b.jpg", "2022-01-01T01:00:00Z");
    let c = photo("c.jpg", "2023-01-01T01:00:00Z");
    let album =
        h.db.create_album(
            "Private",
            "",
            Some(h.private.clone()),
            &h.owner,
            &[a.id.clone(), raw.id.clone(), b.id.clone(), c.id.clone()],
        )
        .unwrap();
    h.db.create_album("Legacy", "", None, &h.owner, std::slice::from_ref(&a.id))
        .unwrap();
    let path = format!("/albums/{}", album.id);
    assert_eq!(h.get("/albums").await, json!([]));
    let link =
        h.db.create_shared_link("Share", Some(album.id.clone()), None, false, None, &h.owner)
            .unwrap();
    assert_eq!(h.get("/share-links").await, json!([]));
    let public = h
        .call(
            "GET",
            &format!("/public/share/{}", link.token),
            "",
            Value::Null,
            StatusCode::OK,
        )
        .await;
    assert_eq!(public["assets"].as_array().unwrap().len(), 3);
    let body = json!({"asset_ids":[raw.id,a.id]});
    for (method, suffix, body) in [
        ("GET", "", Value::Null),
        ("GET", "/assets", Value::Null),
        ("PATCH", "", json!({"title":"x"})),
        ("DELETE", "", Value::Null),
        ("POST", "/assets", body.clone()),
        ("DELETE", "/assets", body.clone()),
        ("POST", "/assets/remove", body.clone()),
        ("PUT", "/order", body.clone()),
    ] {
        h.call(
            method,
            &format!("{path}{suffix}"),
            &h.member_key,
            body,
            StatusCode::FORBIDDEN,
        )
        .await;
    }
    let order = format!("{path}/order");
    h.call(
        "PUT",
        &order,
        &h.read_key,
        body.clone(),
        StatusCode::FORBIDDEN,
    )
    .await;
    let updated = h
        .call("PUT", &order, &h.owner_key, body, StatusCode::OK)
        .await;
    assert_eq!(updated["sort_order"], "custom");
    let items = h
        .call(
            "GET",
            &format!("{path}/assets"),
            &h.owner_key,
            Value::Null,
            StatusCode::OK,
        )
        .await;
    assert_eq!(
        items
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [a.id, c.id, b.id]
    );
    assert_eq!(h.db.get_album(&album.id).unwrap().sort_order, "custom");
}

#[test]
fn identical_scan_keeps_cached_snapshots_with_virtual_copies() {
    let db = MoraDb::open_in_memory().unwrap();
    let owner = db.create_user("o@test", "Owner").unwrap();
    let dir = std::env::temp_dir().join(format!("mora-scan-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join("Trip")).unwrap();
    for name in ["one.jpg", "two.jpg"] {
        std::fs::write(dir.join("Trip").join(name), b"identical bytes").unwrap();
    }
    let vault = db
        .create_vault(
            "Library",
            VaultKind::Personal,
            &owner.id,
            Some(dir.to_string_lossy().into_owned()),
            false,
        )
        .unwrap();
    let scan = || scan_vault_directory(&db, &vault.id, &owner.id).unwrap();
    assert_eq!(scan().added, 2);
    let covers = db.search_covers().unwrap();
    assert_eq!(covers[0].sha256, covers[1].sha256);
    db.create_virtual_copy(&covers[0].id, "v", json!([]), 1, &owner.id)
        .unwrap();
    let before = db.search_covers().unwrap();
    let map = db.search_stack_map().unwrap();
    let report = scan();
    assert_eq!((report.added, report.updated, report.unchanged), (0, 0, 2));
    db.sync_folder_albums(&owner.id).unwrap();
    assert!(Arc::ptr_eq(&before, &db.search_covers().unwrap()));
    assert!(Arc::ptr_eq(&map, &db.search_stack_map().unwrap()));
    std::fs::remove_dir_all(dir).unwrap();
}
