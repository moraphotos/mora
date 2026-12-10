//! Uploads (dedup, no overwrite), personal-vault isolation, share-link download rules,
//! streamed ZIP downloads and album/asset metadata endpoints over the real router.

use std::path::{Path, PathBuf};

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::http::{HeaderMap, Request, StatusCode, header};
use mora_core::MoraDb;
use serde_json::{Value, json};
use tower::ServiceExt;

struct Harness {
    app: Router,
    dir: PathBuf,
}

impl Harness {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("mora-batch4-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let app = mora_server::build_router(
            MoraDb::open_in_memory().unwrap(),
            mora_server::ServerConfig {
                cache_dir: dir.join("cache"),
                data_dir: dir.clone(),
                local_base: "http://127.0.0.1:0".into(),
                ..Default::default()
            },
        );
        Self { app, dir }
    }

    async fn send(&self, req: Request<Body>) -> (StatusCode, HeaderMap, Bytes) {
        let resp = self.app.clone().oneshot(req).await.unwrap();
        let (status, headers) = (resp.status(), resp.headers().clone());
        (
            status,
            headers,
            to_bytes(resp.into_body(), 64 << 20).await.unwrap(),
        )
    }

    async fn raw(
        &self,
        method: &str,
        path: &str,
        cookie: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, HeaderMap, Bytes) {
        let mut req = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"));
        if let Some(c) = cookie {
            req = req.header(header::COOKIE, c);
        }
        let req = match body {
            Some(b) => req
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(b.to_string())),
            None => req.body(Body::empty()),
        };
        self.send(req.unwrap()).await
    }

    async fn json(
        &self,
        method: &str,
        path: &str,
        cookie: Option<&str>,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let (s, _, b) = self.raw(method, path, cookie, body).await;
        (s, serde_json::from_slice(&b).unwrap_or(Value::Null))
    }

    async fn ok(&self, method: &str, path: &str, cookie: &str, body: Option<Value>) -> Value {
        let (s, v) = self.json(method, path, Some(cookie), body).await;
        assert_eq!(s, StatusCode::OK, "{method} {path}: {v}");
        v
    }

    async fn upload(&self, cookie: &str, vault: &str, files: &[(&str, &[u8])]) -> Vec<Value> {
        let boundary = "mora-test-boundary";
        let mut body = Vec::new();
        for (name, data) in files {
            body.extend(format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
            ).as_bytes());
            body.extend_from_slice(data);
            body.extend_from_slice(b"\r\n");
        }
        body.extend(format!("--{boundary}--\r\n").as_bytes());
        let req = Request::builder()
            .method("POST")
            .uri(format!("/api/v1/vaults/{vault}/upload"))
            .header(header::COOKIE, cookie)
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(Body::from(body))
            .unwrap();
        let (s, _, b) = self.send(req).await;
        let v: Value = serde_json::from_slice(&b).unwrap_or(Value::Null);
        assert_eq!(s, StatusCode::OK, "upload: {v}");
        v.as_array().unwrap().clone()
    }

    /// First-run owner; returns the session cookie.
    async fn setup_owner(&self) -> String {
        let (s, h, _) = self
            .raw(
                "POST",
                "/auth/setup",
                None,
                Some(json!({ "username": "ana", "password": "correct horse" })),
            )
            .await;
        assert_eq!(s, StatusCode::OK);
        cookie(&h)
    }

    async fn invite_member(&self, owner: &str, name: &str) -> String {
        let inv = self
            .ok(
                "POST",
                "/auth/invite",
                owner,
                Some(json!({ "role": "editor" })),
            )
            .await;
        let (s, h, _) = self
            .raw(
                "POST",
                "/auth/accept-invite",
                None,
                Some(json!({ "token": inv["token"], "display_name": name, "password": "battery staple" })),
            )
            .await;
        assert_eq!(s, StatusCode::OK);
        cookie(&h)
    }

    async fn vault(&self, owner: &str, name: &str, kind: &str) -> (String, PathBuf) {
        let root = self.dir.join(name.replace(' ', "_"));
        std::fs::create_dir_all(&root).unwrap();
        let v = self
            .ok(
                "POST",
                "/vaults",
                owner,
                Some(json!({ "name": name, "kind": kind, "root_path": root })),
            )
            .await;
        (v["id"].as_str().unwrap().to_string(), root)
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn cookie(h: &HeaderMap) -> String {
    h[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

fn jpeg(seed: u8) -> Vec<u8> {
    let img = image::RgbImage::from_fn(64, 48, |x, y| {
        image::Rgb([seed, (x * 3) as u8, (y * 5) as u8])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut out, image::ImageFormat::Jpeg)
        .unwrap();
    out.into_inner()
}

fn ids(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|a| {
            a["id"]
                .as_str()
                .or(a["asset"]["id"].as_str())
                .unwrap()
                .to_string()
        })
        .collect()
}

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

/// Read a ZIP via its central directory, checking local headers, CRCs and descriptors.
fn unzip(b: &[u8]) -> Vec<(String, Vec<u8>)> {
    let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as usize;
    let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as usize;
    let eocd = (0..=b.len() - 22)
        .rev()
        .find(|&i| b[i..i + 4] == [0x50, 0x4b, 0x05, 0x06])
        .expect("end of central directory");
    let mut p = u32_at(eocd + 16);
    let mut out = Vec::new();
    for _ in 0..u16_at(eocd + 10) {
        assert_eq!(b[p..p + 4], [0x50, 0x4b, 0x01, 0x02]);
        assert_eq!(u16_at(p + 8) & 0x0800, 0x0800, "UTF-8 flag");
        assert_eq!(u16_at(p + 10), 0, "stored");
        let (crc, size, n) = (u32_at(p + 16) as u32, u32_at(p + 20), u16_at(p + 28));
        let off = u32_at(p + 42);
        let name = String::from_utf8(b[p + 46..p + 46 + n].to_vec()).unwrap();
        assert_eq!(b[off..off + 4], [0x50, 0x4b, 0x03, 0x04]);
        let start = off + 30 + u16_at(off + 26) + u16_at(off + 28);
        let data = b[start..start + size].to_vec();
        assert_eq!(crc32fast::hash(&data), crc, "{name} crc");
        assert_eq!(b[start + size..start + size + 4], [0x50, 0x4b, 0x07, 0x08]);
        out.push((name, data));
        p += 46 + n + u16_at(p + 30) + u16_at(p + 32);
    }
    out.sort();
    out
}

fn read(p: &Path) -> Vec<u8> {
    std::fs::read(p).unwrap()
}

#[tokio::test]
async fn uploads_dedupe_by_bytes_and_never_overwrite_existing_files() {
    let h = Harness::new();
    let owner = h.setup_owner().await;
    let (vault, root) = h.vault(&owner, "Home", "shared").await;
    // Archive layout: `Albums/` present, so `Uploads/` must still be scanned.
    std::fs::create_dir_all(root.join("Albums/2024NZ")).unwrap();
    std::fs::write(root.join("Albums/2024NZ/L1.JPG"), jpeg(9)).unwrap();

    let (a, b) = (jpeg(1), jpeg(2));
    let first = h.upload(&owner, &vault, &[("IMG_0001.JPG", &a)]).await;
    assert_eq!(first[0]["rel_path"], "Uploads/IMG_0001.JPG");
    let sha = {
        use sha2::Digest;
        format!("{:x}", sha2::Sha256::digest(&a))
    };
    assert_eq!(first[0]["sha256"], json!(sha));

    // Same bytes (any name, twice in one request) -> the existing asset, no new file.
    let again = h
        .upload(&owner, &vault, &[("copy.jpg", &a), ("copy-2.jpg", &a)])
        .await;
    assert_eq!(ids(&json!(again)), [id(&first[0]), id(&first[0])]);
    assert!(!root.join("Uploads/copy.jpg").exists());

    // Same name, different bytes -> renamed; the original file is untouched.
    let other = h.upload(&owner, &vault, &[("IMG_0001.JPG", &b)]).await;
    assert_eq!(other[0]["rel_path"], "Uploads/IMG_0001 (2).JPG");
    assert_ne!(id(&other[0]), id(&first[0]));
    assert_eq!(read(&root.join("Uploads/IMG_0001.JPG")), a);
    assert_eq!(read(&root.join("Uploads/IMG_0001 (2).JPG")), b);
    let leftovers: Vec<_> = std::fs::read_dir(root.join("Uploads"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
        .collect();
    assert!(leftovers.is_empty());

    let scan = h
        .ok("POST", &format!("/vaults/{vault}/scan"), &owner, None)
        .await;
    assert_eq!(scan["scanned"], 3, "{scan}");
    let assets = h
        .ok("GET", &format!("/vaults/{vault}/assets"), &owner, None)
        .await;
    let mut rels: Vec<&str> = assets
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["rel_path"].as_str().unwrap())
        .collect();
    rels.sort();
    assert_eq!(
        rels,
        [
            "Albums/2024NZ/L1.JPG",
            "Uploads/IMG_0001 (2).JPG",
            "Uploads/IMG_0001.JPG"
        ]
    );
    // An unchanged rescan keeps the real content hash.
    let kept = h
        .ok("GET", &format!("/assets/{}", id(&first[0])), &owner, None)
        .await;
    assert_eq!(kept["sha256"], json!(sha));
}

#[tokio::test]
async fn personal_vaults_are_invisible_to_other_members() {
    let h = Harness::new();
    let ana = h.setup_owner().await;
    let (shared, _) = h.vault(&ana, "Home", "shared").await;
    let (private, _) = h.vault(&ana, "Ana only", "personal").await;
    let ben = h.invite_member(&ana, "Ben").await;

    let s = id(&h.upload(&ana, &shared, &[("beach.jpg", &jpeg(3))]).await[0]);
    let p = id(&h.upload(&ana, &private, &[("diary.jpg", &jpeg(4))]).await[0]);
    for a in [&s, &p] {
        h.ok(
            "PATCH",
            &format!("/assets/{a}"),
            &ana,
            Some(json!({ "latitude": 35.0, "longitude": 135.7 })),
        )
        .await;
    }

    let names = |v: &Value| -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|x| x["name"].as_str().unwrap().to_string())
            .collect()
    };
    let ben_vaults = names(&h.ok("GET", "/vaults", &ben, None).await);
    assert!(ben_vaults.contains(&"Home".to_string()), "{ben_vaults:?}");
    assert!(!ben_vaults.contains(&"Ana only".to_string()));
    assert!(names(&h.ok("GET", "/vaults", &ana, None).await).contains(&"Ana only".to_string()));

    for path in [
        format!("/assets/{p}"),
        format!("/assets/{p}/thumb"),
        format!("/assets/{p}/original"),
        format!("/assets/{p}/stream"),
        format!("/assets/{p}/albums"),
        format!("/vaults/{private}/assets"),
        format!("/vaults/{private}/timeline"),
        format!("/timeline?vault_id={private}"),
    ] {
        let (st, v) = h.json("GET", &path, Some(&ben), None).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{path}: {v}");
    }
    assert_eq!(
        h.ok("GET", &format!("/assets/{s}"), &ben, None).await["id"],
        json!(s)
    );
    let (st, _, _) = h
        .raw("GET", &format!("/assets/{s}/thumb"), Some(&ben), None)
        .await;
    assert_eq!(st, StatusCode::OK);

    for path in ["/timeline", "/map/points", "/search?q="] {
        let seen = ids(&h.ok("GET", path, &ben, None).await);
        assert!(
            seen.contains(&s) && !seen.contains(&p),
            "ben {path}: {seen:?}"
        );
        let seen = ids(&h.ok("GET", path, &ana, None).await);
        assert!(
            seen.contains(&s) && seen.contains(&p),
            "ana {path}: {seen:?}"
        );
    }
    // ZIP of explicit ids leaves out what Ben cannot read.
    let (st, _, zip) = h
        .raw(
            "POST",
            "/download/zip",
            Some(&ben),
            Some(json!({ "asset_ids": [s, p] })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        unzip(&zip).into_iter().map(|(n, _)| n).collect::<Vec<_>>(),
        ["beach.jpg"]
    );
}

#[tokio::test]
async fn share_links_gate_downloads_and_zips_stream_exact_bytes() {
    let h = Harness::new();
    let owner = h.setup_owner().await;
    let (vault, root) = h.vault(&owner, "Home", "shared").await;
    std::fs::create_dir_all(root.join("Albums/Kyoto")).unwrap();
    let (a, c) = (jpeg(5), jpeg(6));
    std::fs::write(root.join("Albums/Kyoto/IMG.JPG"), &c).unwrap();
    h.ok("POST", &format!("/vaults/{vault}/scan"), &owner, None)
        .await;
    let scanned = h
        .ok("GET", &format!("/vaults/{vault}/assets"), &owner, None)
        .await;
    let kyoto = id(&scanned[0]);
    let up = id(&h.upload(&owner, &vault, &[("IMG.JPG", &a)]).await[0]);

    let album = h
        .ok(
            "POST",
            "/albums",
            &owner,
            Some(json!({ "title": "Kyoto 京都", "asset_ids": [up, kyoto] })),
        )
        .await;
    let album_id = id(&album);
    let share = |allow: bool| json!({ "title": "Kyoto 京都", "album_id": album_id, "allow_download": allow });
    let view_only = h
        .ok("POST", "/share-links", &owner, Some(share(false)))
        .await;
    let t = view_only["token"].as_str().unwrap();

    // Anonymous visitor with a view-only link.
    let (st, _, _) = h
        .raw("GET", &format!("/assets/{up}/thumb?share={t}"), None, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    // Still photos on `/stream` would expose full original bytes, so view-only links block it too.
    for path in [
        format!("/assets/{up}/stream?share={t}"),
        format!("/assets/{up}/original?share={t}"),
        format!("/share/{t}/download.zip"),
    ] {
        let (st, v) = h.json("GET", &path, None, None).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{path}");
        assert!(
            v["error"]
                .as_str()
                .unwrap()
                .contains("downloads are disabled for this share link"),
            "{v}"
        );
    }
    // A household member is not limited by the link.
    let (st, _, body) = h
        .raw(
            "GET",
            &format!("/assets/{up}/original?share={t}"),
            Some(&owner),
            None,
        )
        .await;
    assert_eq!((st, body.to_vec()), (StatusCode::OK, a.clone()));

    let open = h
        .ok("POST", "/share-links", &owner, Some(share(true)))
        .await;
    let t2 = open["token"].as_str().unwrap();
    let (st, _, body) = h
        .raw(
            "GET",
            &format!("/assets/{up}/original?share={t2}"),
            None,
            None,
        )
        .await;
    assert_eq!((st, body.to_vec()), (StatusCode::OK, a.clone()));
    let (st, hd, zip) = h
        .raw("GET", &format!("/share/{t2}/download.zip"), None, None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(hd[header::CONTENT_TYPE], "application/zip");
    // Both files are named IMG.JPG; whichever comes second in album order gets " (2)".
    let (names, mut datas): (Vec<String>, Vec<Vec<u8>>) = unzip(&zip).into_iter().unzip();
    assert_eq!(names, ["IMG (2).JPG", "IMG.JPG"]);
    datas.sort();
    let mut want = vec![a.clone(), c.clone()];
    want.sort();
    assert_eq!(datas, want);

    // Logged-in ZIP of an album, named after it.
    let (st, hd, zip) = h
        .raw(
            "POST",
            "/download/zip",
            Some(&owner),
            Some(json!({ "album_id": album_id })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let cd = hd[header::CONTENT_DISPOSITION].to_str().unwrap();
    assert!(
        cd.contains("filename*=UTF-8''Kyoto%20%E4%BA%AC%E9%83%BD.zip"),
        "{cd}"
    );
    assert_eq!(unzip(&zip).len(), 2);
    let (st, _, _) = h
        .raw(
            "POST",
            "/download/zip",
            None,
            Some(json!({ "album_id": album_id })),
        )
        .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn album_and_asset_metadata_endpoints() {
    let h = Harness::new();
    let owner = h.setup_owner().await;
    let (vault, _) = h.vault(&owner, "Home", "shared").await;
    let up = h
        .upload(&owner, &vault, &[("a.jpg", &jpeg(7)), ("b.jpg", &jpeg(8))])
        .await;
    let (a, b) = (id(&up[0]), id(&up[1]));
    let album = h
        .ok(
            "POST",
            "/albums",
            &owner,
            Some(json!({ "title": "Draft", "asset_ids": [a, b] })),
        )
        .await;
    let album_id = id(&album);
    assert_eq!(album["sort_order"], "newest");

    let patched = h
        .ok(
            "PATCH",
            &format!("/albums/{album_id}"),
            &owner,
            Some(json!({ "title": "Final", "description": "Best of", "cover_asset_id": b, "sort_order": "custom" })),
        )
        .await;
    assert_eq!(
        (
            &patched["title"],
            &patched["description"],
            &patched["cover_asset_id"],
            &patched["sort_order"]
        ),
        (
            &json!("Final"),
            &json!("Best of"),
            &json!(b),
            &json!("custom")
        )
    );
    let order = ids(&h
        .ok("GET", &format!("/albums/{album_id}/assets"), &owner, None)
        .await);
    assert_eq!(order, [a.clone(), b.clone()]);
    let (st, _) = h
        .json(
            "PATCH",
            &format!("/albums/{album_id}"),
            Some(&owner),
            Some(json!({ "sort_order": "random" })),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let chips = h
        .ok("GET", &format!("/assets/{a}/albums"), &owner, None)
        .await;
    assert_eq!(ids(&chips), std::slice::from_ref(&album_id));

    // Capture time: set, shift by 90 minutes, then location for the selection.
    let t = h
        .ok(
            "PATCH",
            &format!("/assets/{a}"),
            &owner,
            Some(json!({ "taken_at": "2021-05-01T10:00:00Z" })),
        )
        .await;
    assert_eq!(t["taken_at"], "2021-05-01T10:00:00Z");
    let r = h
        .ok(
            "POST",
            "/assets/batch",
            &owner,
            Some(json!({ "action": "shift_time_minutes", "asset_ids": [a], "minutes": 90 })),
        )
        .await;
    assert_eq!(r["affected"], 1);
    let r = h
        .ok(
            "POST",
            "/assets/batch",
            &owner,
            Some(json!({ "action": "set_location", "asset_ids": [a, b], "latitude": 35.0, "longitude": 135.75 })),
        )
        .await;
    assert_eq!(r["affected"], 2);
    let got = h.ok("GET", &format!("/assets/{a}"), &owner, None).await;
    assert_eq!(got["taken_at"], "2021-05-01T11:30:00Z");
    assert_eq!(
        (got["latitude"].as_f64(), got["longitude"].as_f64()),
        (Some(35.0), Some(135.75))
    );
    let cleared = h
        .ok(
            "PATCH",
            &format!("/assets/{a}"),
            &owner,
            Some(json!({ "taken_at": null })),
        )
        .await;
    assert!(cleared["taken_at"].is_null());

    let removed = h
        .ok(
            "POST",
            &format!("/albums/{album_id}/assets/remove"),
            &owner,
            Some(json!({ "asset_ids": [a, b] })),
        )
        .await;
    assert_eq!(removed["removed"], 2);
    assert_eq!(
        h.ok("GET", &format!("/albums/{album_id}"), &owner, None)
            .await["asset_count"],
        0
    );
}
