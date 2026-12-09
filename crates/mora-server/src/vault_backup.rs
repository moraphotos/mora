//! Mora Vault v1: zero-knowledge encrypted backup of physical originals to any
//! S3-compatible bucket.
//!
//! * Repo master key: 256 random bits in `<db_dir>/.mora-vault.key` (0600), shown once as the Recovery Kit.
//! * Packs: immutable `packs/{pack_id_hex}.mvpack`, ≤ 64 MiB of plaintext (file bytes back to back),
//!   sealed as 1 MiB AES-256-GCM chunks. Pack key = HKDF-SHA-256(master, salt "mora-vault-v1-pack",
//!   info pack_id); nonce = chunk index as 12-byte big-endian; AAD = "mora-vault-v1" ‖ pack_id ‖
//!   chunk_idx (u64 BE) ‖ plaintext_len (u32 BE). Chunk i sits at byte i × (1 MiB + 16).
//! * Manifest: the full file list (paths, sizes, SHA-256, segments) sealed the same way under
//!   salt "mora-vault-v1-manifest", uploaded after every pack is verified, then
//!   `manifests/latest.json` (plaintext pointer, no file data) is written last.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use axum::Json;
use axum::extract::State;
use hkdf::Hkdf;
use mora_core::{BackupFile, MoraDb, MoraError, Result};
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;

use crate::crypto::{self, hex, random_bytes};
use crate::s3::S3;
use crate::{ApiResult, AppState};

pub const CHUNK: usize = 1 << 20;
pub const PACK_TARGET: usize = 64 << 20;
const TAG: usize = 16;
const AAD_PREFIX: &[u8] = b"mora-vault-v1";
const PACK_SALT: &[u8] = b"mora-vault-v1-pack";
const MANIFEST_SALT: &[u8] = b"mora-vault-v1-manifest";
const CONFIG: &str = "vault_backup";
const STATE: &str = "vault_backup_state";

// ---------------------------------------------------------------------------
// Crypto
// ---------------------------------------------------------------------------

fn derive(master: &[u8; 32], salt: &[u8], id: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    Hkdf::<Sha256>::new(Some(salt), master)
        .expand(id, &mut out)
        .expect("32-byte HKDF output");
    out
}

fn nonce(idx: u64) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[4..].copy_from_slice(&idx.to_be_bytes());
    n
}

fn aad(id: &[u8], idx: u64, len: usize) -> Vec<u8> {
    [
        AAD_PREFIX,
        id,
        &idx.to_be_bytes(),
        &(len as u32).to_be_bytes(),
    ]
    .concat()
}

/// Seal `plaintext` as consecutive 1 MiB chunks bound to `id`.
pub fn seal_object(master: &[u8; 32], salt: &[u8], id: &[u8], plaintext: &[u8]) -> Vec<u8> {
    let cipher = Aes256Gcm::new((&derive(master, salt, id)).into());
    let mut out = Vec::with_capacity(plaintext.len() + plaintext.len().div_ceil(CHUNK) * TAG);
    for (i, chunk) in plaintext.chunks(CHUNK).enumerate() {
        let i = i as u64;
        let ct = cipher
            .encrypt(
                Nonce::from_slice(&nonce(i)),
                Payload {
                    msg: chunk,
                    aad: &aad(id, i, chunk.len()),
                },
            )
            .expect("AES-GCM encrypt");
        out.extend_from_slice(&ct);
    }
    out
}

/// Open consecutive sealed chunks starting at chunk index `first`.
pub fn open_chunks(
    master: &[u8; 32],
    salt: &[u8],
    id: &[u8],
    sealed: &[u8],
    first: u64,
) -> Result<Vec<u8>> {
    let cipher = Aes256Gcm::new((&derive(master, salt, id)).into());
    let mut out = Vec::with_capacity(sealed.len());
    for (i, ct) in sealed.chunks(CHUNK + TAG).enumerate() {
        let idx = first + i as u64;
        if ct.len() <= TAG {
            return Err(MoraError::BadRequest("truncated vault chunk".into()));
        }
        let pt = cipher
            .decrypt(
                Nonce::from_slice(&nonce(idx)),
                Payload {
                    msg: ct,
                    aad: &aad(id, idx, ct.len() - TAG),
                },
            )
            .map_err(|_| {
                MoraError::BadRequest(format!(
                    "vault chunk {idx} failed authentication (wrong key or tampered data)"
                ))
            })?;
        out.extend_from_slice(&pt);
    }
    Ok(out)
}

