use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Instant, UNIX_EPOCH};

use chrono::{DateTime, NaiveDateTime, Utc};
use image::ImageFormat;
use mora_core::stack::{self, IMAGE_EXTENSIONS, RAW_EXTENSIONS, VIDEO_EXTENSIONS};
use mora_core::{
    Asset, AssetDetection, ComputeNode, MoraDb, MoraError, Result, ScannedFile, StackStats,
};
use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

/// Directories never scanned (Synology metadata, recycle bins, Mora's own trash).
const SKIP_DIRS: &[&str] = &["@eaDir", "#recycle", ".mora-trash", "#snapshot"];
/// Archive-root siblings of `Albums/` + `Edited_JPG/` that hold no library photos.
const ARCHIVE_SKIP_DIRS: &[&str] = &["RawDownload", "_scripts", "Presets"];
const SCAN_CHUNK: usize = 256;
const SCAN_THREADS: usize = 4;
/// Bytes read from TIFF-based RAW files for EXIF (IFDs live at the start).
const RAW_EXIF_PREFIX: u64 = 512 * 1024;

#[derive(Debug, Serialize)]
pub struct ScanReport {
    pub vault_id: String,
    pub root_path: String,
    pub scanned: usize,
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub elapsed_ms: u128,
    pub stack_stats: StackStats,
    pub albums: usize,
    #[serde(skip)]
    pub(crate) new_image_ids: Vec<String>,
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
    #[serde(default)]
    content_type: Option<String>,
}

// ---------------------------------------------------------------------------
// GPU node client
// ---------------------------------------------------------------------------

/// Everything needed to talk to the LAN GPU node(s).
#[derive(Clone)]
pub struct Gpu {
    pub db: MoraDb,
    pub http: reqwest::Client,
    pub text_embeddings: TextEmbeddingCache,
    pub cache_dir: PathBuf,
    /// Where the GPU node sees the NAS archive (e.g. `/mnt/photos-archive`).
    pub nas_gpu_root: Option<String>,
    pub token: Option<String>,
    /// Seals BYOK / cloud / S3 secrets at rest.
    pub secrets: crate::crypto::Secrets,
    /// Public read-only demo: serve from the disk cache, never re-render on demand.
    pub read_only: bool,
}

/// One input image for a GPU call: a path the GPU can open directly, or bytes to upload.
pub struct Source {
    pub filename: String,
    pub abs_path: Option<PathBuf>,
    pub gpu_path: Option<String>,
    pub bytes: Option<Vec<u8>>,
}

impl Source {
    pub(crate) async fn load(&self) -> Result<Vec<u8>> {
        if let Some(b) = &self.bytes {
            return Ok(b.clone());
        }
        let p = self
            .abs_path
            .as_ref()
            .ok_or_else(|| MoraError::BadRequest("source has no file".into()))?;
        tokio::fs::read(p)
            .await
            .map_err(|e| MoraError::BadRequest(format!("cannot read source file: {e}")))
    }
}

pub struct GpuReply {
    pub status: u16,
    pub bytes: Vec<u8>,
    pub content_type: String,
    pub compute_node: String,
    pub compute_device: String,
    pub elapsed_ms: String,
}

impl GpuReply {
    fn into_outcome(self, cache_status: &str) -> RenderOutcome {
        RenderOutcome {
            bytes: self.bytes,
            content_type: self.content_type,
            compute_node: self.compute_node,
            compute_device: self.compute_device,
            elapsed_ms: self.elapsed_ms,
            cache_status: cache_status.into(),
        }
    }
}

impl Gpu {
    pub fn nodes(&self) -> Result<Vec<ComputeNode>> {
        Ok(self
            .db
            .list_compute_nodes()?
            .into_iter()
            .filter(|n| n.enabled)
            .collect())
    }

    pub fn authed(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.token {
            Some(t) => req.bearer_auth(t),
            None => req,
        }
    }

    /// File source for an asset (virtual copies resolve to their physical source).
    pub fn source_for(&self, asset: &Asset) -> Result<Source> {
        let asset = self.db.physical_asset(asset)?;
        let abs = resolve_asset_file_path(&self.db, &asset)?;
        Ok(Source {
            filename: stack::file_name(&asset.rel_path).to_string(),
            gpu_path: self
                .nas_gpu_root
                .as_ref()
                .filter(|_| !asset.rel_path.is_empty())
                .map(|root| format!("{}/{}", root.trim_end_matches('/'), asset.rel_path)),
            abs_path: Some(abs),
            bytes: None,
        })
    }

    async fn send_form(&self, url: &str, form: Form) -> std::result::Result<GpuReply, String> {
        let resp = self
            .authed(self.http.post(url).multipart(form))
            .send()
            .await
            .map_err(|e| format!("{url} unreachable: {e}"))?;
        let status = resp.status();
        let hdr = |n: &str, d: &str| {
            resp.headers()
                .get(n)
                .and_then(|v| v.to_str().ok())
                .unwrap_or(d)
                .to_string()
        };
        let content_type = hdr("content-type", "application/octet-stream");
        let compute_node = hdr("x-mora-compute-node", "gpu");
        let compute_device = hdr("x-mora-compute-device", "GPU");
        let elapsed_ms = hdr("x-mora-elapsed-ms", "0");
        let bytes = resp.bytes().await.map_err(|e| e.to_string())?.to_vec();
        if !status.is_success() {
            return Err(format!(
                "{url} returned HTTP {status}: {}",
                String::from_utf8_lossy(&bytes[..bytes.len().min(300)])
            ));
        }
        Ok(GpuReply {
            status: status.as_u16(),
            bytes,
            content_type,
            compute_node,
            compute_device,
            elapsed_ms,
        })
    }

