use std::fs::File;
use std::io::{BufReader, Cursor, Read};
use std::path::{Path, PathBuf};
use std::time::Instant;

use chrono::{DateTime, NaiveDateTime, Utc};
use image::ImageFormat;
use mora_core::{Asset, ComputeNode, MoraDb, MoraError, Result};
use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

const IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "heic", "heif", "arw", "dng", "cr2", "cr3", "nef", "raf",
];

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

pub fn guess_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("heic" | "heif") => "image/heic",
        Some("arw") => "image/x-sony-arw",
        Some("dng") => "image/x-adobe-dng",
        Some("cr2" | "cr3") => "image/x-canon-cr2",
        Some("nef") => "image/x-nikon-nef",
        Some("raf") => "image/x-fuji-raf",
        _ => "application/octet-stream",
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

fn sha256_file(path: &Path) -> std::io::Result<String> {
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

fn extract_exif_metadata(
    path: &Path,
) -> (Option<String>, Option<String>, Option<DateTime<Utc>>, Value) {
    let Ok(file) = File::open(path) else {
        return (None, None, None, json!({}));
    };
    let mut bufreader = BufReader::new(file);
    let Ok(exif) = exif::Reader::new().read_from_container(&mut bufreader) else {
        return (None, None, None, json!({}));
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

    let exif_json = json!({
        "lens": lens,
        "focal_length": focal,
        "aperture": f_number,
        "shutter": exposure,
        "iso": iso,
        "date_original": dt_raw,
    });
    (make, model, taken_at, exif_json)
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
        if !IMAGE_EXTENSIONS.contains(&ext.as_str()) {
            continue;
        }

        let rel = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");

        let hash = sha256_file(path).ok();
        let dims = image::image_dimensions(path).ok();
        let (make, model, taken_at, exif_json) = extract_exif_metadata(path);

        let (_asset, inserted) = db.upsert_scanned_asset(
            vault_id,
            actor_user_id,
            &rel,
            guess_mime(path),
            hash,
            dims.map(|(w, _)| w as i64),
            dims.map(|(_, h)| h as i64),
            make,
            model,
            exif_json,
            taken_at,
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

fn cache_paths(cache_dir: &Path, subdir: &str, key: &str) -> (PathBuf, PathBuf) {
    let dir = cache_dir.join(subdir);
    (
        dir.join(format!("{key}.webp")),
        dir.join(format!("{key}.meta.json")),
    )
}

fn read_cached(img_path: &Path, meta_path: &Path) -> Option<RenderOutcome> {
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
        content_type: "image/webp".into(),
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

/// Generate a thumbnail/proxy via the highest-priority online LAN/Cloud GPU node,
/// falling back seamlessly to local CPU if no GPU node is reachable.
pub async fn get_or_render_thumbnail(
    db: &MoraDb,
    http: &reqwest::Client,
    cache_dir: &Path,
    asset: &Asset,
    max_edge: u32,
    force: bool,
) -> Result<RenderOutcome> {
    let key = format!("{}_{}", asset.id, max_edge);
    let (img_cache, meta_cache) = cache_paths(cache_dir, "thumbs", &key);
    if !force && let Some(hit) = read_cached(&img_cache, &meta_cache) {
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

    // Local CPU fallback using Rust `image` crate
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

/// Fast-Lane Direct RPC proxy for SpektraFilm optical darkroom preview on a GPU Compute Node.
pub async fn render_darkroom_preview(
    db: &MoraDb,
    http: &reqwest::Client,
    cache_dir: &Path,
    asset: &Asset,
    params: &Value,
    max_edge: u32,
) -> Result<RenderOutcome> {
    let canonical = serde_json::to_string(params)?;
    let mut hasher = Sha256::new();
    hasher.update(asset.id.as_bytes());
    hasher.update(b":");
    hasher.update(canonical.as_bytes());
    hasher.update(format!(":{max_edge}").as_bytes());
    let key = format!("{:x}", hasher.finalize());

    let (img_cache, meta_cache) = cache_paths(cache_dir, "darkroom", &key);
    if let Some(hit) = read_cached(&img_cache, &meta_cache) {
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
            "{}/v1/darkroom/preview?max_edge={}&quality=88",
            node.endpoint_url, max_edge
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