fn unhex(s: &str) -> Result<Vec<u8>> {
    (0..s.len())
        .step_by(2)
        .map(|i| {
            s.get(i..i + 2)
                .and_then(|b| u8::from_str_radix(b, 16).ok())
                .ok_or_else(|| MoraError::BadRequest(format!("invalid hex id {s}")))
        })
        .collect()
}

pub fn key_id(master: &[u8; 32]) -> String {
    hex(&Sha256::digest(master))[..16].to_string()
}

// ---------------------------------------------------------------------------
// Manifest
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    pub manifest_id: String,
    pub created_at: String,
    /// `vault_id -> vault name` (restore folder names).
    pub vaults: HashMap<String, String>,
    pub files: Vec<BackupFile>,
}

#[derive(Serialize, Deserialize)]
struct Segment {
    pack_id: String,
    offset: u64,
    length: u64,
}

fn segments(f: &BackupFile) -> Result<Vec<Segment>> {
    Ok(serde_json::from_value(f.segments.clone())?)
}

fn obj(prefix: &str, key: &str) -> String {
    let p = prefix.trim_matches('/');
    if p.is_empty() {
        key.to_string()
    } else {
        format!("{p}/{key}")
    }
}

/// Fetch and decrypt the manifest `manifests/latest.json` points at.
pub async fn fetch_manifest(s3: &S3, prefix: &str, master: &[u8; 32]) -> Result<Manifest> {
    let pointer: Value =
        serde_json::from_slice(&s3.get(&obj(prefix, "manifests/latest.json"), None).await?)?;
    let key = pointer["manifest"]
        .as_str()
        .ok_or_else(|| MoraError::BadRequest("latest.json has no manifest".into()))?;
    let id = unhex(pointer["manifest_id"].as_str().unwrap_or(""))?;
    let sealed = s3.get(&obj(prefix, key), None).await?;
    let plain = open_chunks(master, MANIFEST_SALT, &id, &sealed, 0)?;
    Ok(serde_json::from_slice(&plain)?)
}

/// Download one file's segments with ranged GETs and decrypt them.
pub async fn fetch_file(
    s3: &S3,
    prefix: &str,
    master: &[u8; 32],
    f: &BackupFile,
) -> Result<(Vec<u8>, u64)> {
    let mut out = Vec::with_capacity(f.size.max(0) as usize);
    let mut downloaded = 0u64;
    for seg in segments(f)? {
        if seg.length == 0 {
            continue;
        }
        let first = seg.offset / CHUNK as u64;
        let last = (seg.offset + seg.length - 1) / CHUNK as u64;
        let span = (CHUNK + TAG) as u64;
        let sealed = s3
            .get(
                &obj(prefix, &format!("packs/{}.mvpack", seg.pack_id)),
                Some((first * span, (last + 1) * span - 1)),
            )
            .await?;
        downloaded += sealed.len() as u64;
        let plain = open_chunks(master, PACK_SALT, &unhex(&seg.pack_id)?, &sealed, first)?;
        let start = (seg.offset - first * CHUNK as u64) as usize;
        let piece = plain
            .get(start..start + seg.length as usize)
            .ok_or_else(|| MoraError::BadRequest("pack range shorter than manifest says".into()))?;
        out.extend_from_slice(piece);
    }
    Ok((out, downloaded))
}

// ---------------------------------------------------------------------------
// Config & state
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct TargetConfig {
    pub endpoint_url: String,
    #[serde(default)]
    pub region: String,
    pub bucket: String,
    pub access_key_id: String,
    pub secret_enc: String,
    #[serde(default)]
    pub secret_hint: String,
    #[serde(default)]
    pub storage_class: String,
    #[serde(default)]
    pub prefix: String,
    /// `manual` | `mora_cloud`
    #[serde(default)]
    pub source: String,
}