    /// POST a multipart request to the first GPU node that accepts it. Sends
    /// `source_path(s)` when every source is visible to the GPU, falling back to
    /// uploading `file`/`files` bytes if that fails.
    pub async fn multipart(
        &self,
        path_and_query: &str,
        fields: &[(&str, String)],
        sources: &[Source],
    ) -> Result<GpuReply> {
        let nodes = self.nodes()?;
        if nodes.is_empty() {
            return Err(MoraError::BadRequest(
                "no GPU compute nodes configured".into(),
            ));
        }
        let base_form = || {
            fields
                .iter()
                .fold(Form::new(), |f, (k, v)| f.text(k.to_string(), v.clone()))
        };
        let by_path = !sources.is_empty() && sources.iter().all(|s| s.gpu_path.is_some());
        let mut uploads: Option<Vec<Vec<u8>>> = None;
        let mut last_err = String::from("no GPU node accepted the request");
        for node in &nodes {
            let url = format!("{}{}", node.endpoint_url, path_and_query);
            if by_path {
                let paths: Vec<String> =
                    sources.iter().filter_map(|s| s.gpu_path.clone()).collect();
                let mut form = base_form().text("source_paths", json!(paths).to_string());
                if paths.len() == 1 {
                    form = form.text("source_path", paths[0].clone());
                }
                match self.send_form(&url, form).await {
                    Ok(r) => return Ok(r),
                    Err(e) => tracing::debug!("source_path request failed, uploading bytes: {e}"),
                }
            }
            if uploads.is_none() {
                let mut all = Vec::with_capacity(sources.len());
                for s in sources {
                    all.push(s.load().await?);
                }
                uploads = Some(all);
            }
            let mut form = base_form();
            let part_name = if sources.len() == 1 { "file" } else { "files" };
            for (s, bytes) in sources.iter().zip(uploads.as_ref().unwrap()) {
                form = form.part(
                    part_name,
                    Part::bytes(bytes.clone()).file_name(s.filename.clone()),
                );
            }
            match self.send_form(&url, form).await {
                Ok(r) => return Ok(r),
                Err(e) => last_err = e,
            }
        }
        Err(MoraError::BadRequest(last_err))
    }

    /// Forward a raw request (any body / content type) and pass the GPU status through.
    pub async fn forward(
        &self,
        method: reqwest::Method,
        path_and_query: &str,
        content_type: Option<&str>,
        body: Vec<u8>,
    ) -> Result<GpuReply> {
        let nodes = self.nodes()?;
        let mut last_err = String::from("no GPU compute nodes configured");
        for node in &nodes {
            let url = format!("{}{}", node.endpoint_url, path_and_query);
            let mut req = self.authed(self.http.request(method.clone(), &url));
            if let Some(ct) = content_type {
                req = req.header("content-type", ct);
            }
            if !body.is_empty() {
                req = req.body(body.clone());
            }
            match req.send().await {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let content_type = resp
                        .headers()
                        .get("content-type")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("application/octet-stream")
                        .to_string();
                    let bytes = resp
                        .bytes()
                        .await
                        .map_err(|e| MoraError::BadRequest(e.to_string()))?;
                    return Ok(GpuReply {
                        status,
                        bytes: bytes.to_vec(),
                        content_type,
                        compute_node: node.name.clone(),
                        compute_device: "GPU".into(),
                        elapsed_ms: "0".into(),
                    });
                }
                Err(e) => last_err = format!("{url} unreachable: {e}"),
            }
        }
        Err(MoraError::BadRequest(last_err))
    }
}

// ---------------------------------------------------------------------------
// Files, MIME, metadata
// ---------------------------------------------------------------------------

