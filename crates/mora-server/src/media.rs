use std::fs::File;
use std::io::{BufReader, Cursor, Read};
use std::path::{Path, PathBuf};
use std::time::Instant;

use chrono::{DateTime, NaiveDateTime, Utc};
use image::ImageFormat;
use mora_core::{Asset, AssetDetection, ComputeNode, MoraDb, MoraError, Result};
use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

const IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "heic", "heif", "arw", "dng", "cr2", "cr3", "nef", "raf",
];
const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mov", "m4v", "webm"];

#[derive(Debug, Serialize)]
pub struct ScanReport {
    pub vault_id: String,
    pub root_path: String,
    pub scanned: usize,
    pub added: usize,
    pub updated: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderOutcome {
    pub bytes: Vec<u8>,
    pub content_type: String,
    pub compute_node: String,
    pub compute_device: String,
    pub elapsed_ms: String,
    pub cache_status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheMeta {
    compute_node: String,
    compute_device: String,
    elapsed_ms: String,
}

pub fn guess_mime_and_kind(path: &Path) -> (&'static str, &'static str) {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => ("image/jpeg", "image"),
        Some("png") => ("image/png", "image"),
        Some("webp") => ("image/webp", "image"),
        Some("heic" | "heif") => ("image/heic", "image"),
        Some("arw") => ("image/x-sony-arw", "image"),
        Some("dng") => ("image/x-adobe-dng", "image"),
        Some("cr2" | "cr3") => ("image/x-canon-cr2", "image"),
        Some("nef") => ("image/x-nikon-nef", "image"),
        Some("raf") => ("image/x-fuji-raf", "image"),
        Some("mp4") => ("video/mp4", "video"),
        Some("mov") => ("video/quicktime", "video"),
        Some("m4v") => ("video/x-m4v", "video"),
        Some("webm") => ("video/webm", "video"),
        _ => ("application/octet-stream", "image"),
    }
}

pub fn resolve_asset_file_path(db: &MoraDb, asset: &Asset) -> Result<PathBuf> {
    let vault = db.get_vault(&asset.vault_id)?;
    let root = vault
        .root_path
        .ok_or_else(|| MoraError::BadRequest("vault has no root_path configured".to_string()))?;
    let root_path = PathBuf::from(&root);
    let candidate = root_path.join(&asset.rel_path);
    if !candidate.exists() {
        return Err(MoraError::NotFound(format!(
            "source file missing: {}",
            candidate.display()
        )));
    }
    Ok(candidate)
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn parse_gps_coord(exif: &exif::Exif, tag: exif::Tag, ref_tag: exif::Tag) -> Option<f64> {
    let field = exif.get_field(tag, exif::In::PRIMARY)?;
    let exif::Value::Rational(rationals) = &field.value else {
        return None;
    };
    if rationals.len() < 3 {
        return None;
    }
    let deg = rationals[0].to_f64();
    let min = rationals[1].to_f64();
    let sec = rationals[2].to_f64();
    if !deg.is_finite() || !min.is_finite() || !sec.is_finite() {
        return None;
    }
    let mut val = deg + min / 60.0 + sec / 3600.0;
    if let Some(rf) = exif.get_field(ref_tag, exif::In::PRIMARY) {
        let s = rf.display_value().to_string();
        if s.contains('S') || s.contains('W') {
            val = -val;
        }
    }
    if val.abs() < 0.0001 {
        return None;
    }
    Some((val * 1_000_000.0).round() / 1_000_000.0)
}

pub struct ExtractedMetadata {
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub taken_at: Option<DateTime<Utc>>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub exif: Value,
}

pub fn extract_exif_metadata(path: &Path) -> ExtractedMetadata {
    let empty = ExtractedMetadata {
        camera_make: None,
        camera_model: None,
        taken_at: None,
        latitude: None,
        longitude: None,
        exif: json!({}),
    };
    let Ok(file) = File::open(path) else {
        return empty;
    };
    let mut bufreader = BufReader::new(file);
    let Ok(exif) = exif::Reader::new().read_from_container(&mut bufreader) else {
        return empty;
    };

    let field_str = |tag: exif::Tag| -> Option<String> {
        exif.get_field(tag, exif::In::PRIMARY)
            .map(|f| f.display_value().with_unit(&exif).to_string())
            .map(|s| s.trim_matches('"').trim().to_string())
            .filter(|s| !s.is_empty())
    };

    let make = field_str(exif::Tag::Make);
    let model = field_str(exif::Tag::Model);
    let lens = field_str(exif::Tag::LensModel);
    let focal = field_str(exif::Tag::FocalLength);
    let f_number = field_str(exif::Tag::FNumber);
    let exposure = field_str(exif::Tag::ExposureTime);
    let iso = field_str(exif::Tag::PhotographicSensitivity);
    let dt_raw = field_str(exif::Tag::DateTimeOriginal).or_else(|| field_str(exif::Tag::DateTime));

    let taken_at = dt_raw.as_deref().and_then(|s| {
        NaiveDateTime::parse_from_str(s, "%Y:%m:%d %H:%M:%S")
            .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S"))
            .ok()
            .map(|ndt| DateTime::<Utc>::from_naive_utc_and_offset(ndt, Utc))
    });

    let latitude = parse_gps_coord(&exif, exif::Tag::GPSLatitude, exif::Tag::GPSLatitudeRef);
    let longitude = parse_gps_coord(&exif, exif::Tag::GPSLongitude, exif::Tag::GPSLongitudeRef);

    ExtractedMetadata {
        camera_make: make,
        camera_model: model,
        taken_at,
        latitude,
        longitude,
        exif: json!({
            "lens": lens,
            "focal_length": focal,
            "aperture": f_number,
            "shutter": exposure,
            "iso": iso,
            "date_original": dt_raw,
        }),
    }
}

pub fn scan_vault_directory(
    db: &MoraDb,
    vault_id: &str,
    actor_user_id: &str,
) -> Result<ScanReport> {
    let vault = db.get_vault(vault_id)?;
    let root_str = vault
        .root_path
        .ok_or_else(|| MoraError::BadRequest("vault has no root_path to scan".to_string()))?;
    let root = PathBuf::from(&root_str);
    if !root.exists() {
        return Err(MoraError::NotFound(format!(
            "vault root path does not exist: {root_str}"
        )));
    }

    let mut scanned = 0usize;
    let mut added = 0usize;
    let mut updated = 0usize;

    for entry in WalkDir::new(&root).into_iter().filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with('.') {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if !IMAGE_EXTENSIONS.contains(&ext.as_str()) && !VIDEO_EXTENSIONS.contains(&ext.as_str()) {
            continue;
        }

        let rel = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");

        let (mime, media_type) = guess_mime_and_kind(path);
        let hash = sha256_file(path).ok();
        let dims = if media_type == "image" {
            image::image_dimensions(path).ok()
        } else {
            None
        };
        let meta = if media_type == "image" {
            extract_exif_metadata(path)
        } else {
            ExtractedMetadata {
                camera_make: None,
                camera_model: None,
                taken_at: None,
                latitude: None,
                longitude: None,
                exif: json!({}),
            }
        };

        let (_asset, inserted) = db.upsert_scanned_asset(
            vault_id,
            actor_user_id,
            &rel,
            mime,
            media_type,
            hash,
            dims.map(|(w, _)| w as i64),
            dims.map(|(_, h)| h as i64),
            meta.camera_make,
            meta.camera_model,
            meta.exif,
            meta.latitude,
            meta.longitude,
            meta.taken_at,
        )?;
        scanned += 1;
        if inserted {
            added += 1;
        } else {
            updated += 1;
        }
    }

    Ok(ScanReport {
        vault_id: vault_id.to_string(),
        root_path: root_str,
        scanned,
        added,
        updated,
    })
}

fn cache_paths(cache_dir: &Path, subdir: &str, key: &str, ext: &str) -> (PathBuf, PathBuf) {
    let dir = cache_dir.join(subdir);
    (
        dir.join(format!("{key}.{ext}")),
        dir.join(format!("{key}.meta.json")),
    )
}

fn read_cached(img_path: &Path, meta_path: &Path, content_type: &str) -> Option<RenderOutcome> {
    let bytes = std::fs::read(img_path).ok()?;
    let meta: CacheMeta = std::fs::read_to_string(meta_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(CacheMeta {
            compute_node: "cache".into(),
            compute_device: "disk-cache".into(),
            elapsed_ms: "0.0".into(),
        });
    Some(RenderOutcome {
        bytes,
        content_type: content_type.into(),
        compute_node: meta.compute_node,
        compute_device: meta.compute_device,
        elapsed_ms: meta.elapsed_ms,
        cache_status: "HIT".into(),
    })
}

fn write_cached(img_path: &Path, meta_path: &Path, outcome: &RenderOutcome) {
    if let Some(parent) = img_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(img_path, &outcome.bytes);
    let meta = CacheMeta {
        compute_node: outcome.compute_node.clone(),
        compute_device: outcome.compute_device.clone(),
        elapsed_ms: outcome.elapsed_ms.clone(),
    };
    if let Ok(json_str) = serde_json::to_string(&meta) {
        let _ = std::fs::write(meta_path, json_str);
    }
}

fn header_str(resp: &reqwest::Response, name: &str, fallback: &str) -> String {
    resp.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or(fallback)
        .to_string()
}

pub async fn get_or_render_thumbnail(
    db: &MoraDb,
    http: &reqwest::Client,
    cache_dir: &Path,
    asset: &Asset,
    max_edge: u32,
    force: bool,
) -> Result<RenderOutcome> {
    let key = format!("{}_{}", asset.id, max_edge);
    let (img_cache, meta_cache) = cache_paths(cache_dir, "thumbs", &key, "webp");
    if !force && let Some(hit) = read_cached(&img_cache, &meta_cache, "image/webp") {
        return Ok(hit);
    }

    let source_path = resolve_asset_file_path(db, asset)?;
    let filename = source_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("photo.jpg")
        .to_string();
    let raw_bytes = tokio::fs::read(&source_path)
        .await
        .map_err(|e| MoraError::BadRequest(format!("cannot read source file: {e}")))?;

    let nodes: Vec<ComputeNode> = db
        .list_compute_nodes()?
        .into_iter()
        .filter(|n| n.enabled)
        .collect();

    for node in &nodes {
        let url = format!(
            "{}/v1/media/thumbnail?max_edge={}&quality=82",
            node.endpoint_url, max_edge
        );
        let part = Part::bytes(raw_bytes.clone()).file_name(filename.clone());
        let form = Form::new().part("file", part);
        match http.post(&url).multipart(form).send().await {
            Ok(resp) if resp.status().is_success() => {
                let compute_node = header_str(&resp, "x-mora-compute-node", &node.name);
                let compute_device = header_str(&resp, "x-mora-compute-device", "GPU");
                let elapsed_ms = header_str(&resp, "x-mora-elapsed-ms", "0");
                if let Ok(bytes) = resp.bytes().await {
                    let outcome = RenderOutcome {
                        bytes: bytes.to_vec(),
                        content_type: "image/webp".into(),
                        compute_node,
                        compute_device,
                        elapsed_ms,
                        cache_status: "MISS".into(),
                    };
                    write_cached(&img_cache, &meta_cache, &outcome);
                    return Ok(outcome);
                }
            }
            Ok(resp) => {
                tracing::warn!(
                    "GPU node {} returned HTTP {} for thumbnail, trying fallback",
                    node.endpoint_url,
                    resp.status()
                );
            }
            Err(err) => {
                tracing::warn!(
                    "GPU node {} unreachable ({err}), trying fallback",
                    node.endpoint_url
                );
            }
        }
    }

    let t0 = Instant::now();
    let bytes_clone = raw_bytes;
    let encoded = tokio::task::spawn_blocking(move || -> std::result::Result<Vec<u8>, String> {
        let img = image::load_from_memory(&bytes_clone).map_err(|e| e.to_string())?;
        let resized = img.thumbnail(max_edge, max_edge);
        let mut out = Cursor::new(Vec::new());
        resized
            .write_to(&mut out, ImageFormat::WebP)
            .map_err(|e| e.to_string())?;
        Ok(out.into_inner())
    })
    .await
    .map_err(|e| MoraError::BadRequest(format!("cpu fallback join error: {e}")))?
    .map_err(|e| MoraError::BadRequest(format!("cpu fallback encode error: {e}")))?;

    let outcome = RenderOutcome {
        bytes: encoded,
        content_type: "image/webp".into(),
        compute_node: "local".into(),
        compute_device: "Local CPU (Rust Fallback)".into(),
        elapsed_ms: format!("{:.1}", t0.elapsed().as_secs_f64() * 1000.0),
        cache_status: "MISS".into(),
    };
    write_cached(&img_cache, &meta_cache, &outcome);
    Ok(outcome)
}

/// Crop a square 256x256 avatar around a face or pet detection bounding box.
pub async fn get_or_render_detection_crop(
    db: &MoraDb,
    http: &reqwest::Client,
    cache_dir: &Path,
    det: &AssetDetection,
) -> Result<Vec<u8>> {
    let (img_cache, _meta) = cache_paths(cache_dir, "crops", &det.id, "webp");
    if let Ok(bytes) = std::fs::read(&img_cache) {
        return Ok(bytes);
    }

    let asset = db.get_asset(&det.asset_id)?;
    // Use 1080px GPU thumbnail as fast EXIF-oriented source for face/pet crop
    let proxy = get_or_render_thumbnail(db, http, cache_dir, &asset, 1080, false).await?;
    let bbox = det.bbox;
    let proxy_bytes = proxy.bytes;

    let cropped = tokio::task::spawn_blocking(move || -> std::result::Result<Vec<u8>, String> {
        let img = image::load_from_memory(&proxy_bytes).map_err(|e| e.to_string())?;
        let (w, h) = (img.width() as f64, img.height() as f64);
        let x1 = bbox[0] * w;
        let y1 = bbox[1] * h;
        let x2 = bbox[2] * w;
        let y2 = bbox[3] * h;
        let bw = (x2 - x1).max(16.0);
        let bh = (y2 - y1).max(16.0);
        let side = bw.max(bh) * 1.45;
        let cx = (x1 + x2) / 2.0;
        let cy = (y1 + y2) / 2.0;

        let crop_x = (cx - side / 2.0).clamp(0.0, (w - 1.0).max(0.0)) as u32;
        let crop_y = (cy - side / 2.0).clamp(0.0, (h - 1.0).max(0.0)) as u32;
        let crop_w = (side.min(w - crop_x as f64)).max(1.0) as u32;
        let crop_h = (side.min(h - crop_y as f64)).max(1.0) as u32;

        let sub = img.crop_imm(crop_x, crop_y, crop_w, crop_h);
        let thumb = sub.resize_to_fill(256, 256, image::imageops::FilterType::Lanczos3);
        let mut out = Cursor::new(Vec::new());
        thumb
            .write_to(&mut out, ImageFormat::WebP)
            .map_err(|e| e.to_string())?;
        Ok(out.into_inner())
    })
    .await
    .map_err(|e| MoraError::BadRequest(e.to_string()))?
    .map_err(MoraError::BadRequest)?;

    if let Some(parent) = img_cache.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&img_cache, &cropped);
    Ok(cropped)
}

pub async fn render_darkroom_preview(
    db: &MoraDb,
    http: &reqwest::Client,
    cache_dir: &Path,
    asset: &Asset,
    params: &Value,
    max_edge: u32,
    fmt: &str,
) -> Result<RenderOutcome> {
    let ext = if fmt.eq_ignore_ascii_case("jpeg") || fmt.eq_ignore_ascii_case("jpg") {
        "jpg"
    } else {
        "webp"
    };
    let content_type = if ext == "jpg" {
        "image/jpeg"
    } else {
        "image/webp"
    };

    let canonical = serde_json::to_string(params)?;
    let mut hasher = Sha256::new();
    hasher.update(asset.id.as_bytes());
    hasher.update(b":");
    hasher.update(canonical.as_bytes());
    hasher.update(format!(":{max_edge}:{ext}").as_bytes());
    let key = format!("{:x}", hasher.finalize());

    let (img_cache, meta_cache) = cache_paths(cache_dir, "darkroom", &key, ext);
    if let Some(hit) = read_cached(&img_cache, &meta_cache, content_type) {
        return Ok(hit);
    }

    let source_path = resolve_asset_file_path(db, asset)?;
    let filename = source_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("photo.jpg")
        .to_string();
    let raw_bytes = tokio::fs::read(&source_path)
        .await
        .map_err(|e| MoraError::BadRequest(format!("cannot read source file: {e}")))?;

    let nodes: Vec<ComputeNode> = db
        .list_compute_nodes()?
        .into_iter()
        .filter(|n| n.enabled)
        .collect();

    if nodes.is_empty() {
        return Err(MoraError::BadRequest(
            "no GPU compute nodes configured for optical darkroom rendering".to_string(),
        ));
    }

    let mut last_err = String::from("no compute node accepted request");
    for node in &nodes {
        let url = format!(
            "{}/v1/darkroom/preview?max_edge={}&quality=90&fmt={}",
            node.endpoint_url, max_edge, ext
        );
        let part = Part::bytes(raw_bytes.clone()).file_name(filename.clone());
        let form = Form::new()
            .part("file", part)
            .text("params", canonical.clone());

        match http.post(&url).multipart(form).send().await {
            Ok(resp) if resp.status().is_success() => {
                let compute_node = header_str(&resp, "x-mora-compute-node", &node.name);
                let compute_device = header_str(&resp, "x-mora-compute-device", "GPU + SpektraFilm");
                let elapsed_ms = header_str(&resp, "x-mora-elapsed-ms", "0");
                if let Ok(bytes) = resp.bytes().await {
                    let outcome = RenderOutcome {
                        bytes: bytes.to_vec(),
                        content_type: content_type.into(),
                        compute_node,
                        compute_device,
                        elapsed_ms,
                        cache_status: "MISS".into(),
                    };
                    write_cached(&img_cache, &meta_cache, &outcome);
                    return Ok(outcome);
                }
            }
            Ok(resp) => {
                let status = resp.status();
                let body = resp.text().await.unwrap_or_default();
                last_err = format!("{} returned HTTP {status}: {body}", node.endpoint_url);
            }
            Err(err) => {
                last_err = format!("{} unreachable: {err}", node.endpoint_url);
            }
        }
    }

    Err(MoraError::BadRequest(format!(
        "darkroom preview failed on all GPU nodes ({last_err})"
    )))
}

#[derive(Debug, Deserialize)]
struct GpuDetectionPayload {
    kind: String,
    label: String,
    confidence: f64,
    bbox: [f64; 4],
    #[serde(default)]
    embedding: Vec<f32>,
}

#[derive(Debug, Deserialize)]
struct GpuTagPayload {
    tag: String,
}

#[derive(Debug, Deserialize)]
struct GpuQualityPayload {
    overall: f64,
    is_blurry: bool,
}

#[derive(Debug, Deserialize)]
struct GpuVisionResponse {
    #[serde(default)]
    embedding: Vec<f32>,
    #[serde(default)]
    auto_tags: Vec<GpuTagPayload>,
    #[serde(default)]
    faces: Vec<GpuDetectionPayload>,
    #[serde(default)]
    pets: Vec<GpuDetectionPayload>,
    #[serde(default)]
    ocr_text: String,
    quality: Option<GpuQualityPayload>,
    dominant_color: Option<String>,
    #[serde(default)]
    elapsed_ms: f64,
}

pub async fn analyze_asset_with_gpu(
    db: &MoraDb,
    http: &reqwest::Client,
    cache_dir: &Path,
    asset: &Asset,
) -> Result<Value> {
    let nodes: Vec<ComputeNode> = db
        .list_compute_nodes()?
        .into_iter()
        .filter(|n| n.enabled)
        .collect();
    if nodes.is_empty() {
        return Err(MoraError::BadRequest(
            "no GPU compute nodes configured for Vision AI".into(),
        ));
    }

    // Send a 1080px WebP proxy for fast LAN transfer to GPU Vision
    let proxy = get_or_render_thumbnail(db, http, cache_dir, asset, 1080, false).await?;
    let mut last_err = String::from("vision endpoint failed");

    for node in &nodes {
        let url = format!("{}/v1/vision/analyze", node.endpoint_url);
        let part = Part::bytes(proxy.bytes.clone()).file_name("proxy.webp");
        let form = Form::new().part("file", part);
        match http.post(&url).multipart(form).send().await {
            Ok(resp) if resp.status().is_success() => {
                let parsed: GpuVisionResponse = resp
                    .json()
                    .await
                    .map_err(|e| MoraError::BadRequest(format!("invalid vision JSON: {e}")))?;

                let auto_tags: Vec<String> = parsed.auto_tags.into_iter().map(|t| t.tag).collect();
                let mut detections = Vec::new();
                for f in parsed.faces {
                    detections.push((f.kind, f.label, f.bbox, f.confidence, f.embedding));
                }
                for p in parsed.pets {
                    detections.push((p.kind, p.label, p.bbox, p.confidence, p.embedding));
                }

                let saved_dets = db.store_vision_result(
                    &asset.id,
                    "siglip2-base-384",
                    &parsed.embedding,
                    &parsed.ocr_text,
                    parsed.dominant_color.as_deref(),
                    parsed.quality.as_ref().map(|q| q.overall),
                    parsed.quality.as_ref().map(|q| q.is_blurry).unwrap_or(false),
                    &auto_tags,
                    &detections,
                )?;

                return Ok(json!({
                    "asset_id": asset.id,
                    "embedding_dim": parsed.embedding.len(),
                    "auto_tags": auto_tags,
                    "detections": saved_dets.len(),
                    "ocr_chars": parsed.ocr_text.len(),
                    "elapsed_ms": parsed.elapsed_ms,
                }));
            }
            Ok(resp) => {
                last_err = format!("{} returned HTTP {}", node.endpoint_url, resp.status());
            }
            Err(err) => {
                last_err = format!("{} error: {err}", node.endpoint_url);
            }
        }
    }

    Err(MoraError::BadRequest(last_err))
}

#[derive(Deserialize)]
struct EmbedTextResponse {
    embedding: Vec<f32>,
}

pub async fn embed_text_with_gpu(
    db: &MoraDb,
    http: &reqwest::Client,
    query: &str,
) -> Option<Vec<f32>> {
    let nodes: Vec<ComputeNode> = db
        .list_compute_nodes()
        .ok()?
        .into_iter()
        .filter(|n| n.enabled)
        .collect();
    for node in &nodes {
        let url = format!("{}/v1/vision/embed-text", node.endpoint_url);
        if let Ok(resp) = http
            .post(&url)
            .json(&json!({ "query": query }))
            .timeout(std::time::Duration::from_secs(15))
            .send()
            .await
            && resp.status().is_success()
            && let Ok(body) = resp.json::<EmbedTextResponse>().await
            && !body.embedding.is_empty()
        {
            return Some(body.embedding);
        }
    }
    None
}