pub fn load_target(db: &MoraDb) -> Result<Option<TargetConfig>> {
    Ok(db
        .get_setting(CONFIG)?
        .and_then(|v| serde_json::from_value(v).ok()))
}

pub fn save_target(db: &MoraDb, cfg: &TargetConfig) -> Result<()> {
    db.put_setting(CONFIG, &serde_json::to_value(cfg)?)
}

fn s3_for(state: &AppState, cfg: &TargetConfig) -> Result<S3> {
    S3::new(
        &cfg.endpoint_url,
        &cfg.region,
        &cfg.bucket,
        &cfg.access_key_id,
        &state.gpu.secrets.open(&cfg.secret_enc)?,
        state.http.clone(),
    )
}

#[derive(Serialize, Clone, Default)]
pub struct Progress {
    pub running: bool,
    pub phase: String,
    pub files_total: u64,
    pub files_done: u64,
    pub bytes_total: u64,
    pub bytes_done: u64,
    pub packs_uploaded: u64,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Default)]
pub struct Backup {
    progress: Mutex<Progress>,
}

impl Backup {
    fn update(&self, f: impl FnOnce(&mut Progress)) {
        f(&mut self.progress.lock().unwrap());
    }

    fn snapshot(&self) -> Progress {
        self.progress.lock().unwrap().clone()
    }
}

fn key_path(state: &AppState) -> PathBuf {
    state.data_dir.join(".mora-vault.key")
}

fn master_key(state: &AppState) -> Result<[u8; 32]> {
    crypto::read_key_file(&key_path(state))?.ok_or_else(|| {
        MoraError::BadRequest("no Vault key yet: POST /api/v1/vault-backup/init-key".into())
    })
}

// ---------------------------------------------------------------------------
// Sync
// ---------------------------------------------------------------------------

struct Pack {
    id: [u8; 32],
    buf: Vec<u8>,
}

impl Pack {
    fn new() -> Self {
        Self {
            id: random_bytes::<32>(),
            buf: Vec::with_capacity(PACK_TARGET),
        }
    }
}

async fn upload_pack(
    s3: &S3,
    cfg: &TargetConfig,
    master: &[u8; 32],
    pack: Pack,
) -> Result<(String, i64, i64)> {
    let id_hex = hex(&pack.id);
    let plain_len = pack.buf.len() as i64;
    let master = *master;
    let sealed =
        tokio::task::spawn_blocking(move || seal_object(&master, PACK_SALT, &pack.id, &pack.buf))
            .await
            .map_err(|e| MoraError::BadRequest(e.to_string()))?;
    let cipher_len = sealed.len() as u64;
    let key = obj(&cfg.prefix, &format!("packs/{id_hex}.mvpack"));
    s3.put(&key, sealed, Some(&cfg.storage_class)).await?;
    match s3.head(&key).await? {
        Some(n) if n == cipher_len => Ok((id_hex, plain_len, cipher_len as i64)),
        other => Err(MoraError::BadRequest(format!(
            "pack {id_hex} verification failed: expected {cipher_len} bytes, bucket has {other:?}"
        ))),
    }
}