fn ext_of(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn guess_mime_and_kind(path: &Path) -> (&'static str, &'static str) {
    match ext_of(path).as_str() {
        "jpg" | "jpeg" => ("image/jpeg", "image"),
        "png" => ("image/png", "image"),
        "webp" => ("image/webp", "image"),
        "heic" => ("image/heic", "image"),
        "heif" | "hif" => ("image/heif", "image"),
        "arw" => ("image/x-sony-arw", "image"),
        "dng" => ("image/x-adobe-dng", "image"),
        "cr2" => ("image/x-canon-cr2", "image"),
        "cr3" => ("image/x-canon-cr3", "image"),
        "nef" => ("image/x-nikon-nef", "image"),
        "raf" => ("image/x-fuji-raf", "image"),
        "mp4" => ("video/mp4", "video"),
        "mov" => ("video/quicktime", "video"),
        _ => ("application/octet-stream", "image"),
    }
}

fn is_media_ext(ext: &str) -> bool {
    IMAGE_EXTENSIONS.contains(&ext)
        || RAW_EXTENSIONS.contains(&ext)
        || VIDEO_EXTENSIONS.contains(&ext)
}

pub fn resolve_asset_file_path(db: &MoraDb, asset: &Asset) -> Result<PathBuf> {
    let asset = db.physical_asset(asset)?;
    let vault = db.get_vault(&asset.vault_id)?;
    let root = vault
        .root_path
        .ok_or_else(|| MoraError::BadRequest("vault has no root_path configured".to_string()))?;
    let candidate = PathBuf::from(&root).join(&asset.rel_path);
    if !candidate.exists() {
        return Err(MoraError::NotFound(format!(
            "source file missing: {}",
            candidate.display()
        )));
    }
    Ok(candidate)
}

/// Legacy path fingerprint. Never use this as proof of content equality.
pub fn fast_fingerprint(rel_path: &str, size: i64, mtime_ms: i64) -> String {
    let h = Sha256::digest(rel_path.as_bytes());
    let short: String = h.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("fast:{size}:{mtime_ms}:{short}")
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

#[derive(Default)]
pub struct ExtractedMetadata {
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub taken_at: Option<DateTime<Utc>>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub orientation: u32,
    pub exif: Value,
}

/// Parse EXIF without reading whole RAW files over the NAS.
fn read_exif(path: &Path, ext: &str) -> Option<exif::Exif> {
    let mut reader = exif::Reader::new();
    reader.continue_on_error(true);
    let distill = |r: std::result::Result<exif::Exif, exif::Error>| {
        r.or_else(|e| e.distill_partial_result(|_| {})).ok()
    };
    let mut file = File::open(path).ok()?;
    match ext {
        "dng" | "arw" | "nef" | "cr2" => {
            let mut buf = Vec::new();
            file.take(RAW_EXIF_PREFIX).read_to_end(&mut buf).ok()?;
            distill(reader.read_raw(buf))
        }
        "raf" => {
            // RAF header points at an embedded JPEG that carries the EXIF block.
            let mut hdr = [0u8; 92];
            file.read_exact(&mut hdr).ok()?;
            let off = u32::from_be_bytes(hdr[84..88].try_into().ok()?) as u64;
            let len = u32::from_be_bytes(hdr[88..92].try_into().ok()?) as u64;
            file.seek(SeekFrom::Start(off)).ok()?;
            let mut buf = Vec::new();
            file.take(len.min(RAW_EXIF_PREFIX))
                .read_to_end(&mut buf)
                .ok()?;
            distill(reader.read_from_container(&mut Cursor::new(buf)))
        }
        _ => distill(reader.read_from_container(&mut BufReader::new(file))),
    }
}

pub fn extract_exif_metadata(path: &Path) -> ExtractedMetadata {
    let ext = ext_of(path);
    let Some(exif) = read_exif(path, &ext) else {
        return ExtractedMetadata {
            exif: json!({}),
            ..Default::default()
        };
    };

    let field_str = |tag: exif::Tag| -> Option<String> {
        exif.get_field(tag, exif::In::PRIMARY)
            .map(|f| f.display_value().with_unit(&exif).to_string())
            .map(|s| s.trim_matches('"').trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let field_u32 = |tag: exif::Tag| {
        exif.get_field(tag, exif::In::PRIMARY)
            .and_then(|f| f.value.get_uint(0))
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

    ExtractedMetadata {
        camera_make: make,
        camera_model: model,
        taken_at,
        latitude: parse_gps_coord(&exif, exif::Tag::GPSLatitude, exif::Tag::GPSLatitudeRef),
        longitude: parse_gps_coord(&exif, exif::Tag::GPSLongitude, exif::Tag::GPSLongitudeRef),
        width: field_u32(exif::Tag::PixelXDimension).map(i64::from),
        height: field_u32(exif::Tag::PixelYDimension).map(i64::from),
        orientation: field_u32(exif::Tag::Orientation).unwrap_or(1),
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

#[derive(Default, Debug)]
pub struct VideoMeta {
    pub duration_ms: Option<i64>,
    pub created: Option<DateTime<Utc>>,
    pub width: Option<i64>,
    pub height: Option<i64>,
}

fn be_u32(b: &[u8], at: usize) -> Option<u64> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?) as u64)
}

fn be_u64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// Iterate ISO-BMFF child boxes inside an in-memory buffer: `(type, body)`.
fn boxes(buf: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut pos = 0usize;
    std::iter::from_fn(move || {
        let size = be_u32(buf, pos)? as usize;
        let kind = buf.get(pos + 4..pos + 8)?;
        let (hdr, size) = match size {
            1 => (16, be_u64(buf, pos + 8)? as usize),
            0 => (8, buf.len() - pos),
            s => (8, s),
        };
        if size < hdr || pos + size > buf.len() {
            return None;
        }
        let body = &buf[pos + hdr..pos + size];
        pos += size;
        Some((kind, body))
    })
}

/// Duration, creation time and display size from an MP4/MOV `moov` box.
pub fn video_metadata(path: &Path) -> VideoMeta {
    let mut out = VideoMeta::default();
    let Ok(mut f) = File::open(path) else {
        return out;
    };
    let Ok(len) = f.metadata().map(|m| m.len()) else {
        return out;
    };
    let mut pos = 0u64;
    let mut moov = None;
    while pos + 8 <= len {
        let mut hdr = [0u8; 16];
        if f.seek(SeekFrom::Start(pos)).is_err() || f.read_exact(&mut hdr[..8]).is_err() {
            return out;
        }
        let mut size = u32::from_be_bytes(hdr[0..4].try_into().unwrap()) as u64;
        let mut hdr_len = 8;
        if size == 1 {
            if f.read_exact(&mut hdr[8..16]).is_err() {
                return out;
            }
            size = u64::from_be_bytes(hdr[8..16].try_into().unwrap());
            hdr_len = 16;
        } else if size == 0 {
            size = len - pos;
        }
        if size < hdr_len {
            return out;
        }
        if &hdr[4..8] == b"moov" {
            let body_len = (size - hdr_len).min(64 * 1024 * 1024);
            let mut buf = vec![0u8; body_len as usize];
            if f.read_exact(&mut buf).is_ok() {
                moov = Some(buf);
            }
            break;
        }
        pos += size;
    }
    let Some(moov) = moov else { return out };

    for (kind, body) in boxes(&moov) {
        match kind {
            b"mvhd" => {
                let v1 = body.first() == Some(&1);
                let (created, timescale, duration) = if v1 {
                    (be_u64(body, 4), be_u32(body, 20), be_u64(body, 24))
                } else {
                    (be_u32(body, 4), be_u32(body, 12), be_u32(body, 16))
                };
                if let (Some(ts), Some(d)) = (timescale, duration)
                    && ts > 0
                {
                    out.duration_ms = Some((d as f64 * 1000.0 / ts as f64) as i64);
                }
                out.created = created
                    .filter(|&c| c > 2_082_844_800)
                    .and_then(|c| DateTime::from_timestamp((c - 2_082_844_800) as i64, 0));
            }
            b"trak" if out.width.is_none() => {
                if let Some((_, tkhd)) = boxes(body).find(|(k, _)| *k == b"tkhd") {
                    let m = if tkhd.first() == Some(&1) { 52 } else { 40 };
                    let w = be_u32(tkhd, m + 36).map(|v| (v >> 16) as i64);
                    let h = be_u32(tkhd, m + 40).map(|v| (v >> 16) as i64);
                    let a = be_u32(tkhd, m).unwrap_or(0);
                    let b = be_u32(tkhd, m + 4).unwrap_or(0);
                    if let (Some(w), Some(h)) = (w, h)
                        && w > 0
                        && h > 0
                    {
                        let rotated = a == 0 && b != 0;
                        out.width = Some(if rotated { h } else { w });
                        out.height = Some(if rotated { w } else { h });
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Build the DB row for one file on disk.
pub fn scan_file(path: &Path, rel: &str, size: i64, mtime_ms: i64) -> ScannedFile {
    let mut hash = Sha256::new();
    let sha256 = File::open(path)
        .and_then(|mut file| std::io::copy(&mut file, &mut hash))
        .ok()
        .map(|_| format!("{:x}", hash.finalize()));
    scan_file_with_hash(path, rel, size, mtime_ms, sha256)
}

pub(crate) fn scan_file_with_hash(
    path: &Path,
    rel: &str,
    size: i64,
    mtime_ms: i64,
    sha256: Option<String>,
) -> ScannedFile {
    let (mime, media_type) = guess_mime_and_kind(path);
    let mut file = ScannedFile {
        rel_path: rel.to_string(),
        mime_type: mime.into(),
        media_type: media_type.into(),
        stack_role: stack::classify_role(rel).into(),
        file_size: size,
        file_mtime_ms: mtime_ms,
        sha256,
        exif: json!({}),
        ..Default::default()
    };
    if media_type == "video" {
        let v = video_metadata(path);
        file.duration_ms = v.duration_ms;
        file.taken_at = v.created;
        file.width = v.width;
        file.height = v.height;
        return file;
    }
    let meta = extract_exif_metadata(path);
    let dims = image::image_dimensions(path)
        .ok()
        .map(|(w, h)| (w as i64, h as i64))
        .or(meta.width.zip(meta.height));
    if let Some((w, h)) = dims {
        let swap = matches!(meta.orientation, 5..=8);
        file.width = Some(if swap { h } else { w });
        file.height = Some(if swap { w } else { h });
    }
    file.camera_make = meta.camera_make;
    file.camera_model = meta.camera_model;
    file.exif = meta.exif;
    file.latitude = meta.latitude;
    file.longitude = meta.longitude;
    file.taken_at = meta.taken_at;
    file
}

pub struct WalkedFile {
    pub path: PathBuf,
    pub rel: String,
    pub size: i64,
    pub mtime_ms: i64,
}

/// Walk a vault root. If it is the archive root (has `Albums/` or `Edited_JPG/`),
/// only those buckets plus Mora's own `Uploads/` are scanned.
pub fn walk_media(root: &Path) -> Vec<WalkedFile> {
    let mut buckets: Vec<PathBuf> = stack::BUCKETS
        .iter()
        .map(|b| root.join(b))
        .filter(|p| p.is_dir())
        .collect();
    let uploads = root.join("Uploads");
    if !buckets.is_empty() && uploads.is_dir() {
        buckets.push(uploads);
    }
    let starts = if buckets.is_empty() {
        vec![root.to_path_buf()]
    } else {
        buckets
    };
    let mut out = Vec::new();
    for start in starts {
        let walker = WalkDir::new(&start).into_iter().filter_entry(|e| {
            let name = e.file_name().to_str().unwrap_or("");
            if e.depth() == 0 {
                return true;
            }
            if name.starts_with('.') || SKIP_DIRS.contains(&name) {
                return false;
            }
            !(e.file_type().is_dir()
                && e.path().parent() == Some(root)
                && ARCHIVE_SKIP_DIRS.contains(&name))
        });
        for entry in walker.filter_map(|e| e.ok()) {
            if !entry.file_type().is_file() || !is_media_ext(&ext_of(entry.path())) {
                continue;
            }
            let Ok(md) = entry.metadata() else { continue };
            let mtime_ms = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            let rel = entry
                .path()
                .strip_prefix(root)
                .unwrap_or(entry.path())
                .to_string_lossy()
                .replace('\\', "/");
            out.push(WalkedFile {
                path: entry.path().to_path_buf(),
                rel,
                size: md.len() as i64,
                mtime_ms,
            });
        }
    }
    out
}

fn vault_root(db: &MoraDb, vault_id: &str) -> Result<(String, PathBuf)> {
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
    Ok((root_str, root))
}

/// Fast incremental scan: unchanged `(rel_path, size, mtime)` files are skipped
/// entirely; changed/new files get EXIF/video metadata in parallel and are
/// upserted in transactions, then the vault is restacked and trip albums synced.
pub fn scan_vault_directory(
    db: &MoraDb,
    vault_id: &str,
    actor_user_id: &str,
) -> Result<ScanReport> {
    let t0 = Instant::now();
    let (root_str, root) = vault_root(db, vault_id)?;
    let index = db.scan_index(vault_id)?;
    let walked = walk_media(&root);
    let scanned = walked.len();
    let changed: Vec<&WalkedFile> = walked
        .iter()
        .filter(|w| index.get(&w.rel) != Some(&(w.size, w.mtime_ms)))
        .collect();
    let unchanged = scanned - changed.len();

    let mut new_image_ids = Vec::new();
    let (mut added, mut updated) = (0, 0);
    for chunk in changed.chunks(SCAN_CHUNK) {
        let per = chunk.len().div_ceil(SCAN_THREADS).max(1);
        let files: Vec<ScannedFile> = std::thread::scope(|s| {
            let handles: Vec<_> = chunk
                .chunks(per)
                .map(|part| {
                    s.spawn(move || {
                        part.iter()
                            .map(|w| scan_file(&w.path, &w.rel, w.size, w.mtime_ms))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_default())
                .collect()
        });
        let (a, u, ids) = db.upsert_scanned_with_ids(vault_id, actor_user_id, &files)?;
        new_image_ids.extend(ids);
        added += a;
        updated += u;
    }

    let (stack_stats, albums) = if changed.is_empty() && scanned == index.len() {
        db.scan_stats(vault_id)?
    } else {
        (
            db.restack_vault(vault_id)?,
            db.sync_folder_albums(actor_user_id)?.len(),
        )
    };
    Ok(ScanReport {
        vault_id: vault_id.to_string(),
        root_path: root_str,
        scanned,
        added,
        updated,
        unchanged,
        elapsed_ms: t0.elapsed().as_millis(),
        stack_stats,
        albums,
        new_image_ids,
    })
}

/// Walk + filename-only stacking preview. Writes nothing.
pub fn scan_dry_run(db: &MoraDb, vault_id: &str) -> Result<Value> {
    let t0 = Instant::now();
    let (root_str, root) = vault_root(db, vault_id)?;
    let walked = walk_media(&root);
    let mut roles: HashMap<&'static str, usize> = HashMap::new();
    let mut trips: HashMap<String, usize> = HashMap::new();
    let mut total_bytes = 0i64;
    let inputs: Vec<stack::StackInput> = walked
        .iter()
        .map(|w| {
            let role = stack::classify_role(&w.rel);
            *roles.entry(role).or_default() += 1;
            *trips.entry(stack::trip_folder(&w.rel)).or_default() += 1;
            total_bytes += w.size;
            stack::StackInput {
                id: w.rel.clone(),
                rel_path: w.rel.clone(),
                role: role.into(),
                taken_at: None,
                camera_model: None,
            }
        })
        .collect();
    let stacks = stack::compute_stacks(&inputs);
    let mut groups: HashMap<&str, Vec<&str>> = HashMap::new();
    for i in &inputs {
        groups
            .entry(stacks[&i.id].as_str())
            .or_default()
            .push(i.role.as_str());
    }
    Ok(json!({
        "vault_id": vault_id,
        "root_path": root_str,
        "stack_stats": StackStats {
            total_files: inputs.len(),
            total_stacks: groups.len(),
            multi_layer_stacks: groups.values().filter(|g| g.len() > 1).count(),
            edit_orphans: groups.values().filter(|g| g.len() == 1 && g[0] == "edit").count(),
        },
        "roles": roles,
        "trips": trips.len(),
        "total_bytes": total_bytes,
        "elapsed_ms": t0.elapsed().as_millis(),
    }))
}

// ---------------------------------------------------------------------------
// Disk cache
// ---------------------------------------------------------------------------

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
            content_type: None,
        });
    Some(RenderOutcome {
        bytes,
        content_type: meta.content_type.unwrap_or_else(|| content_type.into()),
        compute_node: meta.compute_node,
        compute_device: meta.compute_device,
        elapsed_ms: meta.elapsed_ms,
        cache_status: "HIT".into(),
    })
}

/// Write `bytes` via a unique temp file + rename so concurrent readers never see a partial file.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Meta first, then the image: a visible image always has its metadata.
fn write_cached(img_path: &Path, meta_path: &Path, outcome: &RenderOutcome) {
    if let Some(parent) = img_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let meta = CacheMeta {
        compute_node: outcome.compute_node.clone(),
        compute_device: outcome.compute_device.clone(),
        elapsed_ms: outcome.elapsed_ms.clone(),
        content_type: Some(outcome.content_type.clone()),
    };
    if let Ok(json_str) = serde_json::to_string(&meta) {
        let _ = write_atomic(meta_path, json_str.as_bytes());
    }
    let _ = write_atomic(img_path, &outcome.bytes);
}

/// Remove every cached derivative of the given assets (thumbs, darkroom renders).
pub fn purge_cached_derivatives(cache_dir: &Path, asset_ids: &[String]) {
    if let Ok(entries) = std::fs::read_dir(cache_dir.join("thumbs")) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if asset_ids
                .iter()
                .any(|id| name.starts_with(&format!("{id}_")))
            {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    for id in asset_ids {
        let _ = std::fs::remove_dir_all(cache_dir.join("darkroom").join(id));
    }
}

// ---------------------------------------------------------------------------
// Thumbnails, crops, darkroom
// ---------------------------------------------------------------------------

fn exif_orientation(raw_bytes: &[u8]) -> u32 {
    let mut cursor = Cursor::new(raw_bytes);
    let Ok(exif) = exif::Reader::new().read_from_container(&mut cursor) else {
        return 1;
    };
    exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .unwrap_or(1)
}

fn apply_exif_orientation(img: image::DynamicImage, orientation: u32) -> image::DynamicImage {
    match orientation {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        7 => img.rotate270().fliph(),
        8 => img.rotate270(),
        _ => img,
    }
}

fn render_local_fast_thumbnail(raw_bytes: Vec<u8>, max_edge: u32) -> std::result::Result<Vec<u8>, String> {
    let orient = exif_orientation(&raw_bytes);
    let img = image::load_from_memory(&raw_bytes).map_err(|e| e.to_string())?;
    let (w, h) = (img.width(), img.height());
    let resized = if w.max(h) > max_edge {
        let scale = max_edge as f64 / w.max(h) as f64;
        let nw = ((w as f64 * scale).round() as u32).max(1);
        let nh = ((h as f64 * scale).round() as u32).max(1);
        img.resize_exact(nw, nh, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let oriented = apply_exif_orientation(resized, orient).into_rgb8();
    let mut out = Cursor::new(Vec::new());
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82);
    enc.encode_image(&oriented).map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

pub fn cached_video_proxy_path(cache_dir: &Path, asset_id: &str) -> PathBuf {
    cache_dir.join("videos").join(format!("{asset_id}.mp4"))
}

/// Transcode a video into a universal fast-start H.264 1080p MP4 proxy via the GPU/worker node
/// and cache it on disk so all browsers (Chrome/Safari/iOS) play instantaneously.
pub async fn get_or_transcode_video_proxy(gpu: &Gpu, asset: &Asset) -> Result<PathBuf> {
    let dst = cached_video_proxy_path(&gpu.cache_dir, &asset.id);
    if dst.exists() && std::fs::metadata(&dst).map(|m| m.len() > 1024).unwrap_or(false) {
        return Ok(dst);
    }
    if gpu.read_only {
        return Err(MoraError::BadRequest("read-only demo cannot transcode video".into()));
    }
    let source = gpu.source_for(asset)?;
    let reply = gpu
        .multipart(
            "/v1/media/video-proxy?max_height=1080",
            &[],
            std::slice::from_ref(&source),
        )
        .await?;
    if let Some(parent) = dst.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = dst.with_extension("mp4.tmp");
    tokio::fs::write(&tmp, &reply.bytes)
        .await
        .map_err(|e| MoraError::BadRequest(format!("write video proxy cache failed: {e}")))?;
    tokio::fs::rename(&tmp, &dst)
        .await
        .map_err(|e| MoraError::BadRequest(format!("commit video proxy cache failed: {e}")))?;
    Ok(dst)
}

pub async fn get_or_render_thumbnail(
    gpu: &Gpu,
    asset: &Asset,
    max_edge: u32,
    force: bool,
) -> Result<RenderOutcome> {
    // Virtual copies show their developed look; fall back to the source thumbnail.
    if asset.stack_role == "recipe" {
        let req = PipelineRequest {
            asset_id: asset.id.clone(),
            mode: "preview".into(),
            max_dim: Some(max_edge),
            use_exact_asset: true,
            ..Default::default()
        };
        if let Ok(out) = render_pipeline(gpu, &req).await {
            return Ok(out);
        }
        let source = gpu.db.physical_asset(asset)?;
        return Box::pin(get_or_render_thumbnail(gpu, &source, max_edge, force)).await;
    }

    let force = force && !gpu.read_only;
    let key = format!("{}_{}", asset.id, max_edge);
    let (img_cache, meta_cache) = cache_paths(&gpu.cache_dir, "thumbs", &key, "webp");
    if !force && let Some(hit) = read_cached(&img_cache, &meta_cache, "image/webp") {
        return Ok(hit);
    }

    let source = gpu.source_for(asset)?;
    // Standard local JPEG/PNG/WebP thumbnails: decode locally on NAS disk (~150-300ms) instead of
    // pulling 19 MB originals across an 11 MB/s SMB hop to the LAN GPU. RAW, HEIC/HIF and video
    // still offload to the GPU workstation (rawpy / pillow-heif / ffmpeg).
    let is_simple_local = matches!(
        asset.mime_type.as_str(),
        "image/jpeg" | "image/png" | "image/webp"
    ) && max_edge <= 1440
        && source.abs_path.is_some();
    if is_simple_local && !force {
        let t0 = Instant::now();
        if let Ok(raw_bytes) = source.load().await {
            let local_res = tokio::task::spawn_blocking(move || {
                render_local_fast_thumbnail(raw_bytes, max_edge)
            })
            .await;
            if let Ok(Ok(encoded)) = local_res {
                let outcome = RenderOutcome {
                    bytes: encoded,
                    content_type: "image/jpeg".into(),
                    compute_node: "local".into(),
                    compute_device: "Local Fast (NAS Disk)".into(),
                    elapsed_ms: format!("{:.1}", t0.elapsed().as_secs_f64() * 1000.0),
                    cache_status: "MISS".into(),
                };
                write_cached(&img_cache, &meta_cache, &outcome);
                return Ok(outcome);
            }
        }
    }

    let path = format!("/v1/media/thumbnail?max_edge={max_edge}&quality=82");
    match gpu
        .multipart(&path, &[], std::slice::from_ref(&source))
        .await
    {
        Ok(reply) => {
            let mut outcome = reply.into_outcome("MISS");
            outcome.content_type = "image/webp".into();
            write_cached(&img_cache, &meta_cache, &outcome);
            return Ok(outcome);
        }
        Err(err) => tracing::debug!("GPU thumbnail failed, CPU fallback: {err}"),
    }

    let t0 = Instant::now();
    let raw_bytes = source.load().await?;
    let encoded = tokio::task::spawn_blocking(move || render_local_fast_thumbnail(raw_bytes, max_edge))
        .await
        .map_err(|e| MoraError::BadRequest(format!("cpu fallback join error: {e}")))?
        .map_err(|e| MoraError::BadRequest(format!("cpu fallback encode error: {e}")))?;

    let outcome = RenderOutcome {
        bytes: encoded,
        content_type: "image/jpeg".into(),
        compute_node: "local".into(),
        compute_device: "Local CPU (Rust Fallback)".into(),
        elapsed_ms: format!("{:.1}", t0.elapsed().as_secs_f64() * 1000.0),
        cache_status: "MISS".into(),
    };
    write_cached(&img_cache, &meta_cache, &outcome);
    Ok(outcome)
}

/// Crop a square 256x256 avatar around a face or pet detection bounding box.
pub async fn get_or_render_detection_crop(gpu: &Gpu, det: &AssetDetection) -> Result<Vec<u8>> {
    let (img_cache, _meta) = cache_paths(&gpu.cache_dir, "crops", &det.id, "webp");
    if let Ok(bytes) = std::fs::read(&img_cache) {
        return Ok(bytes);
    }

    let asset = gpu.db.get_asset(&det.asset_id)?;
    let proxy = get_or_render_thumbnail(gpu, &asset, 1080, false).await?;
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

fn hash_key(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update(b"\x1f");
    }
    format!("{:x}", h.finalize())
}

/// Legacy single-node SpektraFilm preview (`/v1/darkroom/preview`).
pub async fn render_darkroom_preview(
    gpu: &Gpu,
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
    let key = hash_key(&[&canonical, &max_edge.to_string(), ext]);
    let (img_cache, meta_cache) =
        cache_paths(&gpu.cache_dir, &format!("darkroom/{}", asset.id), &key, ext);
    if let Some(hit) = read_cached(&img_cache, &meta_cache, content_type) {
        return Ok(hit);
    }
    let source = gpu.source_for(asset)?;
    let path = format!("/v1/darkroom/preview?max_edge={max_edge}&quality=90&fmt={ext}");
    let reply = gpu
        .multipart(
            &path,
            &[("params", canonical)],
            std::slice::from_ref(&source),
        )
        .await
        .map_err(|e| {
            MoraError::BadRequest(format!("darkroom preview failed on all GPU nodes ({e})"))
        })?;
    let mut outcome = reply.into_outcome("MISS");
    outcome.content_type = content_type.into();
    write_cached(&img_cache, &meta_cache, &outcome);
    Ok(outcome)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PipelineRequest {
    pub asset_id: String,
    /// Ordered stages; when omitted the asset's (virtual copy or active) recipe is used.
    #[serde(default)]
    pub stages: Option<Value>,
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default)]
    pub max_dim: Option<u32>,
    #[serde(default)]
    pub crop_x: Option<f64>,
    #[serde(default)]
    pub crop_y: Option<f64>,
    #[serde(default)]
    pub crop_size: Option<u32>,
    #[serde(default)]
    pub grain_seed: Option<i64>,
    /// Render quality (`fast` | `full`), passed through to the GPU node.
    #[serde(default)]
    pub quality: Option<Value>,
    /// Develop exactly this layer instead of the stack's darkroom source (RAW first).
    #[serde(default)]
    pub use_exact_asset: bool,
    /// Other GPU options (`format`, `jpeg_quality`, `frame_number`, …) are passed through.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

fn default_mode() -> String {
    "preview".into()
}

/// EXIF block used by the `film_frame` stage.
fn frame_metadata(asset: &Asset) -> Value {
    let camera = match (&asset.camera_make, &asset.camera_model) {
        (Some(make), Some(model)) if !model.starts_with(make.as_str()) => format!("{make} {model}"),
        (_, Some(model)) => model.clone(),
        (Some(make), None) => make.clone(),
        _ => String::new(),
    };
    let e = &asset.exif;
    json!({
        "camera": camera,
        "lens": e.get("lens"),
        "focal_length": e.get("focal_length"),
        "aperture": e.get("aperture"),
        "shutter": e.get("shutter"),
        "iso": e.get("iso"),
        "date": asset.taken_at.map(|t| t.format("%Y-%m-%d").to_string()),
    })
}

/// Resolve source layer, stages and EXIF; render on the GPU; cache by
/// `(source_asset_id, recipe_hash, mode)`.
pub async fn render_pipeline(gpu: &Gpu, req: &PipelineRequest) -> Result<RenderOutcome> {
    let db = &gpu.db;
    let asset = db.get_asset(&req.asset_id)?;
    let recipe = match &asset.recipe_id {
        Some(rid) => Some(db.get_recipe(rid)?),
        None => db
            .list_recipes_for_asset(&asset.id)?
            .into_iter()
            .find(|r| r.is_active),
    };
    let stages = req
        .stages
        .clone()
        .or_else(|| recipe.as_ref().map(|r| r.stages.clone()))
        .unwrap_or_else(|| json!([]));
    let grain_seed = req
        .grain_seed
        .or(recipe.as_ref().map(|r| r.grain_seed))
        .unwrap_or(42);
    // Virtual copies always develop from their recorded source layer.
    let source_asset = if req.use_exact_asset || asset.stack_role == "recipe" {
        db.physical_asset(&asset)?
    } else {
        db.darkroom_source(&asset.stack_id)?
    };
    let meta_asset = if source_asset.camera_model.is_some() {
        &source_asset
    } else {
        &asset
    };
    let metadata = frame_metadata(meta_asset);

    let mut body = json!({
        "stages": stages,
        "mode": req.mode,
        "max_dim": req.max_dim,
        "crop_x": req.crop_x,
        "crop_y": req.crop_y,
        "crop_size": req.crop_size,
        "grain_seed": grain_seed,
        "quality": req.quality,
        "exif": metadata,
    });
    if let Some(obj) = body.as_object_mut() {
        for (k, v) in &req.extra {
            obj.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    let canonical = body.to_string();
    let key = format!("{}_{}", hash_key(&[&canonical]), req.mode);
    let (img_cache, meta_cache) = cache_paths(
        &gpu.cache_dir,
        &format!("darkroom/{}", source_asset.id),
        &key,
        "bin",
    );
    if let Some(hit) = read_cached(&img_cache, &meta_cache, "image/jpeg") {
        return Ok(hit);
    }
    if gpu.read_only {
        return Err(MoraError::Forbidden(
            "read-only demo mode: this render is not in the cache".into(),
        ));
    }

    let mut fields: Vec<(&str, String)> = Vec::new();
    for (k, v) in body.as_object().into_iter().flatten() {
        match v {
            Value::Null => {}
            Value::String(s) => fields.push((k.as_str(), s.clone())),
            other => fields.push((k.as_str(), other.to_string())),
        }
    }
    let source = gpu.source_for(&source_asset)?;
    let reply = match gpu
        .multipart(
            "/v1/darkroom/pipeline",
            &fields,
            std::slice::from_ref(&source),
        )
        .await
    {
        Ok(r) => r,
        // No local GPU answered: metered Mora Cloud Compute, when enabled.
        Err(local) => match crate::cloud_client::cloud_render(gpu, &fields, &source).await {
            Some(r) => r?,
            None => return Err(local),
        },
    };
    let outcome = reply.into_outcome("MISS");
    write_cached(&img_cache, &meta_cache, &outcome);
    Ok(outcome)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ContactSheetRequest {
    /// `stock_compare` (1 photo × N stocks) or `roll` (N photos × 1 recipe).
    #[serde(default = "default_sheet_mode")]
    pub mode: String,
    #[serde(default)]
    pub asset_id: Option<String>,
    #[serde(default)]
    pub asset_ids: Vec<String>,
    #[serde(default)]
    pub album_id: Option<String>,
    #[serde(default)]
    pub trip_folder: Option<String>,
    #[serde(default)]
    pub vault_id: Option<String>,
    #[serde(default)]
    pub stocks: Vec<Value>,
    #[serde(default)]
    pub stages: Option<Value>,
    /// Anything else (`columns`, `title`, `max_dim`, …) is passed through.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

fn default_sheet_mode() -> String {
    "roll".into()
}

pub async fn render_contact_sheet(gpu: &Gpu, req: &ContactSheetRequest) -> Result<GpuReply> {
    let db = &gpu.db;
    let frame_ids: Vec<String> = if req.mode == "stock_compare" {
        let id = req
            .asset_id
            .clone()
            .or_else(|| req.asset_ids.first().cloned())
            .ok_or_else(|| MoraError::BadRequest("stock_compare needs asset_id".into()))?;
        vec![id]
    } else if !req.asset_ids.is_empty() {
        req.asset_ids.clone()
    } else if let Some(album) = &req.album_id {
        db.list_album_assets(album)?
            .into_iter()
            .map(|a| a.id)
            .collect()
    } else if let Some(trip) = &req.trip_folder {
        db.trip_cover_ids(trip, req.vault_id.as_deref())?
    } else {
        return Err(MoraError::BadRequest(
            "roll needs asset_ids, album_id or trip_folder".into(),
        ));
    };
    if frame_ids.is_empty() {
        return Err(MoraError::BadRequest("contact sheet has no frames".into()));
    }

    let mut sources = Vec::with_capacity(frame_ids.len());
    let mut frames = Vec::with_capacity(frame_ids.len());
    for id in &frame_ids {
        let asset = db.get_asset(id)?;
        let src = db.darkroom_source(&asset.stack_id)?;
        frames.push(
            json!({ "asset_id": id, "source_asset_id": src.id, "exif": frame_metadata(&src) }),
        );
        let mut s = gpu.source_for(&src)?;
        if s.gpu_path.is_none() && frame_ids.len() > 1 {
            // No shared mount: upload 1600px proxies instead of full originals.
            s.bytes = Some(get_or_render_thumbnail(gpu, &src, 1600, false).await?.bytes);
            s.filename = format!("{}.webp", src.id);
        }
        sources.push(s);
    }

    let mut fields: Vec<(&str, String)> = vec![
        ("type", req.mode.clone()),
        ("stocks", json!(req.stocks).to_string()),
        ("frames", json!(frames).to_string()),
    ];
    if let Some(stages) = &req.stages {
        fields.push(("stages", stages.to_string()));
    }
    for (k, v) in &req.extra {
        let v = match v {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        fields.push((k.as_str(), v));
    }
    gpu.multipart("/v1/darkroom/contact-sheet", &fields, &sources)
        .await
}

/// GET a preset LUT strip from the GPU once, then serve it from disk.
pub async fn preset_lut(gpu: &Gpu, stock: &str, query: &str) -> Result<RenderOutcome> {
    let safe: String = stock
        .chars()
        .chain(query.chars())
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let (data, meta) = cache_paths(&gpu.cache_dir, "luts", &safe, "bin");
    if let Some(hit) = read_cached(&data, &meta, "application/octet-stream") {
        return Ok(hit);
    }
    let q = if query.is_empty() {
        String::new()
    } else {
        format!("?{query}")
    };
    let reply = gpu
        .forward(
            reqwest::Method::GET,
            &format!("/v1/darkroom/preset-luts/{stock}{q}"),
            None,
            vec![],
        )
        .await?;
    if !(200..300).contains(&reply.status) {
        return Err(MoraError::BadRequest(format!(
            "GPU preset LUT {stock} returned HTTP {}: {}",
            reply.status,
            String::from_utf8_lossy(&reply.bytes)
        )));
    }
    let outcome = reply.into_outcome("MISS");
    write_cached(&data, &meta, &outcome);
    Ok(outcome)
}

// ---------------------------------------------------------------------------
// Vision
// ---------------------------------------------------------------------------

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

pub async fn analyze_asset_with_gpu(gpu: &Gpu, asset: &Asset) -> Result<Value> {
    // Send a 1080px WebP proxy for fast LAN transfer to GPU Vision
    let proxy = get_or_render_thumbnail(gpu, asset, 1080, false).await?;
    let source = Source {
        filename: "proxy.webp".into(),
        abs_path: None,
        gpu_path: None,
        bytes: Some(proxy.bytes),
    };
    let reply = gpu.multipart("/v1/vision/analyze", &[], &[source]).await?;
    let parsed: GpuVisionResponse = serde_json::from_slice(&reply.bytes)
        .map_err(|e| MoraError::BadRequest(format!("invalid vision JSON: {e}")))?;

    let auto_tags: Vec<String> = parsed.auto_tags.into_iter().map(|t| t.tag).collect();
    let detections: Vec<_> = parsed
        .faces
        .into_iter()
        .chain(parsed.pets)
        .map(|d| (d.kind, d.label, d.bbox, d.confidence, d.embedding))
        .collect();

    let saved_dets = gpu.db.store_vision_result(
        &asset.id,
        "siglip2-base-384",
        &parsed.embedding,
        &parsed.ocr_text,
        parsed.dominant_color.as_deref(),
        parsed.quality.as_ref().map(|q| q.overall),
        parsed
            .quality
            .as_ref()
            .map(|q| q.is_blurry)
            .unwrap_or(false),
        &auto_tags,
        &detections,
    )?;

    Ok(json!({
        "asset_id": asset.id,
        "embedding_dim": parsed.embedding.len(),
        "auto_tags": auto_tags,
        "detections": saved_dets.len(),
        "ocr_chars": parsed.ocr_text.len(),
        "elapsed_ms": parsed.elapsed_ms,
    }))
}

/// Shared by a GPU client's clones. Each endpoint can serve a different model.
#[derive(Clone, Default)]
pub struct TextEmbeddingCache(Arc<Mutex<VecDeque<TextEmbedding>>>);

struct TextEmbedding {
    endpoint: String,
    query: String,
    vector: Vec<f32>,
}

impl TextEmbeddingCache {
    fn get(&self, endpoint: &str, query: &str) -> Option<Vec<f32>> {
        let mut entries = self.0.lock().unwrap();
        let pos = entries
            .iter()
            .position(|e| e.endpoint == endpoint && e.query == query)?;
        let entry = entries.remove(pos)?;
        let vector = entry.vector.clone();
        entries.push_front(entry);
        Some(vector)
    }

    fn insert(&self, endpoint: String, query: &str, vector: &[f32]) {
        let mut entries = self.0.lock().unwrap();
        entries.retain(|e| e.endpoint != endpoint || e.query != query);
        entries.push_front(TextEmbedding {
            endpoint,
            query: query.to_owned(),
            vector: vector.to_vec(),
        });
        entries.truncate(256);
    }
}

#[derive(Deserialize)]
struct EmbedTextResponse {
    embedding: Vec<f32>,
}

pub async fn embed_text_with_gpu(gpu: &Gpu, query: &str) -> Option<Vec<f32>> {
    for node in gpu.nodes().ok()? {
        if let Some(vector) = gpu.text_embeddings.get(&node.endpoint_url, query) {
            tracing::debug!("text embedding cache hit");
            return Some(vector);
        }
        let url = format!("{}/v1/vision/embed-text", node.endpoint_url);
        if let Ok(resp) = gpu
            .authed(gpu.http.post(&url))
            .json(&json!({ "query": query }))
            .timeout(std::time::Duration::from_secs(15))
            .send()
            .await
            && resp.status().is_success()
            && let Ok(body) = resp.json::<EmbedTextResponse>().await
            && !body.embedding.is_empty()
        {
            gpu.text_embeddings
                .insert(node.endpoint_url, query, &body.embedding);
            return Some(body.embedding);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walk_skips_synology_junk_and_archive_siblings() {
        let dir = std::env::temp_dir().join(format!("mora-walk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for p in [
            "Albums/2024NZ/L1000310.DNG",
            "Albums/2024NZ/@eaDir/L1000310.DNG/SYNOPHOTO_THUMB_M.jpg",
            "Albums/2024NZ/._L1000310.DNG",
            "Edited_JPG/2024NZ/L1000310_edited.jpg",
            "RawDownload/x.dng",
            "#recycle/y.jpg",
            "Uploads/IMG_0001.MOV",
            "Uploads/@eaDir/IMG_0001.MOV/SYNOPHOTO_THUMB_M.jpg",
            "Uploads/.mora-upload-1.part",
        ] {
            let f = dir.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, b"x").unwrap();
        }
        let mut rels: Vec<String> = walk_media(&dir).into_iter().map(|w| w.rel).collect();
        rels.sort();
        assert_eq!(
            rels,
            vec![
                "Albums/2024NZ/L1000310.DNG",
                "Edited_JPG/2024NZ/L1000310_edited.jpg",
                "Uploads/IMG_0001.MOV"
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