async fn run_sync(state: &AppState) -> Result<Value> {
    let backup = &state.backup;
    let cfg = load_target(&state.db)?
        .ok_or_else(|| MoraError::BadRequest("configure a backup target first".into()))?;
    let master = master_key(state)?;
    let s3 = s3_for(state, &cfg)?;

    backup.update(|p| p.phase = "planning".into());
    let index = state.db.backup_index()?;
    let todo: Vec<_> = state
        .db
        .backup_candidates()?
        .into_iter()
        .filter(|c| index.get(&c.file_key()) != Some(&(c.size, c.mtime_ms)))
        .collect();
    backup.update(|p| {
        p.phase = "uploading".into();
        p.files_total = todo.len() as u64;
        p.bytes_total = todo.iter().map(|c| c.size.max(0) as u64).sum();
    });
    if todo.is_empty() {
        return Ok(json!({ "files": 0, "packs": 0 }));
    }

    let mut pack = Pack::new();
    let mut new_packs = Vec::new();
    let mut new_files = Vec::new();
    let mut skipped = 0u64;
    for c in &todo {
        let path = Path::new(&c.root_path).join(&c.rel_path);
        let Ok(mut file) = tokio::fs::File::open(&path).await else {
            skipped += 1;
            backup.update(|p| p.files_done += 1);
            continue;
        };
        let mut hasher = Sha256::new();
        let mut segs = Vec::new();
        let mut seg_start = pack.buf.len();
        let mut size = 0u64;
        loop {
            let at = pack.buf.len();
            let want = (PACK_TARGET - at).min(CHUNK);
            pack.buf.resize(at + want, 0);
            let n = file
                .read(&mut pack.buf[at..])
                .await
                .map_err(|e| MoraError::BadRequest(format!("read {}: {e}", path.display())))?;
            pack.buf.truncate(at + n);
            if n == 0 {
                break;
            }
            hasher.update(&pack.buf[at..]);
            size += n as u64;
            backup.update(|p| p.bytes_done += n as u64);
            if pack.buf.len() == PACK_TARGET {
                segs.push(json!({ "pack_id": hex(&pack.id), "offset": seg_start, "length": PACK_TARGET - seg_start }));
                let full = std::mem::replace(&mut pack, Pack::new());
                new_packs.push(upload_pack(&s3, &cfg, &master, full).await?);
                backup.update(|p| p.packs_uploaded += 1);
                seg_start = 0;
            }
        }
        if pack.buf.len() > seg_start {
            segs.push(json!({ "pack_id": hex(&pack.id), "offset": seg_start, "length": pack.buf.len() - seg_start }));
        }
        new_files.push(BackupFile {
            vault_id: c.vault_id.clone(),
            rel_path: c.rel_path.clone(),
            size: size as i64,
            mtime_ms: c.mtime_ms,
            sha256: hex(&hasher.finalize()),
            taken_at: c.taken_at.clone(),
            segments: Value::Array(segs),
        });
        backup.update(|p| p.files_done += 1);
    }
    if !pack.buf.is_empty() {
        new_packs.push(upload_pack(&s3, &cfg, &master, pack).await?);
        backup.update(|p| p.packs_uploaded += 1);
    }

    // Manifest = everything already backed up + this run, written last.
    backup.update(|p| p.phase = "manifest".into());
    let replaced: std::collections::HashSet<String> = new_files
        .iter()
        .map(|f| format!("{}/{}", f.vault_id, f.rel_path))
        .collect();
    let mut files: Vec<BackupFile> = state
        .db
        .backup_files()?
        .into_iter()
        .filter(|f| !replaced.contains(&format!("{}/{}", f.vault_id, f.rel_path)))
        .collect();
    files.extend(new_files.iter().cloned());
    let manifest_id = random_bytes::<16>();
    let created_at = chrono::Utc::now();
    let manifest = Manifest {
        version: 1,
        manifest_id: hex(&manifest_id),
        created_at: created_at.to_rfc3339(),
        vaults: state
            .db
            .list_vaults()?
            .into_iter()
            .map(|v| (v.id, v.name))
            .collect(),
        files,
    };
    let plain = serde_json::to_vec(&manifest)?;
    let sealed = seal_object(&master, MANIFEST_SALT, &manifest_id, &plain);
    let sealed_len = sealed.len() as u64;
    let manifest_key = format!(
        "manifests/{}-{}.mvmanifest",
        created_at.format("%Y%m%dT%H%M%SZ"),
        manifest.manifest_id
    );
    s3.put(&obj(&cfg.prefix, &manifest_key), sealed, None)
        .await?;
    if s3.head(&obj(&cfg.prefix, &manifest_key)).await? != Some(sealed_len) {
        return Err(MoraError::BadRequest("manifest verification failed".into()));
    }
    let pointer = json!({
        "version": 1,
        "manifest": manifest_key,
        "manifest_id": manifest.manifest_id,
        "created_at": manifest.created_at,
        "key_id": key_id(&master),
    });
    s3.put(
        &obj(&cfg.prefix, "manifests/latest.json"),
        serde_json::to_vec(&pointer)?,
        None,
    )
    .await?;

    state.db.commit_backup(&new_files, &new_packs)?;
    let mut st = state.db.get_setting(STATE)?.unwrap_or_else(|| json!({}));
    st["manifests"] = json!(st["manifests"].as_u64().unwrap_or(0) + 1);
    st["last_manifest"] = json!(manifest_key);
    state.db.put_setting(STATE, &st)?;
    Ok(json!({ "files": new_files.len(), "packs": new_packs.len(), "skipped_missing": skipped }))
}

// ---------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------

fn config_view(state: &AppState, cfg: Option<&TargetConfig>) -> Value {
    let key = crypto::read_key_file(&key_path(state)).ok().flatten();
    json!({
        "configured": cfg.is_some(),
        "endpoint_url": cfg.map(|c| c.endpoint_url.clone()),
        "region": cfg.map(|c| c.region.clone()),
        "bucket": cfg.map(|c| c.bucket.clone()),
        "access_key_id": cfg.map(|c| c.access_key_id.clone()),
        "storage_class": cfg.map(|c| c.storage_class.clone()),
        "prefix": cfg.map(|c| c.prefix.clone()),
        "source": cfg.map(|c| c.source.clone()),
        "has_secret": cfg.is_some(),
        "secret_hint": cfg.map(|c| c.secret_hint.clone()),
        "has_key": key.is_some(),
        "key_id": key.as_ref().map(key_id),
    })
}

pub async fn get_config(State(state): State<AppState>) -> ApiResult<Value> {
    Ok(Json(config_view(&state, load_target(&state.db)?.as_ref())))
}

#[derive(Deserialize)]
pub struct PutConfigBody {
    pub endpoint_url: String,
    #[serde(default)]
    pub region: Option<String>,
    pub bucket: String,
    pub access_key_id: String,
    /// Omitted: keep the stored secret.
    #[serde(default)]
    pub secret_access_key: Option<String>,
    #[serde(default)]
    pub storage_class: Option<String>,
    #[serde(default)]
    pub prefix: Option<String>,
}

/// Merge a target into the stored config (sealing the secret).
pub fn apply_target(state: &AppState, body: PutConfigBody, source: &str) -> Result<TargetConfig> {
    let old = load_target(&state.db)?;
    let (secret_enc, secret_hint) = match body.secret_access_key.filter(|s| !s.trim().is_empty()) {
        Some(s) => (state.gpu.secrets.seal(s.trim())?, crypto::key_hint(&s)),
        None => old
            .map(|o| (o.secret_enc, o.secret_hint))
            .ok_or_else(|| MoraError::BadRequest("secret_access_key is required".into()))?,
    };
    let cfg = TargetConfig {
        endpoint_url: body.endpoint_url.trim().trim_end_matches('/').to_string(),
        region: body.region.unwrap_or_default().trim().to_string(),
        bucket: body.bucket.trim().to_string(),
        access_key_id: body.access_key_id.trim().to_string(),
        secret_enc,
        secret_hint,
        storage_class: body
            .storage_class
            .unwrap_or_default()
            .trim()
            .to_ascii_uppercase(),
        prefix: body
            .prefix
            .unwrap_or_default()
            .trim_matches('/')
            .to_string(),
        source: source.into(),
    };
    // Fail fast on a malformed endpoint.
    S3::new(
        &cfg.endpoint_url,
        &cfg.region,
        &cfg.bucket,
        "",
        "",
        state.http.clone(),
    )?;
    save_target(&state.db, &cfg)?;
    Ok(cfg)
}

pub async fn put_config(
    State(state): State<AppState>,
    Json(body): Json<PutConfigBody>,
) -> ApiResult<Value> {
    let cfg = apply_target(&state, body, "manual")?;
    Ok(Json(config_view(&state, Some(&cfg))))
}

#[derive(Deserialize, Default)]
pub struct InitKeyBody {
    /// Base64 key from an existing Recovery Kit; omitted = generate.
    #[serde(default)]
    import_key: Option<String>,
}

/// Create (or import) the Vault master key and return the Recovery Kit — once.
pub async fn init_key(
    State(state): State<AppState>,
    body: Option<Json<InitKeyBody>>,
) -> ApiResult<Value> {
    let path = key_path(&state);
    if crypto::read_key_file(&path)?.is_some() {
        return Err(MoraError::Conflict(
            "a Vault key already exists and is never replaced (existing backups need it)".into(),
        )
        .into());
    }
    let imported = body
        .and_then(|b| b.0.import_key)
        .filter(|k| !k.trim().is_empty());
    let key = match &imported {
        Some(k) => crypto::parse_key(k)?,
        None => random_bytes::<32>(),
    };
    crypto::write_key_file(&path, &key)?;
    Ok(Json(json!({
        "recovery_key": crypto::b64(&key),
        "key_id": key_id(&key),
        "imported": imported.is_some(),
        "created_at": chrono::Utc::now(),
        "instructions": "Mora Vault Recovery Kit. Print or store this key offline. Mora never sees it and cannot recover it. \
                         With this key and your bucket credentials, `mora vault-restore --key <key> --endpoint <url> --bucket <name> --out <dir>` rebuilds your library on any machine.",
    })))
}

pub async fn sync(State(state): State<AppState>) -> ApiResult<Value> {
    {
        let mut p = state.backup.progress.lock().unwrap();
        if p.running {
            return Err(MoraError::Conflict("a backup is already running".into()).into());
        }
        *p = Progress {
            running: true,
            phase: "starting".into(),
            started_at: Some(chrono::Utc::now().to_rfc3339()),
            ..Default::default()
        };
    }
    // Fail fast on missing key / target before going to the background.
    if let Err(e) = master_key(&state).and_then(|_| {
        load_target(&state.db)?
            .ok_or_else(|| MoraError::BadRequest("configure a backup target first".into()))
    }) {
        state.backup.update(|p| p.running = false);
        return Err(e.into());
    }
    let bg = state.clone();
    tokio::spawn(async move {
        let result = run_sync(&bg).await;
        let now = chrono::Utc::now().to_rfc3339();
        if result.is_ok() {
            let mut st = bg
                .db
                .get_setting(STATE)
                .ok()
                .flatten()
                .unwrap_or_else(|| json!({}));
            st["last_sync_at"] = json!(now);
            let _ = bg.db.put_setting(STATE, &st);
        }
        bg.backup.update(|p| {
            p.running = false;
            p.finished_at = Some(now);
            match result {
                Ok(_) => p.phase = "done".into(),
                Err(e) => {
                    p.phase = "failed".into();
                    p.last_error = Some(e.to_string());
                }
            }
        });
    });
    Ok(Json(
        json!({ "started": true, "progress": state.backup.snapshot() }),
    ))
}

fn size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else {
        format!("{:.0} MB", (b / 1e6).ceil())
    }
}

fn plural(n: u64, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

pub async fn status(State(state): State<AppState>) -> ApiResult<Value> {
    let stats = state.db.backup_stats()?;
    let st = state.db.get_setting(STATE)?.unwrap_or_else(|| json!({}));
    let p = state.backup.snapshot();
    let files = stats["files"].as_u64().unwrap_or(0);
    let packs = stats["packs"].as_u64().unwrap_or(0);
    let manifests = st["manifests"].as_u64().unwrap_or(0);
    let encrypted = stats["encrypted_bytes"].as_u64().unwrap_or(0);
    let years = match (stats["first_year"].as_str(), stats["last_year"].as_str()) {
        (Some(a), Some(b)) if a == b => format!(" from {a}"),
        (Some(a), Some(b)) => format!(" from {a}–{b}"),
        _ => String::new(),
    };
    let human = if p.running {
        format!(
            "Backing up {} of {} photos ({} of {})",
            p.files_done,
            p.files_total,
            size(p.bytes_done),
            size(p.bytes_total)
        )
    } else if files == 0 {
        "Nothing backed up yet".into()
    } else {
        format!(
            "{}{years} backed up · {} · {}",
            plural(files, "photo"),
            plural(packs, "encrypted pack"),
            size(encrypted)
        )
    };
    Ok(Json(json!({
        "human": human,
        "progress": p,
        "backed_up": stats,
        "last_sync_at": st["last_sync_at"],
        "remote_visibility": {
            "blobs": packs + manifests + u64::from(manifests > 0),
            "encrypted_bytes": encrypted,
            "filenames_visible": 0,
            "thumbnails_visible": 0,
        },
    })))
}

/// Recovery Drill: restore one random file from the bucket with the local key and verify it.
pub async fn drill(State(state): State<AppState>) -> ApiResult<Value> {
    let t0 = Instant::now();
    let cfg = load_target(&state.db)?
        .ok_or_else(|| MoraError::BadRequest("configure a backup target first".into()))?;
    let master = master_key(&state)?;
    let s3 = s3_for(&state, &cfg)?;
    let manifest = fetch_manifest(&s3, &cfg.prefix, &master).await?;
    let file = manifest
        .files
        .iter()
        .filter(|f| f.size > 0)
        .collect::<Vec<_>>()
        .choose(&mut rand::thread_rng())
        .map(|f| (*f).clone())
        .ok_or_else(|| MoraError::BadRequest("the backup has no files yet".into()))?;
    let (bytes, downloaded) = fetch_file(&s3, &cfg.prefix, &master, &file).await?;
    let sha = hex(&Sha256::digest(&bytes));
    let local = state
        .db
        .get_vault(&file.vault_id)
        .ok()
        .and_then(|v| v.root_path)
        .map(|root| Path::new(&root).join(&file.rel_path))
        .and_then(|p| std::fs::read(p).ok())
        .map(|b| hex(&Sha256::digest(&b)));
    let matches_manifest = sha == file.sha256;
    Ok(Json(json!({
        "ok": matches_manifest && local.as_ref().is_none_or(|l| *l == sha),
        "rel_path": file.rel_path,
        "size": file.size,
        "sha256": sha,
        "matches_manifest": matches_manifest,
        "matches_local": local.map(|l| l == sha),
        "bytes_downloaded": downloaded,
        "manifest_id": manifest.manifest_id,
        "elapsed_ms": t0.elapsed().as_millis(),
    })))
}

// ---------------------------------------------------------------------------
// Restore (CLI)
// ---------------------------------------------------------------------------

fn safe_join(out: &Path, parts: &[&str]) -> Option<PathBuf> {
    let mut p = out.to_path_buf();
    for part in parts {
        for c in Path::new(part).components() {
            match c {
                Component::Normal(s) => p.push(s),
                Component::CurDir => {}
                _ => return None,
            }
        }
    }
    Some(p)
}

/// Rebuild every file of the latest manifest under `out/<vault name>/<rel_path>`.
/// Each pack is downloaded once; every file is SHA-256 verified.
pub async fn restore(
    s3: &S3,
    prefix: &str,
    master: &[u8; 32],
    out: &Path,
    log: impl Fn(&str),
) -> Result<(usize, u64)> {
    let manifest = fetch_manifest(s3, prefix, master).await?;
    log(&format!(
        "Manifest {} ({}): {} files",
        manifest.manifest_id,
        manifest.created_at,
        manifest.files.len()
    ));
    // pack -> [(file index, file offset, pack offset, length)]
    let mut by_pack: HashMap<String, Vec<(usize, u64, u64, u64)>> = HashMap::new();
    let mut targets = Vec::new();
    for (i, f) in manifest.files.iter().enumerate() {
        let vault = manifest
            .vaults
            .get(&f.vault_id)
            .cloned()
            .unwrap_or_else(|| f.vault_id.clone())
            .replace(['/', '\\'], "_");
        let path = safe_join(out, &[&vault, &f.rel_path]).ok_or_else(|| {
            MoraError::BadRequest(format!("unsafe path in manifest: {}", f.rel_path))
        })?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| MoraError::BadRequest(format!("mkdir {}: {e}", dir.display())))?;
        }
        let file = std::fs::File::create(&path)
            .map_err(|e| MoraError::BadRequest(format!("create {}: {e}", path.display())))?;
        file.set_len(f.size.max(0) as u64)
            .map_err(|e| MoraError::BadRequest(e.to_string()))?;
        let mut at = 0u64;
        for s in segments(f)? {
            by_pack
                .entry(s.pack_id)
                .or_default()
                .push((i, at, s.offset, s.length));
            at += s.length;
        }
        targets.push(path);
    }
    let total = by_pack.len();
    for (n, (pack_id, pieces)) in by_pack.into_iter().enumerate() {
        let sealed = s3
            .get(&obj(prefix, &format!("packs/{pack_id}.mvpack")), None)
            .await?;
        let plain = open_chunks(master, PACK_SALT, &unhex(&pack_id)?, &sealed, 0)?;
        for (i, file_off, pack_off, len) in pieces {
            use std::io::{Seek, SeekFrom, Write};
            let piece = plain
                .get(pack_off as usize..(pack_off + len) as usize)
                .ok_or_else(|| MoraError::BadRequest(format!("pack {pack_id} is short")))?;
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .open(&targets[i])
                .map_err(|e| MoraError::BadRequest(e.to_string()))?;
            f.seek(SeekFrom::Start(file_off))
                .and_then(|_| f.write_all(piece))
                .map_err(|e| MoraError::BadRequest(e.to_string()))?;
        }
        log(&format!("pack {}/{total} restored", n + 1));
    }
    let mut bytes = 0u64;
    for (f, path) in manifest.files.iter().zip(&targets) {
        let data = std::fs::read(path).map_err(|e| MoraError::BadRequest(e.to_string()))?;
        if hex(&Sha256::digest(&data)) != f.sha256 {
            return Err(MoraError::BadRequest(format!(
                "checksum mismatch for {}",
                path.display()
            )));
        }
        bytes += data.len() as u64;
    }
    Ok((manifest.files.len(), bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_roundtrip_ranges_and_tamper_detection() {
        let master = random_bytes::<32>();
        let id = random_bytes::<32>();
        let plain: Vec<u8> = (0..(CHUNK * 2 + 12_345))
            .map(|i| (i * 31 % 251) as u8)
            .collect();
        let sealed = seal_object(&master, PACK_SALT, &id, &plain);
        assert_eq!(sealed.len(), plain.len() + 3 * TAG);
        assert_eq!(
            open_chunks(&master, PACK_SALT, &id, &sealed, 0).unwrap(),
            plain
        );

        // Ranged read of chunks 1..=2 only, as the drill does.
        let span = CHUNK + TAG;
        let tail = open_chunks(&master, PACK_SALT, &id, &sealed[span..], 1).unwrap();
        assert_eq!(tail, plain[CHUNK..]);

        // Wrong key, wrong pack id, chunk reorder and bit flips all fail.
        assert!(open_chunks(&random_bytes::<32>(), PACK_SALT, &id, &sealed, 0).is_err());
        assert!(open_chunks(&master, PACK_SALT, &random_bytes::<32>(), &sealed, 0).is_err());
        assert!(open_chunks(&master, PACK_SALT, &id, &sealed[span..], 0).is_err());
        assert!(open_chunks(&master, MANIFEST_SALT, &id, &sealed, 0).is_err());
        let mut bad = sealed.clone();
        bad[10] ^= 1;
        assert!(open_chunks(&master, PACK_SALT, &id, &bad, 0).is_err());
    }

    #[test]
    fn restore_paths_cannot_escape_the_output_dir() {
        let out = Path::new("/restore");
        assert_eq!(
            safe_join(out, &["Family", "Albums/2024NZ/a.dng"]).unwrap(),
            Path::new("/restore/Family/Albums/2024NZ/a.dng")
        );
        assert!(safe_join(out, &["Family", "../../etc/passwd"]).is_none());
        assert!(safe_join(out, &["Family", "/etc/passwd"]).is_none());
    }
}
