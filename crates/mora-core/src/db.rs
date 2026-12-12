use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::error::{MoraError, Result};
use crate::models::{
    API_TOKEN_SCOPES, ApiTokenInfo, LibraryCounts, AiConfigRecord, Album, Asset, AssetDetection, AssetPatch, AuditEntry, BackupFile,
    ClaimJobsRequest, ComputeNode, CurationRun, EntityCluster, FORBIDDEN_PLUGIN_SCOPES, Invite,
    Job, JobStatus, MapPoint, MergeSuggestion, NewJob, NewReviewProposal, PLUGIN_PROTOCOL_VERSION,
    PluginManifest, PluginRecord, ProposalStatus, Recipe, RecipeNode, ReviewProposal, ScannedFile,
    SearchFacets, SharedLink, StackDetail, StackLayer, StackStats, SystemStats, TimelineItem,
    TrashSummary, User, Vault, VaultKind, VaultMember, VaultRole, WebhookEndpoint, ALBUM_SORT_ORDERS,
};
use crate::stack::{self, COVER_ORDER_SQL, SOURCE_ORDER_SQL, StackInput};

mod albums;
mod discovery;
mod duplicates;
mod places;
mod search;

/// Vision detector tuple (kind, label, bounding box, confidence, embedding).
pub type VisionDetection = (String, String, [f64; 4], f64, Vec<f32>);

type FolderAlbums = HashMap<(String, String), Vec<String>>;

pub const TRASH_RETENTION_DAYS: i64 = 30;
pub const SYSTEM_ACTOR: &str = "system";

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY,
    email TEXT NOT NULL UNIQUE,
    display_name TEXT NOT NULL,
    role_label TEXT NOT NULL DEFAULT 'member',
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS vaults (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('personal', 'shared')),
    root_path TEXT,
    read_only_fs INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS vault_members (
    vault_id TEXT NOT NULL REFERENCES vaults(id) ON DELETE CASCADE,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK(role IN ('owner', 'co_admin', 'editor', 'viewer')),
    show_in_timeline INTEGER NOT NULL DEFAULT 1,
    joined_at TEXT NOT NULL,
    PRIMARY KEY (vault_id, user_id)
);

CREATE TABLE IF NOT EXISTS assets (
    id TEXT PRIMARY KEY,
    vault_id TEXT NOT NULL REFERENCES vaults(id) ON DELETE CASCADE,
    uploaded_by_user_id TEXT NOT NULL REFERENCES users(id),
    rel_path TEXT NOT NULL,
    sha256 TEXT,
    mime_type TEXT NOT NULL,
    media_type TEXT NOT NULL DEFAULT 'image',
    width INTEGER,
    height INTEGER,
    camera_make TEXT,
    camera_model TEXT,
    exif_json TEXT NOT NULL DEFAULT '{}',
    latitude REAL,
    longitude REAL,
    is_favorite INTEGER NOT NULL DEFAULT 0,
    is_archived INTEGER NOT NULL DEFAULT 0,
    rating INTEGER NOT NULL DEFAULT 0,
    caption TEXT NOT NULL DEFAULT '',
    ocr_text TEXT NOT NULL DEFAULT '',
    dominant_color TEXT,
    quality_score REAL,
    is_blurry INTEGER NOT NULL DEFAULT 0,
    vision_indexed_at TEXT,
    taken_at TEXT,
    trashed_at TEXT,
    trashed_by_user_id TEXT REFERENCES users(id),
    trash_reason TEXT,
    created_at TEXT NOT NULL,
    UNIQUE(vault_id, rel_path)
);

CREATE INDEX IF NOT EXISTS idx_assets_vault_trashed ON assets(vault_id, trashed_at);
CREATE INDEX IF NOT EXISTS idx_assets_fav ON assets(is_favorite, trashed_at);
CREATE INDEX IF NOT EXISTS idx_assets_gps ON assets(latitude, longitude);

CREATE TABLE IF NOT EXISTS asset_tags (
    asset_id TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    tag TEXT NOT NULL,
    source TEXT NOT NULL DEFAULT 'user',
    created_at TEXT NOT NULL,
    PRIMARY KEY (asset_id, tag)
);

CREATE INDEX IF NOT EXISTS idx_asset_tags_tag ON asset_tags(tag);

CREATE VIRTUAL TABLE IF NOT EXISTS assets_fts USING fts5(
    asset_id UNINDEXED,
    rel_path,
    caption,
    ocr_text,
    camera_model,
    tags_text
);

CREATE TABLE IF NOT EXISTS asset_embeddings (
    asset_id TEXT PRIMARY KEY REFERENCES assets(id) ON DELETE CASCADE,
    model_name TEXT NOT NULL,
    dim INTEGER NOT NULL,
    vector_blob BLOB NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS albums (
    id TEXT PRIMARY KEY,
    vault_id TEXT REFERENCES vaults(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    cover_asset_id TEXT REFERENCES assets(id) ON DELETE SET NULL,
    created_by_user_id TEXT NOT NULL REFERENCES users(id),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS album_assets (
    album_id TEXT NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
    asset_id TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    added_at TEXT NOT NULL,
    PRIMARY KEY (album_id, asset_id)
);

CREATE TABLE IF NOT EXISTS shared_links (
    id TEXT PRIMARY KEY,
    token TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL,
    album_id TEXT REFERENCES albums(id) ON DELETE CASCADE,
    asset_id TEXT REFERENCES assets(id) ON DELETE CASCADE,
    allow_download INTEGER NOT NULL DEFAULT 1,
    expires_at TEXT,
    created_by_user_id TEXT NOT NULL REFERENCES users(id),
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS entities (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK(kind IN ('person', 'pet')),
    species TEXT NOT NULL DEFAULT 'human',
    name TEXT,
    cover_detection_id TEXT,
    centroid_blob BLOB,
    hidden INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS asset_detections (
    id TEXT PRIMARY KEY,
    asset_id TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    entity_id TEXT REFERENCES entities(id) ON DELETE SET NULL,
    kind TEXT NOT NULL,
    label TEXT NOT NULL,
    bbox_x1 REAL NOT NULL,
    bbox_y1 REAL NOT NULL,
    bbox_x2 REAL NOT NULL,
    bbox_y2 REAL NOT NULL,
    confidence REAL NOT NULL,
    embedding_blob BLOB,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_detections_asset ON asset_detections(asset_id);
CREATE INDEX IF NOT EXISTS idx_detections_entity ON asset_detections(entity_id);

CREATE TABLE IF NOT EXISTS recipes (
    id TEXT PRIMARY KEY,
    asset_id TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    is_active INTEGER NOT NULL DEFAULT 1,
    nodes_json TEXT NOT NULL,
    created_by_user_id TEXT NOT NULL REFERENCES users(id),
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS plugins (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    version TEXT NOT NULL,
    protocol_version TEXT NOT NULL,
    license TEXT NOT NULL,
    author TEXT NOT NULL,
    homepage TEXT,
    capabilities_json TEXT NOT NULL,
    execution_modes_json TEXT NOT NULL,
    endpoint_url TEXT,
    scopes_json TEXT NOT NULL,
    ui_schema_json TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    registered_at TEXT NOT NULL,
    last_seen_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS compute_nodes (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    endpoint_url TEXT NOT NULL UNIQUE,
    priority INTEGER NOT NULL DEFAULT 10,
    enabled INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS jobs (
    id TEXT PRIMARY KEY,
    capability TEXT NOT NULL,
    target_plugin_id TEXT,
    asset_id TEXT REFERENCES assets(id) ON DELETE SET NULL,
    payload_json TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('queued', 'leased', 'completed', 'failed')),
    priority INTEGER NOT NULL DEFAULT 0,
    attempts INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 3,
    leased_by_worker_id TEXT,
    lease_expires_at TEXT,
    result_json TEXT,
    last_error TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_jobs_status_cap ON jobs(status, capability, priority DESC, created_at ASC);

CREATE TABLE IF NOT EXISTS review_proposals (
    id TEXT PRIMARY KEY,
    vault_id TEXT NOT NULL REFERENCES vaults(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    target_asset_ids_json TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    rationale TEXT NOT NULL,
    confidence REAL,
    created_by_plugin_id TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('pending', 'approved', 'rejected')),
    resolved_by_user_id TEXT REFERENCES users(id),
    created_at TEXT NOT NULL,
    resolved_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_reviews_status ON review_proposals(status, created_at DESC);

CREATE TABLE IF NOT EXISTS webhooks (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    url TEXT NOT NULL,
    secret TEXT NOT NULL,
    events_json TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    token TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    user_agent TEXT,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS invites (
    token TEXT PRIMARY KEY,
    role TEXT NOT NULL DEFAULT 'co_admin',
    created_by TEXT NOT NULL,
    display_hint TEXT,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    used_by TEXT,
    used_at TEXT
);

CREATE TABLE IF NOT EXISTS entity_exclusions (
    detection_id TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    PRIMARY KEY (detection_id, entity_id)
);

CREATE TABLE IF NOT EXISTS ai_configs (
    id TEXT PRIMARY KEY,
    provider TEXT NOT NULL,
    base_url TEXT NOT NULL,
    model TEXT NOT NULL,
    api_key_enc TEXT,
    key_hint TEXT,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS curation_runs (
    id TEXT PRIMARY KEY,
    vault_id TEXT NOT NULL,
    scope_json TEXT NOT NULL,
    model TEXT NOT NULL,
    reviewed_count INTEGER NOT NULL,
    grid_count INTEGER NOT NULL,
    estimated_usd REAL NOT NULL,
    proposals_created INTEGER NOT NULL,
    captions_updated INTEGER NOT NULL,
    created_by_user_id TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS cloud_settings (
    key TEXT PRIMARY KEY,
    value_json TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS vault_backup_files (
    file_key TEXT PRIMARY KEY,
    vault_id TEXT NOT NULL,
    rel_path TEXT NOT NULL,
    size INTEGER NOT NULL,
    mtime_ms INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    taken_at TEXT,
    segments_json TEXT NOT NULL,
    backed_up_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS vault_backup_packs (
    pack_id TEXT PRIMARY KEY,
    plain_bytes INTEGER NOT NULL,
    cipher_bytes INTEGER NOT NULL,
    uploaded_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS api_tokens (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    name TEXT NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    prefix TEXT NOT NULL,
    scopes_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    expires_at TEXT,
    last_used_at TEXT,
    revoked_at TEXT
);

CREATE TABLE IF NOT EXISTS audit_log (
    id TEXT PRIMARY KEY,
    actor_id TEXT NOT NULL,
    action TEXT NOT NULL,
    target_type TEXT NOT NULL,
    target_id TEXT NOT NULL,
    metadata_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);
"#;

const ASSET_SELECT_COLS: &str = "
    a.id, a.vault_id, a.uploaded_by_user_id, a.rel_path, a.sha256, a.mime_type, a.media_type,
    a.width, a.height, a.camera_make, a.camera_model, a.exif_json,
    a.latitude, a.longitude, a.is_favorite, a.is_archived, a.rating,
    a.caption, a.ocr_text, a.dominant_color, a.quality_score, a.is_blurry,
    a.vision_indexed_at, a.taken_at, a.trashed_at, a.trashed_by_user_id,
    a.trash_reason, a.created_at,
    (a.recipe_id IS NOT NULL OR EXISTS(SELECT 1 FROM recipes r WHERE r.asset_id = a.id AND r.is_active = 1)) AS has_recipe,
    a.stack_id, a.stack_role, a.stack_pinned, a.file_size, a.file_mtime_ms, a.duration_ms,
    a.trash_expires_at, a.recipe_id, a.aesthetic_score, a.ai_caption_generated,
    a.place_city, a.place_country, a.place_country_code, a.place_name, a.place_name_zh
";

/// Album row with derived cover and live stack count (see [`MoraDb::row_to_album`]).
const ALBUM_SELECT: &str = "SELECT al.id, al.vault_id, al.title, al.description,
    COALESCE(al.cover_asset_id, (SELECT aa.asset_id FROM album_assets aa JOIN assets a ON a.id = aa.asset_id WHERE aa.album_id = al.id AND a.trashed_at IS NULL LIMIT 1)) AS cover_id,
    (SELECT COUNT(DISTINCT a.stack_id) FROM album_assets aa JOIN assets a ON a.id = aa.asset_id WHERE aa.album_id = al.id AND a.trashed_at IS NULL) AS cnt,
    al.created_by_user_id, al.created_at, al.updated_at, al.sort_order
    FROM albums al";

/// `a` is the cover of its stack (among layers sharing its trash state).
fn cover_clause() -> String {
    format!(
        "a.id = (SELECT b.id FROM assets b WHERE b.stack_id = a.stack_id
                 AND ((b.trashed_at IS NULL) = (a.trashed_at IS NULL))
                 ORDER BY {COVER_ORDER_SQL} LIMIT 1)"
    )
}

const RECIPE_COLS: &str = "id, asset_id, name, is_active, nodes_json, created_by_user_id, updated_at, stages_json, grain_seed";

pub fn f32_slice_to_bytes(v: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 4);
    for &x in v {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

pub fn bytes_to_f32_vec(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f32;
    let mut na = 0.0f32;
    let mut nb = 0.0f32;
    for (x, y) in a.iter().zip(b.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = na.sqrt() * nb.sqrt();
    if denom <= 1e-8 { 0.0 } else { dot / denom }
}

#[derive(Clone)]
pub struct MoraDb {
    conn: Arc<Mutex<Connection>>,
    search: Arc<Mutex<search::SearchCache>>,
}

impl MoraDb {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        if let Some(parent) = path.as_ref().parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|e| {
                MoraError::BadRequest(format!("failed to create db directory: {e}"))
            })?;
        }
        let conn = Connection::open(path)?;
        Self::init_conn(conn)
    }

    /// Read-only snapshot (public demo): no WAL pragma, no migrations, no writes.
    pub fn open_readonly<P: AsRef<Path>>(path: P) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.execute_batch("PRAGMA busy_timeout = 5000;")?;
        // Old demo snapshots are immutable. Project the new nullable fields
        // through a connection-local view without changing the underlying file.
        if !conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('assets') WHERE name='place_name')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            conn.execute_batch(
                "CREATE TEMP VIEW assets AS SELECT *,
                NULL AS place_city, NULL AS place_country, NULL AS place_country_code,
                NULL AS place_name, NULL AS place_name_zh FROM main.assets",
            )?;
        }
        Ok(Self::with_search_cache(conn))
    }

    /// Fold the WAL into the main file and switch to rollback journaling so the
    /// file can be mounted read-only without `-wal` / `-shm` siblings.
    pub fn prepare_readonly_snapshot(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        conn.query_row("PRAGMA journal_mode = DELETE", [], |_| Ok(()))?;
        Ok(())
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init_conn(conn)
    }

    fn init_conn(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA cache_size = -64000;
             PRAGMA temp_store = MEMORY;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )?;
        conn.execute_batch(SCHEMA_SQL)?;
        // Safe incremental column migrations for pre-v0.3 databases
        for stmt in [
            "ALTER TABLE users ADD COLUMN role_label TEXT NOT NULL DEFAULT 'member'",
            "ALTER TABLE assets ADD COLUMN media_type TEXT NOT NULL DEFAULT 'image'",
            "ALTER TABLE assets ADD COLUMN camera_make TEXT",
            "ALTER TABLE assets ADD COLUMN camera_model TEXT",
            "ALTER TABLE assets ADD COLUMN exif_json TEXT NOT NULL DEFAULT '{}'",
            "ALTER TABLE assets ADD COLUMN latitude REAL",
            "ALTER TABLE assets ADD COLUMN longitude REAL",
            "ALTER TABLE assets ADD COLUMN is_favorite INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE assets ADD COLUMN is_archived INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE assets ADD COLUMN rating INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE assets ADD COLUMN caption TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE assets ADD COLUMN ocr_text TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE assets ADD COLUMN dominant_color TEXT",
            "ALTER TABLE assets ADD COLUMN quality_score REAL",
            "ALTER TABLE assets ADD COLUMN is_blurry INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE assets ADD COLUMN vision_indexed_at TEXT",
            // v0.4: stacks, fast scanner, video, shared trash expiry, virtual copies
            "ALTER TABLE assets ADD COLUMN stack_id TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE assets ADD COLUMN stack_role TEXT NOT NULL DEFAULT 'camera'",
            "ALTER TABLE assets ADD COLUMN stack_pinned INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE assets ADD COLUMN file_size INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE assets ADD COLUMN file_mtime_ms INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE assets ADD COLUMN duration_ms INTEGER",
            "ALTER TABLE assets ADD COLUMN trash_expires_at TEXT",
            "ALTER TABLE assets ADD COLUMN recipe_id TEXT",
            "ALTER TABLE users ADD COLUMN password_hash TEXT",
            "ALTER TABLE recipes ADD COLUMN stages_json TEXT NOT NULL DEFAULT '[]'",
            "ALTER TABLE recipes ADD COLUMN grain_seed INTEGER NOT NULL DEFAULT 42",
            "ALTER TABLE plugins ADD COLUMN config_json TEXT NOT NULL DEFAULT '{}'",
            // v0.5: VLM curator, manual People & Pets corrections
            "ALTER TABLE assets ADD COLUMN aesthetic_score REAL",
            "ALTER TABLE assets ADD COLUMN ai_caption_generated INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE asset_detections ADD COLUMN manual_lock INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE assets ADD COLUMN place_city TEXT",
            "ALTER TABLE assets ADD COLUMN place_country TEXT",
            "ALTER TABLE assets ADD COLUMN place_country_code TEXT",
            "ALTER TABLE assets ADD COLUMN place_name TEXT",
            "ALTER TABLE assets ADD COLUMN place_name_zh TEXT",
            // v0.6: album sort order + custom (insertion) order
            "ALTER TABLE albums ADD COLUMN sort_order TEXT NOT NULL DEFAULT 'newest'",
            "ALTER TABLE album_assets ADD COLUMN position INTEGER NOT NULL DEFAULT 0",
        ] {
            let _ = conn.execute(stmt, []);
        }
        let needs_restack: i64 =
            conn.query_row("SELECT COUNT(*) FROM assets WHERE stack_id = ''", [], |r| {
                r.get(0)
            })?;
        conn.execute_batch(
            "UPDATE assets SET stack_id = id WHERE stack_id = '';
             CREATE INDEX IF NOT EXISTS idx_assets_stack_id ON assets(stack_id);
             CREATE INDEX IF NOT EXISTS idx_assets_captured_stack
                ON assets(vault_id, trashed_at, taken_at DESC, stack_id);
             CREATE INDEX IF NOT EXISTS idx_assets_trash_expiry ON assets(trash_expires_at);
             CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);",
        )?;
        // Backfill 30-day expiry for items trashed before v0.4
        let pending: Vec<(String, String)> = {
            let mut stmt = conn.prepare(
                "SELECT id, trashed_at FROM assets WHERE trashed_at IS NOT NULL AND trash_expires_at IS NULL",
            )?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<std::result::Result<_, _>>()?
        };
        for (id, trashed_at) in pending {
            let exp = Self::parse_ts(&trashed_at) + Duration::days(TRASH_RETENTION_DAYS);
            conn.execute(
                "UPDATE assets SET trash_expires_at = ?1 WHERE id = ?2",
                params![exp.to_rfc3339(), id],
            )?;
        }
        let db = Self::with_search_cache(conn);
        if needs_restack > 0 {
            for v in db.list_vaults()? {
                db.restack_vault(&v.id)?;
            }
        }
        Ok(db)
    }

    fn new_id(prefix: &str) -> String {
        format!("{prefix}_{}", Uuid::now_v7().simple())
    }

    fn parse_ts(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s)
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now())
    }

    fn write_audit(
        conn: &Connection,
        actor_id: &str,
        action: &str,
        target_type: &str,
        target_id: &str,
        metadata: Value,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO audit_log (id, actor_id, action, target_type, target_id, metadata_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                Self::new_id("aud"),
                actor_id,
                action,
                target_type,
                target_id,
                serde_json::to_string(&metadata)?,
                now
            ],
        )?;
        Ok(())
    }

    fn sync_asset_fts(conn: &Connection, asset_id: &str) -> Result<()> {
        let row: Option<(String, String, String, String)> = conn
            .query_row(
                "SELECT rel_path, caption, ocr_text, COALESCE(camera_model, '')
                 FROM assets WHERE id = ?1",
                params![asset_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        conn.execute(
            "DELETE FROM assets_fts WHERE asset_id = ?1",
            params![asset_id],
        )?;
        if let Some((rel_path, caption, ocr_text, camera_model)) = row {
            let tags = Self::get_tags_inner(conn, asset_id)?;
            let tags_text = tags.join(" ");
            conn.execute(
                "INSERT INTO assets_fts (asset_id, rel_path, caption, ocr_text, camera_model, tags_text)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![asset_id, rel_path, caption, ocr_text, camera_model, tags_text],
            )?;
        }
        Ok(())
    }

    fn get_tags_inner(conn: &Connection, asset_id: &str) -> Result<Vec<String>> {
        let mut stmt =
            conn.prepare("SELECT tag FROM asset_tags WHERE asset_id = ?1 ORDER BY tag ASC")?;
        let rows = stmt
            .query_map(params![asset_id], |r| r.get(0))?
            .collect::<std::result::Result<Vec<String>, _>>()?;
        Ok(rows)
    }

    fn hydrate_assets(conn: &Connection, mut assets: Vec<Asset>) -> Result<Vec<Asset>> {
        if assets.is_empty() {
            return Ok(assets);
        }
        let mut stmt = conn.prepare("SELECT asset_id, tag FROM asset_tags ORDER BY tag ASC")?;
        let mut map: HashMap<String, Vec<String>> = HashMap::new();
        for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (aid, tag) = row?;
            map.entry(aid).or_default().push(tag);
        }
        let aggs = Self::stack_aggregates(conn)?;
        for a in &mut assets {
            if let Some(tags) = map.remove(&a.id) {
                a.tags = tags;
            }
            if let Some(&(count, raw, edit, recipe)) =
                aggs.get(&(a.stack_id.clone(), a.trashed_at.is_none()))
            {
                a.stack_count = count;
                a.has_raw = raw;
                a.has_edit = edit;
                a.has_recipe |= recipe;
            }
        }
        Ok(assets)
    }

    /// `(stack_id, is_live) -> (count, has_raw, has_edit, has_recipe_layer)`
    #[allow(clippy::type_complexity)]
    fn stack_aggregates(
        conn: &Connection,
    ) -> Result<HashMap<(String, bool), (i64, bool, bool, bool)>> {
        let mut stmt = conn.prepare(
            "SELECT stack_id, trashed_at IS NULL, COUNT(*),
                    MAX(stack_role = 'negative'),
                    MAX(stack_role IN ('edit', 'recipe')),
                    MAX(stack_role = 'recipe')
             FROM assets GROUP BY stack_id, trashed_at IS NULL",
        )?;
        let mut out = HashMap::new();
        for row in stmt.query_map([], |r| {
            Ok((
                (r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0),
                (
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)? != 0,
                    r.get::<_, i64>(4)? != 0,
                    r.get::<_, i64>(5)? != 0,
                ),
            ))
        })? {
            let (k, v) = row?;
            out.insert(k, v);
        }
        Ok(out)
    }

    // -----------------------------------------------------------------------
    // Users & Vaults
    // -----------------------------------------------------------------------

    pub fn create_user(&self, email: &str, display_name: &str) -> Result<User> {
        self.create_user_with_role(email, display_name, "member")
    }

    pub fn create_user_with_role(
        &self,
        email: &str,
        display_name: &str,
        role_label: &str,
    ) -> Result<User> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now();
        let user = User {
            id: Self::new_id("usr"),
            email: email.to_string(),
            display_name: display_name.to_string(),
            role_label: role_label.to_string(),
            created_at: now,
        };
        conn.execute(
            "INSERT INTO users (id, email, display_name, role_label, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                user.id,
                user.email,
                user.display_name,
                user.role_label,
                now.to_rfc3339()
            ],
        )?;
        Ok(user)
    }

    pub fn list_users(&self) -> Result<Vec<User>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, email, display_name, role_label, created_at FROM users ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(User {
                    id: row.get(0)?,
                    email: row.get(1)?,
                    display_name: row.get(2)?,
                    role_label: row.get(3)?,
                    created_at: Self::parse_ts(&row.get::<_, String>(4)?),
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn create_vault(
        &self,
        name: &str,
        kind: VaultKind,
        owner_user_id: &str,
        root_path: Option<String>,
        read_only_fs: bool,
    ) -> Result<Vault> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now();
        let vault = Vault {
            id: Self::new_id("vlt"),
            name: name.to_string(),
            kind,
            root_path,
            read_only_fs,
            created_at: now,
        };
        conn.execute(
            "INSERT INTO vaults (id, name, kind, root_path, read_only_fs, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                vault.id,
                vault.name,
                vault.kind.as_str(),
                vault.root_path,
                if vault.read_only_fs { 1 } else { 0 },
                now.to_rfc3339()
            ],
        )?;
        conn.execute(
            "INSERT INTO vault_members (vault_id, user_id, role, show_in_timeline, joined_at)
             VALUES (?1, ?2, 'owner', 1, ?3)",
            params![vault.id, owner_user_id, now.to_rfc3339()],
        )?;
        Self::write_audit(
            &conn,
            owner_user_id,
            "vault.created",
            "vault",
            &vault.id,
            json!({ "name": vault.name, "kind": vault.kind }),
        )?;
        Ok(vault)
    }

    pub fn get_vault(&self, vault_id: &str) -> Result<Vault> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, name, kind, root_path, read_only_fs, created_at FROM vaults WHERE id = ?1",
            params![vault_id],
            Self::row_to_vault,
        )
        .optional()?
        .ok_or_else(|| MoraError::NotFound(format!("vault {vault_id}")))
    }

    pub fn add_vault_member(
        &self,
        vault_id: &str,
        user_id: &str,
        role: VaultRole,
        show_in_timeline: bool,
    ) -> Result<VaultMember> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now();
        let member = VaultMember {
            vault_id: vault_id.to_string(),
            user_id: user_id.to_string(),
            role,
            show_in_timeline,
            joined_at: now,
        };
        conn.execute(
            "INSERT INTO vault_members (vault_id, user_id, role, show_in_timeline, joined_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(vault_id, user_id) DO UPDATE SET
               role = excluded.role,
               show_in_timeline = excluded.show_in_timeline",
            params![
                member.vault_id,
                member.user_id,
                member.role.as_str(),
                if member.show_in_timeline { 1 } else { 0 },
                now.to_rfc3339()
            ],
        )?;
        Ok(member)
    }

    pub fn list_vaults(&self) -> Result<Vec<Vault>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, kind, root_path, read_only_fs, created_at
             FROM vaults ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map([], Self::row_to_vault)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn list_vault_members(&self, vault_id: &str) -> Result<Vec<VaultMember>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT vault_id, user_id, role, show_in_timeline, joined_at
             FROM vault_members WHERE vault_id = ?1 ORDER BY joined_at ASC",
        )?;
        let rows = stmt
            .query_map(params![vault_id], |row| {
                let role_str: String = row.get(2)?;
                Ok(VaultMember {
                    vault_id: row.get(0)?,
                    user_id: row.get(1)?,
                    role: VaultRole::parse(&role_str).unwrap_or(VaultRole::Viewer),
                    show_in_timeline: row.get::<_, i64>(3)? != 0,
                    joined_at: Self::parse_ts(&row.get::<_, String>(4)?),
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Shared vaults are open to every household member; personal ones only to their members.
    pub fn user_can_access_vault(&self, user_id: &str, vault_id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM vaults v WHERE v.id = ?2 AND (v.kind = 'shared'
                OR EXISTS(SELECT 1 FROM vault_members m WHERE m.vault_id = v.id AND m.user_id = ?1)))",
            params![user_id, vault_id],
            |r| r.get(0),
        )?)
    }

    pub fn accessible_vault_ids(&self, user_id: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id FROM vaults WHERE kind = 'shared'
                OR id IN (SELECT vault_id FROM vault_members WHERE user_id = ?1)
             ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map(params![user_id], |r| r.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    fn row_to_vault(row: &rusqlite::Row<'_>) -> rusqlite::Result<Vault> {
        let kind_str: String = row.get(2)?;
        Ok(Vault {
            id: row.get(0)?,
            name: row.get(1)?,
            kind: VaultKind::parse(&kind_str).unwrap_or(VaultKind::Personal),
            root_path: row.get(3)?,
            read_only_fs: row.get::<_, i64>(4)? != 0,
            created_at: Self::parse_ts(&row.get::<_, String>(5)?),
        })
    }

    fn get_member_role_inner(
        conn: &Connection,
        vault_id: &str,
        user_id: &str,
    ) -> Result<Option<VaultRole>> {
        let role: Option<String> = conn
            .query_row(
                "SELECT role FROM vault_members WHERE vault_id = ?1 AND user_id = ?2",
                params![vault_id, user_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(role.and_then(|r| VaultRole::parse(&r)))
    }

    // -----------------------------------------------------------------------
    // Assets, EXIF/GPS, Tags, Favorites, Archive & Shared Vault Trash
    // -----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub fn insert_asset(
        &self,
        vault_id: &str,
        uploaded_by_user_id: &str,
        rel_path: &str,
        mime_type: &str,
        sha256: Option<String>,
        width: Option<i64>,
        height: Option<i64>,
        taken_at: Option<DateTime<Utc>>,
    ) -> Result<Asset> {
        let file = ScannedFile {
            rel_path: rel_path.to_string(),
            mime_type: mime_type.to_string(),
            media_type: if mime_type.starts_with("video/") {
                "video"
            } else {
                "image"
            }
            .into(),
            stack_role: stack::classify_role(rel_path).into(),
            sha256,
            width,
            height,
            exif: json!({}),
            taken_at,
            ..Default::default()
        };
        self.upsert_scanned_batch(vault_id, uploaded_by_user_id, &[file])?;
        self.restack_vault(vault_id)?;
        self.get_asset_by_path(vault_id, rel_path)
    }

    pub fn get_asset_by_path(&self, vault_id: &str, rel_path: &str) -> Result<Asset> {
        let conn = self.conn.lock().unwrap();
        let id: String = conn
            .query_row(
                "SELECT id FROM assets WHERE vault_id = ?1 AND rel_path = ?2",
                params![vault_id, rel_path],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| MoraError::NotFound(format!("asset {rel_path}")))?;
        Self::get_asset_inner(&conn, &id)
    }

    /// A live (not trashed) asset in this vault with exactly these bytes.
    pub fn find_active_asset_by_sha256(&self, vault_id: &str, sha256: &str) -> Result<Option<Asset>> {
        let conn = self.conn.lock().unwrap();
        let id: Option<String> = conn
            .query_row(
                "SELECT id FROM assets WHERE vault_id = ?1 AND sha256 = ?2 AND trashed_at IS NULL
                 ORDER BY created_at ASC LIMIT 1",
                params![vault_id, sha256],
                |r| r.get(0),
            )
            .optional()?;
        id.map(|id| Self::get_asset_inner(&conn, &id)).transpose()
    }

    /// `rel_path -> (file_size, file_mtime_ms)` for change detection during scans.
    pub fn scan_index(&self, vault_id: &str) -> Result<HashMap<String, (i64, i64)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT rel_path, file_size, file_mtime_ms FROM assets
             WHERE vault_id = ?1 AND stack_role != 'recipe'",
        )?;
        let mut out = HashMap::new();
        for row in stmt.query_map(params![vault_id], |r| {
            Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?)))
        })? {
            let (k, v) = row?;
            out.insert(k, v);
        }
        Ok(out)
    }

    /// Insert or refresh scanned files in one transaction. Returns `(added, updated)`.
    pub fn upsert_scanned_batch(
        &self,
        vault_id: &str,
        actor_user_id: &str,
        files: &[ScannedFile],
    ) -> Result<(usize, usize)> {
        let (added, updated, _) = self.upsert_scanned_with_ids(vault_id, actor_user_id, files)?;
        Ok((added, updated))
    }

    /// Also return the image ids actually inserted, even when scans overlap.
    pub fn upsert_scanned_with_ids(
        &self,
        vault_id: &str,
        actor_user_id: &str,
        files: &[ScannedFile],
    ) -> Result<(usize, usize, Vec<String>)> {
        let places: Vec<_> = files
            .iter()
            .map(|f| {
                f.latitude
                    .zip(f.longitude)
                    .map(|(y, x)| ((y, x), crate::geo::lookup_place(y, x)))
            })
            .collect();
        let mut image_ids = Vec::new();
        let mut conn = self.conn.lock().unwrap();
        let role =
            Self::get_member_role_inner(&conn, vault_id, actor_user_id)?.ok_or_else(|| {
                MoraError::Forbidden("user is not a member of this vault".to_string())
            })?;
        if !role.can_edit_metadata() {
            return Err(MoraError::Forbidden(
                "viewer role cannot add assets to vault".to_string(),
            ));
        }
        let tx = conn.transaction()?;
        let now = Utc::now().to_rfc3339();
        let (mut added, mut updated) = (0, 0);
        for (f, location) in files.iter().zip(places) {
            let exif = serde_json::to_string(&f.exif)?;
            let taken = f.taken_at.map(|t| t.to_rfc3339());
            let existing: Option<String> = tx
                .query_row(
                    "SELECT id FROM assets WHERE vault_id = ?1 AND rel_path = ?2",
                    params![vault_id, f.rel_path],
                    |r| r.get(0),
                )
                .optional()?;
            let id = if let Some(id) = existing {
                tx.execute(
                    "UPDATE assets SET
                        sha256 = COALESCE(?1, sha256), mime_type = ?2, media_type = ?3,
                        width = COALESCE(?4, width), height = COALESCE(?5, height),
                        camera_make = COALESCE(?6, camera_make),
                        camera_model = COALESCE(?7, camera_model), exif_json = ?8,
                        latitude = COALESCE(?9, latitude), longitude = COALESCE(?10, longitude),
                        taken_at = COALESCE(?11, taken_at), stack_role = ?12,
                        file_size = ?13, file_mtime_ms = ?14,
                        duration_ms = COALESCE(?15, duration_ms)
                     WHERE id = ?16",
                    params![
                        f.sha256,
                        f.mime_type,
                        f.media_type,
                        f.width,
                        f.height,
                        f.camera_make,
                        f.camera_model,
                        exif,
                        f.latitude,
                        f.longitude,
                        taken,
                        f.stack_role,
                        f.file_size,
                        f.file_mtime_ms,
                        f.duration_ms,
                        id
                    ],
                )?;
                updated += 1;
                id
            } else {
                let id = Self::new_id("ast");
                tx.execute(
                    "INSERT INTO assets (
                        id, vault_id, uploaded_by_user_id, rel_path, sha256, mime_type, media_type,
                        width, height, camera_make, camera_model, exif_json, latitude, longitude,
                        taken_at, created_at, stack_id, stack_role, file_size, file_mtime_ms,
                        duration_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                               ?16, ?1, ?17, ?18, ?19, ?20)",
                    params![
                        id,
                        vault_id,
                        actor_user_id,
                        f.rel_path,
                        f.sha256,
                        f.mime_type,
                        f.media_type,
                        f.width,
                        f.height,
                        f.camera_make,
                        f.camera_model,
                        exif,
                        f.latitude,
                        f.longitude,
                        taken,
                        now,
                        f.stack_role,
                        f.file_size,
                        f.file_mtime_ms,
                        f.duration_ms
                    ],
                )?;
                added += 1;
                if f.media_type == "image" {
                    image_ids.push(id.clone());
                }
                id
            };
            if let Some((gps, place)) = location {
                Self::write_location(&tx, &id, Some(gps), place.as_ref())?;
            }
            Self::sync_asset_fts(&tx, &id)?;
        }
        tx.commit()?;
        Ok((added, updated, image_ids))
    }

    // -----------------------------------------------------------------------
    // Stacks (RAW + camera + edits + virtual copies)
    // -----------------------------------------------------------------------

    /// Preserve scan report statistics without recomputing or writing stacks.
    pub fn scan_stats(&self, vault_id: &str) -> Result<(StackStats, usize)> {
        let conn = self.conn.lock().unwrap();
        let stats = conn.query_row(
            "SELECT COALESCE(SUM(n),0), COUNT(*), COUNT(*) FILTER(WHERE n>1),
                    COUNT(*) FILTER(WHERE n=1 AND role='edit')
             FROM (SELECT COUNT(*) n, MIN(stack_role) role FROM assets
                   WHERE vault_id=?1 AND stack_role!='recipe' GROUP BY stack_id)",
            [vault_id],
            |r| {
                Ok(StackStats {
                    total_files: r.get(0)?,
                    total_stacks: r.get(1)?,
                    multi_layer_stacks: r.get(2)?,
                    edit_orphans: r.get(3)?,
                })
            },
        )?;
        // ScanReport.albums has always counted trip groups across all vaults.
        Ok((stats, Self::folder_album_groups(&conn)?.len()))
    }

    /// Re-derive roles + stack ids for every physical file in a vault.
    pub fn restack_vault(&self, vault_id: &str) -> Result<StackStats> {
        let mut conn = self.conn.lock().unwrap();
        let items: Vec<(StackInput, String)> = {
            let mut stmt = conn.prepare(
                "SELECT id, rel_path, taken_at, camera_model, stack_id FROM assets
                 WHERE vault_id = ?1 AND stack_role != 'recipe'",
            )?;
            stmt.query_map(params![vault_id], |r| {
                let rel: String = r.get(1)?;
                Ok((
                    StackInput {
                        id: r.get(0)?,
                        role: stack::classify_role(&rel).to_string(),
                        rel_path: rel,
                        taken_at: r.get(2)?,
                        camera_model: r.get(3)?,
                    },
                    r.get::<_, String>(4)?,
                ))
            })?
            .collect::<std::result::Result<_, _>>()?
        };
        let inputs: Vec<StackInput> = items
            .iter()
            .map(|(i, _)| StackInput {
                id: i.id.clone(),
                rel_path: i.rel_path.clone(),
                role: i.role.clone(),
                taken_at: i.taken_at.clone(),
                camera_model: i.camera_model.clone(),
            })
            .collect();
        let stacks = stack::compute_stacks(&inputs);

        let tx = conn.transaction()?;
        for (it, old_stack) in &items {
            let new_stack = &stacks[&it.id];
            if new_stack != old_stack {
                tx.execute(
                    "UPDATE assets SET stack_id = ?1, stack_role = ?2 WHERE id = ?3",
                    params![new_stack, it.role, it.id],
                )?;
            } else {
                tx.execute(
                    "UPDATE assets SET stack_role = ?1 WHERE id = ?2 AND stack_role != ?1",
                    params![it.role, it.id],
                )?;
            }
        }
        // Virtual copies follow their source layer
        tx.execute(
            "UPDATE assets SET stack_id = s.stack_id FROM recipes r
             JOIN assets s ON s.id = r.asset_id
             WHERE assets.vault_id = ?1 AND assets.stack_role = 'recipe'
               AND r.id = assets.recipe_id AND assets.stack_id != s.stack_id",
            params![vault_id],
        )?;
        tx.commit()?;

        let mut sizes: HashMap<&str, Vec<&str>> = HashMap::new();
        for it in &inputs {
            sizes
                .entry(stacks[&it.id].as_str())
                .or_default()
                .push(it.role.as_str());
        }
        Ok(StackStats {
            total_files: inputs.len(),
            total_stacks: sizes.len(),
            multi_layer_stacks: sizes.values().filter(|v| v.len() > 1).count(),
            edit_orphans: sizes
                .values()
                .filter(|v| v.len() == 1 && v[0] == "edit")
                .count(),
        })
    }

    pub fn get_stack(&self, stack_id: &str) -> Result<StackDetail> {
        let conn = self.conn.lock().unwrap();
        let sql = format!(
            "SELECT {ASSET_SELECT_COLS} FROM assets a WHERE a.stack_id = ?1
             ORDER BY CASE a.stack_role WHEN 'negative' THEN 1 WHEN 'camera' THEN 2
                      WHEN 'edit' THEN 3 ELSE 4 END, a.created_at ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let assets = stmt
            .query_map(params![stack_id], Self::row_to_asset)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if assets.is_empty() {
            return Err(MoraError::NotFound(format!("stack {stack_id}")));
        }
        let assets = Self::hydrate_assets(&conn, assets)?;
        let mut layers = Vec::with_capacity(assets.len());
        for asset in assets {
            let recipe = match &asset.recipe_id {
                Some(rid) => Self::get_recipe_inner(&conn, rid).ok(),
                None => None,
            };
            layers.push(StackLayer { asset, recipe });
        }
        Ok(StackDetail {
            stack_id: stack_id.to_string(),
            cover_asset_id: Self::stack_pick_inner(&conn, stack_id, COVER_ORDER_SQL, true)?,
            darkroom_source_asset_id: Self::stack_pick_inner(
                &conn,
                stack_id,
                SOURCE_ORDER_SQL,
                false,
            )?,
            layers,
        })
    }

    fn stack_pick_inner(
        conn: &Connection,
        stack_id: &str,
        order: &str,
        allow_recipe: bool,
    ) -> Result<Option<String>> {
        let filter = if allow_recipe {
            ""
        } else {
            "AND b.stack_role != 'recipe'"
        };
        let sql = format!(
            "SELECT b.id FROM assets b WHERE b.stack_id = ?1 {filter}
             ORDER BY (b.trashed_at IS NULL) DESC, {order} LIMIT 1"
        );
        Ok(conn
            .query_row(&sql, params![stack_id], |r| r.get(0))
            .optional()?)
    }

    /// Best physical layer to develop in the darkroom (negative > camera > edit).
    pub fn darkroom_source(&self, stack_id: &str) -> Result<Asset> {
        let conn = self.conn.lock().unwrap();
        let id = Self::stack_pick_inner(&conn, stack_id, SOURCE_ORDER_SQL, false)?
            .ok_or_else(|| MoraError::NotFound(format!("no physical layer in stack {stack_id}")))?;
        Self::get_asset_inner(&conn, &id)
    }

    pub fn pin_stack_layer(
        &self,
        stack_id: &str,
        asset_id: &str,
        actor_user_id: &str,
    ) -> Result<StackDetail> {
        {
            let conn = self.conn.lock().unwrap();
            let asset = Self::get_asset_inner(&conn, asset_id)?;
            if asset.stack_id != stack_id {
                return Err(MoraError::BadRequest(
                    "asset is not a layer of this stack".into(),
                ));
            }
            Self::require_role(&conn, &asset.vault_id, actor_user_id, |r| {
                r.can_edit_metadata()
            })?;
            conn.execute(
                "UPDATE assets SET stack_pinned = (id = ?2) WHERE stack_id = ?1",
                params![stack_id, asset_id],
            )?;
        }
        self.get_stack(stack_id)
    }

    fn require_role(
        conn: &Connection,
        vault_id: &str,
        actor_user_id: &str,
        ok: impl Fn(&VaultRole) -> bool,
    ) -> Result<()> {
        if actor_user_id == SYSTEM_ACTOR {
            return Ok(());
        }
        let role = Self::get_member_role_inner(conn, vault_id, actor_user_id)?
            .ok_or_else(|| MoraError::Forbidden("actor is not a member of vault".to_string()))?;
        if !ok(&role) {
            return Err(MoraError::Forbidden(format!(
                "role '{}' is not allowed to do this",
                role.as_str()
            )));
        }
        Ok(())
    }

    /// Create a `stack_role = 'recipe'` virtual copy inside the source's stack.
    pub fn create_virtual_copy(
        &self,
        source_asset_id: &str,
        name: &str,
        stages: Value,
        grain_seed: i64,
        actor_user_id: &str,
    ) -> Result<Asset> {
        let conn = self.conn.lock().unwrap();
        Self::create_virtual_copy_inner(
            &conn,
            source_asset_id,
            name,
            stages,
            grain_seed,
            actor_user_id,
        )
    }

    fn create_virtual_copy_inner(
        conn: &Connection,
        source_asset_id: &str,
        name: &str,
        stages: Value,
        grain_seed: i64,
        actor_user_id: &str,
    ) -> Result<Asset> {
        let mut source = Self::get_asset_inner(conn, source_asset_id)?;
        if source.stack_role == "recipe" {
            // Copy of a copy: develop from the same physical source
            let rid = source.recipe_id.clone().unwrap_or_default();
            let src_id = Self::get_recipe_inner(conn, &rid)?.asset_id;
            source = Self::get_asset_inner(conn, &src_id)?;
        }
        Self::require_role(conn, &source.vault_id, actor_user_id, |r| {
            r.can_edit_metadata()
        })?;
        let now = Utc::now().to_rfc3339();
        let recipe_id = Self::new_id("rcp");
        conn.execute(
            "INSERT INTO recipes (id, asset_id, name, is_active, nodes_json, created_by_user_id,
                                  updated_at, stages_json, grain_seed)
             VALUES (?1, ?2, ?3, 0, '[]', ?4, ?5, ?6, ?7)",
            params![
                recipe_id,
                source.id,
                name,
                actor_user_id,
                now,
                serde_json::to_string(&stages)?,
                grain_seed
            ],
        )?;
        let id = Self::new_id("ast");
        // Clear any earlier manual pin on this stack so the newly saved Virtual Copy
        // becomes the active cover in Timeline, Albums, and Search (users can still pin
        // an older layer again later via "Pin as Cover").
        conn.execute(
            "UPDATE assets SET stack_pinned = 0 WHERE stack_id = ?1",
            params![source.stack_id],
        )?;
        conn.execute(
            "INSERT INTO assets (
                id, vault_id, uploaded_by_user_id, rel_path, sha256, mime_type, media_type,
                width, height, camera_make, camera_model, exif_json, latitude, longitude,
                place_city, place_country, place_country_code, place_name, place_name_zh,
                taken_at, created_at, stack_id, stack_role, recipe_id, caption
             ) SELECT ?1, vault_id, ?2, rel_path || '#vc-' || ?1, NULL, mime_type, media_type,
                      width, height, camera_make, camera_model, exif_json, latitude, longitude,
                      place_city, place_country, place_country_code, place_name, place_name_zh,
                      taken_at, ?3, stack_id, 'recipe', ?4, ?5
               FROM assets WHERE id = ?6",
            params![id, actor_user_id, now, recipe_id, name, source.id],
        )?;
        // If any album used an older layer of this stack as its cover, update it to the new virtual copy.
        conn.execute(
            "UPDATE albums SET cover_asset_id = ?1, updated_at = ?2
             WHERE cover_asset_id IN (SELECT id FROM assets WHERE stack_id = ?3)",
            params![id, now, source.stack_id],
        )?;
        Self::sync_asset_fts(conn, &id)?;
        Self::write_audit(
            conn,
            actor_user_id,
            "asset.virtual_copy",
            "asset",
            &id,
            json!({ "source_asset_id": source.id, "recipe_id": recipe_id, "name": name }),
        )?;
        let asset = Self::get_asset_inner(conn, &id)?;
        Ok(Self::hydrate_assets(conn, vec![asset])?.remove(0))
    }

    /// Resolve the physical asset behind a layer (virtual copies -> their source).
    pub fn physical_asset(&self, asset: &Asset) -> Result<Asset> {
        match &asset.recipe_id {
            Some(rid) if asset.stack_role == "recipe" => {
                let conn = self.conn.lock().unwrap();
                let src = Self::get_recipe_inner(&conn, rid)?.asset_id;
                Self::get_asset_inner(&conn, &src)
            }
            _ => Ok(asset.clone()),
        }
    }

    /// Ultra-light stack-cover timeline. `filter`: all | favorites | archived | trash
    pub fn vault_timeline(&self, vault_id: &str, filter: &str) -> Result<Vec<TimelineItem>> {
        let conn = self.conn.lock().unwrap();
        let where_filter = match filter {
            "trash" => "a.trashed_at IS NOT NULL",
            "favorites" => "a.trashed_at IS NULL AND a.is_favorite = 1",
            "archived" => "a.trashed_at IS NULL AND a.is_archived = 1",
            _ => "a.trashed_at IS NULL AND a.is_archived = 0",
        };
        let sql = format!(
            "SELECT a.id, a.stack_id, a.stack_role, a.media_type, a.duration_ms,
                    COALESCE(a.taken_at, a.created_at), a.width, a.height, a.dominant_color,
                    a.camera_model, (a.latitude IS NOT NULL AND a.longitude IS NOT NULL),
                    (a.recipe_id IS NOT NULL OR EXISTS(SELECT 1 FROM recipes r WHERE r.asset_id = a.id AND r.is_active = 1)),
                    a.is_favorite, a.rel_path, a.trashed_at IS NULL, a.place_name, a.place_name_zh
             FROM assets a
             WHERE a.vault_id = ?1 AND {where_filter} AND {}
             ORDER BY COALESCE(a.taken_at, a.created_at) DESC, a.stack_id ASC",
            cover_clause()
        );
        let aggs = Self::stack_aggregates(&conn)?;
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(params![vault_id], |r| {
                let rel: String = r.get(13)?;
                let stack_id: String = r.get(1)?;
                let role: String = r.get(2)?;
                let live = r.get::<_, i64>(14)? != 0;
                let (count, raw, edit, recipe) = aggs
                    .get(&(stack_id.clone(), live))
                    .copied()
                    .unwrap_or((1, role == "negative", role == "edit", false));
                Ok(TimelineItem {
                    place_name: r.get(15)?,
                    place_name_zh: r.get(16)?,
                    id: r.get(0)?,
                    stack_count: count,
                    has_raw: raw,
                    has_edit: edit,
                    stack_role: role,
                    stack_id,
                    media_type: r.get(3)?,
                    duration_ms: r.get(4)?,
                    captured_at: r.get(5)?,
                    width: r.get(6)?,
                    height: r.get(7)?,
                    dominant_color: r.get(8)?,
                    camera_model: r.get(9)?,
                    has_gps: r.get::<_, i64>(10)? != 0,
                    has_recipe: r.get::<_, i64>(11)? != 0 || recipe,
                    is_favorite: r.get::<_, i64>(12)? != 0,
                    trip_folder: stack::trip_folder(&rel),
                    original_filename: stack::file_name(&rel).to_string(),
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// `asset_id -> stack_id` for every asset (used to fold search scores onto covers).
    pub fn stack_map(&self) -> Result<HashMap<String, String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT id, stack_id FROM assets")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    pub fn get_asset(&self, asset_id: &str) -> Result<Asset> {
        let conn = self.conn.lock().unwrap();
        Self::get_asset_inner(&conn, asset_id)
    }

    pub fn list_vault_assets(
        &self,
        vault_id: &str,
        include_trashed: bool,
        stacked: bool,
    ) -> Result<Vec<Asset>> {
        let conn = self.conn.lock().unwrap();
        let trash = if include_trashed {
            "1"
        } else {
            "a.trashed_at IS NULL"
        };
        let cover = if stacked {
            cover_clause()
        } else {
            "1".to_string()
        };
        let sql = format!(
            "SELECT {ASSET_SELECT_COLS} FROM assets a
             WHERE a.vault_id = ?1 AND {trash} AND {cover}
             ORDER BY COALESCE(a.taken_at, a.created_at) DESC, a.stack_id ASC, a.rel_path ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(params![vault_id], Self::row_to_asset)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Self::hydrate_assets(&conn, rows)
    }

    pub fn list_timeline_assets(
        &self,
        vault_id: Option<&str>,
        only_trashed: bool,
        only_favorites: bool,
        only_archived: bool,
        only_geotagged: bool,
        stacked: bool,
    ) -> Result<Vec<Asset>> {
        let conn = self.conn.lock().unwrap();
        let mut clauses = Vec::new();
        if stacked {
            clauses.push(cover_clause());
        }
        if only_trashed {
            clauses.push("a.trashed_at IS NOT NULL".to_string());
        } else {
            clauses.push("a.trashed_at IS NULL".to_string());
            if only_archived {
                clauses.push("a.is_archived = 1".to_string());
            } else if !only_favorites && !only_geotagged {
                clauses.push("a.is_archived = 0".to_string());
            }
        }
        if only_favorites {
            clauses.push("a.is_favorite = 1".to_string());
        }
        if only_geotagged {
            clauses.push("a.latitude IS NOT NULL AND a.longitude IS NOT NULL".to_string());
        }
        if vault_id.is_some() {
            clauses.push("a.vault_id = ?1".to_string());
        }

        let sql = format!(
            "SELECT {ASSET_SELECT_COLS} FROM assets a
             WHERE {}
             ORDER BY COALESCE(a.taken_at, a.created_at) DESC, a.rel_path ASC",
            clauses.join(" AND ")
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = if let Some(vid) = vault_id {
            stmt.query_map(params![vid], Self::row_to_asset)?
                .collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            stmt.query_map([], Self::row_to_asset)?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        Self::hydrate_assets(&conn, rows)
    }

    /// Ultra-light geotagged points for the world map (stack covers only, no EXIF/tags hydration).
    pub fn list_map_points(&self, vault_id: Option<&str>) -> Result<Vec<MapPoint>> {
        let conn = self.conn.lock().unwrap();
        let cover = cover_clause();
        let vault_clause = if vault_id.is_some() {
            " AND a.vault_id = ?1"
        } else {
            ""
        };
        let sql = format!(
            "SELECT a.id, a.stack_id, a.latitude, a.longitude, a.taken_at, a.rel_path, a.camera_model, a.dominant_color, a.vault_id, a.place_name, a.place_name_zh
             FROM assets a
             WHERE {cover}
               AND a.trashed_at IS NULL
               AND a.is_archived = 0
               AND a.latitude IS NOT NULL
               AND a.longitude IS NOT NULL{vault_clause}
             ORDER BY COALESCE(a.taken_at, a.created_at) DESC, a.rel_path ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<MapPoint> {
            let rel: String = r.get(5)?;
            let filename = rel.rsplit('/').next().unwrap_or(&rel).to_string();
            Ok(MapPoint {
                place_name: r.get(9)?,
                place_name_zh: r.get(10)?,
                id: r.get(0)?,
                vault_id: r.get(8)?,
                stack_id: r.get(1)?,
                lat: r.get(2)?,
                lng: r.get(3)?,
                taken_at: r.get(4)?,
                trip_folder: stack::trip_folder(&rel),
                filename,
                camera_model: r.get(6)?,
                dominant_color: r.get(7)?,
            })
        };
        let rows = if let Some(vid) = vault_id {
            stmt.query_map(params![vid], map_row)?
                .collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            stmt.query_map([], map_row)?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        Ok(rows)
    }

    pub fn patch_asset(
        &self,
        asset_id: &str,
        actor_user_id: &str,
        patch: AssetPatch,
    ) -> Result<Asset> {
        let conn = self.conn.lock().unwrap();
        let asset = Self::get_asset_inner(&conn, asset_id)?;
        let role = Self::get_member_role_inner(&conn, &asset.vault_id, actor_user_id)?
            .ok_or_else(|| MoraError::Forbidden("actor is not a member of vault".to_string()))?;
        if !role.can_edit_metadata() {
            return Err(MoraError::Forbidden(
                "viewer cannot edit asset metadata".to_string(),
            ));
        }

        if let Some(fav) = patch.is_favorite {
            conn.execute(
                "UPDATE assets SET is_favorite = ?1 WHERE id = ?2",
                params![if fav { 1 } else { 0 }, asset_id],
            )?;
        }
        if let Some(arch) = patch.is_archived {
            conn.execute(
                "UPDATE assets SET is_archived = ?1 WHERE id = ?2",
                params![if arch { 1 } else { 0 }, asset_id],
            )?;
        }
        if let Some(rating) = patch.rating {
            conn.execute(
                "UPDATE assets SET rating = ?1 WHERE id = ?2",
                params![rating.clamp(0, 5), asset_id],
            )?;
        }
        if let Some(caption) = patch.caption {
            // A human edit is no longer the curator's to overwrite.
            conn.execute(
                "UPDATE assets SET caption = ?1, ai_caption_generated = 0 WHERE id = ?2",
                params![caption, asset_id],
            )?;
        }
        if let Some(taken) = patch.taken_at {
            conn.execute(
                "UPDATE assets SET taken_at = ?1 WHERE id = ?2",
                params![taken.map(|t| t.to_rfc3339()), asset_id],
            )?;
        }
        if patch.clear_location || patch.latitude.zip(patch.longitude).is_some() {
            let gps = patch
                .latitude
                .zip(patch.longitude)
                .filter(|_| !patch.clear_location);
            let place = gps.and_then(|(y, x)| crate::geo::lookup_place(y, x));
            Self::write_location(&conn, asset_id, gps, place.as_ref())?;
        }
        if let Some(tags) = patch.tags {
            conn.execute(
                "DELETE FROM asset_tags WHERE asset_id = ?1",
                params![asset_id],
            )?;
            let now = Utc::now().to_rfc3339();
            for t in tags {
                let clean = t.trim().trim_start_matches('#').to_lowercase();
                if !clean.is_empty() {
                    conn.execute(
                        "INSERT OR IGNORE INTO asset_tags (asset_id, tag, source, created_at)
                         VALUES (?1, ?2, 'user', ?3)",
                        params![asset_id, clean, now],
                    )?;
                }
            }
        }
        Self::sync_asset_fts(&conn, asset_id)?;
        Self::get_asset_inner(&conn, asset_id)
    }

    pub fn add_asset_tags(&self, asset_id: &str, tags: &[String], source: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        Self::add_asset_tags_inner(&conn, asset_id, tags, source)
    }

    fn add_asset_tags_inner(
        conn: &Connection,
        asset_id: &str,
        tags: &[String],
        source: &str,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        for t in tags {
            let clean = t.trim().trim_start_matches('#').to_lowercase();
            if !clean.is_empty() {
                conn.execute(
                    "INSERT OR IGNORE INTO asset_tags (asset_id, tag, source, created_at)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![asset_id, clean, source, now],
                )?;
            }
        }
        Self::sync_asset_fts(conn, asset_id)
    }

    fn row_to_asset(row: &rusqlite::Row<'_>) -> rusqlite::Result<Asset> {
        let exif_str: String = row.get(11)?;
        let exif: Value = serde_json::from_str(&exif_str).unwrap_or_else(|_| json!({}));
        Ok(Asset {
            id: row.get(0)?,
            vault_id: row.get(1)?,
            uploaded_by_user_id: row.get(2)?,
            rel_path: row.get(3)?,
            sha256: row.get(4)?,
            mime_type: row.get(5)?,
            media_type: row.get(6)?,
            width: row.get(7)?,
            height: row.get(8)?,
            camera_make: row.get(9)?,
            camera_model: row.get(10)?,
            exif,
            place_city: row.get(39)?,
            place_country: row.get(40)?,
            place_country_code: row.get(41)?,
            place_name: row.get(42)?,
            place_name_zh: row.get(43)?,
            latitude: row.get(12)?,
            longitude: row.get(13)?,
            is_favorite: row.get::<_, i64>(14)? != 0,
            is_archived: row.get::<_, i64>(15)? != 0,
            rating: row.get(16)?,
            caption: row.get(17)?,
            ocr_text: row.get(18)?,
            dominant_color: row.get(19)?,
            quality_score: row.get(20)?,
            is_blurry: row.get::<_, i64>(21)? != 0,
            vision_indexed_at: row
                .get::<_, Option<String>>(22)?
                .map(|s| Self::parse_ts(&s)),
            tags: Vec::new(),
            has_recipe: row.get::<_, i64>(28)? != 0,
            taken_at: row
                .get::<_, Option<String>>(23)?
                .map(|s| Self::parse_ts(&s)),
            trashed_at: row
                .get::<_, Option<String>>(24)?
                .map(|s| Self::parse_ts(&s)),
            trashed_by_user_id: row.get(25)?,
            trash_reason: row.get(26)?,
            created_at: Self::parse_ts(&row.get::<_, String>(27)?),
            stack_id: row.get(29)?,
            stack_role: row.get(30)?,
            stack_pinned: row.get::<_, i64>(31)? != 0,
            file_size: row.get(32)?,
            file_mtime_ms: row.get(33)?,
            duration_ms: row.get(34)?,
            trash_expires_at: row
                .get::<_, Option<String>>(35)?
                .map(|s| Self::parse_ts(&s)),
            recipe_id: row.get(36)?,
            aesthetic_score: row.get(37)?,
            ai_caption_generated: row.get::<_, i64>(38)? != 0,
            trip_folder: String::new(),
            stack_count: 1,
            has_raw: false,
            has_edit: false,
        })
        .map(|mut a| {
            a.trip_folder = stack::trip_folder(&a.rel_path);
            a.has_raw = a.stack_role == "negative";
            a.has_edit = a.stack_role == "edit" || a.stack_role == "recipe";
            a
        })
    }

    fn get_asset_inner(conn: &Connection, asset_id: &str) -> Result<Asset> {
        let sql = format!("SELECT {ASSET_SELECT_COLS} FROM assets a WHERE a.id = ?1");
        let mut asset = conn
            .query_row(&sql, params![asset_id], Self::row_to_asset)
            .optional()?
            .ok_or_else(|| MoraError::NotFound(format!("asset {asset_id}")))?;
        asset.tags = Self::get_tags_inner(conn, asset_id)?;
        Ok(asset)
    }

    pub fn trash_asset(
        &self,
        asset_id: &str,
        actor_user_id: &str,
        reason: Option<String>,
    ) -> Result<Asset> {
        let conn = self.conn.lock().unwrap();
        Self::trash_asset_inner(&conn, asset_id, actor_user_id, reason)
    }

    fn trash_asset_inner(
        conn: &Connection,
        asset_id: &str,
        actor_user_id: &str,
        reason: Option<String>,
    ) -> Result<Asset> {
        let asset = Self::get_asset_inner(conn, asset_id)?;
        let role = Self::get_member_role_inner(conn, &asset.vault_id, actor_user_id)?.ok_or_else(
            || MoraError::Forbidden("actor is not a member of asset vault".to_string()),
        )?;

        if !role.can_trash_asset(&asset.uploaded_by_user_id, actor_user_id) {
            return Err(MoraError::Forbidden(format!(
                "role '{}' cannot trash asset uploaded by '{}'",
                role.as_str(),
                asset.uploaded_by_user_id
            )));
        }

        let now = Utc::now();
        let expires = now + Duration::days(TRASH_RETENTION_DAYS);
        conn.execute(
            "UPDATE assets SET trashed_at = ?1, trashed_by_user_id = ?2, trash_reason = ?3,
                    trash_expires_at = ?4
             WHERE id = ?5 AND trashed_at IS NULL",
            params![
                now.to_rfc3339(),
                actor_user_id,
                reason,
                expires.to_rfc3339(),
                asset_id
            ],
        )?;
        Self::write_audit(
            conn,
            actor_user_id,
            "asset.trashed",
            "asset",
            asset_id,
            json!({ "vault_id": asset.vault_id, "reason": reason }),
        )?;
        Self::get_asset_inner(conn, asset_id)
    }

    /// Expand ids to every layer of their stacks (`scope = "stack"`) or keep as-is (`"layer"`).
    fn expand_scope(
        conn: &Connection,
        asset_ids: &[String],
        stack_ids: &[String],
        scope: &str,
        trashed: bool,
    ) -> Result<Vec<String>> {
        let mut stacks: Vec<String> = stack_ids.to_vec();
        let mut out: Vec<String> = Vec::new();
        for id in asset_ids {
            if scope == "layer" {
                out.push(id.clone());
            } else if let Some(sid) = conn
                .query_row(
                    "SELECT stack_id FROM assets WHERE id = ?1",
                    params![id],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            {
                stacks.push(sid);
            }
        }
        stacks.sort();
        stacks.dedup();
        let cond = if trashed {
            "trashed_at IS NOT NULL"
        } else {
            "trashed_at IS NULL"
        };
        let mut stmt = conn.prepare(&format!(
            "SELECT id FROM assets WHERE stack_id = ?1 AND {cond}"
        ))?;
        for sid in &stacks {
            for row in stmt.query_map(params![sid], |r| r.get::<_, String>(0))? {
                out.push(row?);
            }
        }
        out.sort();
        out.dedup();
        Ok(out)
    }

    /// Move to Shared Trash (DB only, zero disk I/O). Returns trashed asset ids.
    pub fn trash_assets(
        &self,
        asset_ids: &[String],
        actor_user_id: &str,
        scope: &str,
        reason: Option<String>,
    ) -> Result<Vec<String>> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let ids = Self::expand_scope(&tx, asset_ids, &[], scope, false)?;
        for id in &ids {
            Self::trash_asset_inner(&tx, id, actor_user_id, reason.clone())?;
        }
        tx.commit()?;
        Ok(ids)
    }

    /// Restore from Shared Trash. Both `owner` and `co_admin` may restore anything.
    pub fn restore_assets(
        &self,
        asset_ids: &[String],
        stack_ids: &[String],
        actor_user_id: &str,
        scope: &str,
    ) -> Result<Vec<String>> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let ids = Self::expand_scope(&tx, asset_ids, stack_ids, scope, true)?;
        for id in &ids {
            let asset = Self::get_asset_inner(&tx, id)?;
            let role = Self::get_member_role_inner(&tx, &asset.vault_id, actor_user_id)?
                .ok_or_else(|| MoraError::Forbidden("actor is not a member of vault".into()))?;
            if !role.can_trash_asset(&asset.uploaded_by_user_id, actor_user_id) {
                return Err(MoraError::Forbidden(
                    "insufficient permissions to restore asset".into(),
                ));
            }
            tx.execute(
                "UPDATE assets SET trashed_at = NULL, trashed_by_user_id = NULL, trash_reason = NULL,
                        trash_expires_at = NULL WHERE id = ?1",
                params![id],
            )?;
            Self::write_audit(
                &tx,
                actor_user_id,
                "asset.restored",
                "asset",
                id,
                json!({ "vault_id": asset.vault_id }),
            )?;
        }
        tx.commit()?;
        Ok(ids)
    }

    pub fn restore_asset(&self, asset_id: &str, actor_user_id: &str) -> Result<Asset> {
        self.restore_assets(&[asset_id.to_string()], &[], actor_user_id, "layer")?;
        self.get_asset(asset_id)
    }

    pub fn trash_summary(&self, vault_id: &str) -> Result<TrashSummary> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row(
            "SELECT COUNT(*), COUNT(DISTINCT stack_id),
                    COALESCE(SUM(CASE WHEN stack_role != 'recipe' THEN file_size ELSE 0 END), 0)
             FROM assets WHERE vault_id = ?1 AND trashed_at IS NOT NULL",
            params![vault_id],
            |r| {
                Ok(TrashSummary {
                    count: r.get(0)?,
                    stack_count: r.get(1)?,
                    total_bytes: r.get(2)?,
                })
            },
        )?)
    }

    /// Trashed asset ids (optionally limited to one vault), purge order: virtual copies first.
    pub fn list_trashed_ids(&self, vault_id: Option<&str>) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id FROM assets WHERE trashed_at IS NOT NULL AND (?1 IS NULL OR vault_id = ?1)
             ORDER BY stack_role = 'recipe' DESC",
        )?;
        let rows = stmt
            .query_map(params![vault_id], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    pub fn list_expired_trash_ids(&self) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id FROM assets WHERE trashed_at IS NOT NULL AND trash_expires_at IS NOT NULL
               AND trash_expires_at < ?1 ORDER BY stack_role = 'recipe' DESC",
        )?;
        let rows = stmt
            .query_map(params![Utc::now().to_rfc3339()], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Permission + state check before a permanent purge. Returns the asset and its vault.
    pub fn check_purge(&self, asset_id: &str, actor_user_id: &str) -> Result<(Asset, Vault)> {
        let conn = self.conn.lock().unwrap();
        let asset = Self::get_asset_inner(&conn, asset_id)?;
        if asset.trashed_at.is_none() {
            return Err(MoraError::BadRequest(
                "asset must be moved to Shared Trash before permanent purge".to_string(),
            ));
        }
        Self::require_role(&conn, &asset.vault_id, actor_user_id, |r| {
            r.can_manage_vault()
        })
        .map_err(|_| {
            MoraError::Forbidden("only owner or co_admin can permanently purge Shared Trash".into())
        })?;
        let vault = conn.query_row(
            "SELECT id, name, kind, root_path, read_only_fs, created_at FROM vaults WHERE id = ?1",
            params![asset.vault_id],
            Self::row_to_vault,
        )?;
        Ok((asset, vault))
    }

    /// Delete the DB row of a purged asset (the caller already unlinked the file).
    pub fn delete_purged_asset(&self, asset_id: &str, actor_user_id: &str) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let asset = Self::get_asset_inner(&tx, asset_id)?;
        if asset.stack_role != "recipe" {
            // Re-point virtual copies to another physical layer, or drop them with the source.
            let other = Self::stack_pick_inner(&tx, &asset.stack_id, SOURCE_ORDER_SQL, false)?
                .filter(|id| id != asset_id);
            match other {
                Some(new_src) => {
                    tx.execute(
                        "UPDATE recipes SET asset_id = ?1 WHERE asset_id = ?2
                           AND id IN (SELECT recipe_id FROM assets WHERE recipe_id IS NOT NULL)",
                        params![new_src, asset_id],
                    )?;
                }
                None => {
                    tx.execute(
                        "DELETE FROM assets WHERE recipe_id IN (SELECT id FROM recipes WHERE asset_id = ?1)",
                        params![asset_id],
                    )?;
                }
            }
        }
        if let Some(rid) = &asset.recipe_id {
            tx.execute("DELETE FROM recipes WHERE id = ?1", params![rid])?;
        }
        tx.execute(
            "DELETE FROM assets_fts WHERE asset_id = ?1",
            params![asset_id],
        )?;
        tx.execute("DELETE FROM assets WHERE id = ?1", params![asset_id])?;
        Self::write_audit(
            &tx,
            actor_user_id,
            "asset.purged",
            "asset",
            asset_id,
            json!({ "vault_id": asset.vault_id, "rel_path": asset.rel_path, "bytes": asset.file_size }),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Roots of every registered vault (purge safety check).
    pub fn vault_roots(&self) -> Result<Vec<String>> {
        Ok(self
            .list_vaults()?
            .into_iter()
            .filter_map(|v| v.root_path)
            .collect())
    }

    // -----------------------------------------------------------------------
    // Vision Indexing, Semantic Vector Search, FTS5 & People/Pets Clustering
    // -----------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub fn store_vision_result(
        &self,
        asset_id: &str,
        model_name: &str,
        embedding: &[f32],
        ocr_text: &str,
        dominant_color: Option<&str>,
        quality_score: Option<f64>,
        is_blurry: bool,
        auto_tags: &[String],
        detections: &[VisionDetection],
    ) -> Result<Vec<AssetDetection>> {
        let conn = self.conn.lock().unwrap();
        let tx = conn.unchecked_transaction()?;
        let now = Utc::now().to_rfc3339();

        tx.execute(
            "UPDATE assets SET
                ocr_text = ?1,
                dominant_color = COALESCE(?2, dominant_color),
                quality_score = COALESCE(?3, quality_score),
                is_blurry = ?4,
                vision_indexed_at = ?5
             WHERE id = ?6",
            params![
                ocr_text,
                dominant_color,
                quality_score,
                if is_blurry { 1 } else { 0 },
                now,
                asset_id
            ],
        )?;

        if !embedding.is_empty() {
            tx.execute(
                "INSERT INTO asset_embeddings (asset_id, model_name, dim, vector_blob, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(asset_id) DO UPDATE SET
                    model_name = excluded.model_name,
                    dim = excluded.dim,
                    vector_blob = excluded.vector_blob,
                    updated_at = excluded.updated_at",
                params![
                    asset_id,
                    model_name,
                    embedding.len() as i64,
                    f32_slice_to_bytes(embedding),
                    now
                ],
            )?;
        }

        // Refresh auto-tags without removing user tags
        tx.execute(
            "DELETE FROM asset_tags WHERE asset_id = ?1 AND source = 'vision'",
            params![asset_id],
        )?;
        Self::add_asset_tags_inner(&tx, asset_id, auto_tags, "vision")?;

        // Replace detections for this asset and assign to existing/new People & Pets clusters
        tx.execute(
            "DELETE FROM asset_detections WHERE asset_id = ?1",
            params![asset_id],
        )?;

        let mut saved_detections = Vec::new();
        for (kind, label, bbox, conf, det_emb) in detections {
            let det_id = Self::new_id("det");
            let entity_id = Self::assign_or_create_entity(&tx, kind, label, &det_id, det_emb)?;
            let blob = if det_emb.is_empty() {
                None
            } else {
                Some(f32_slice_to_bytes(det_emb))
            };
            tx.execute(
                "INSERT INTO asset_detections (
                    id, asset_id, entity_id, kind, label,
                    bbox_x1, bbox_y1, bbox_x2, bbox_y2, confidence, embedding_blob, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    det_id, asset_id, entity_id, kind, label, bbox[0], bbox[1], bbox[2], bbox[3],
                    conf, blob, now
                ],
            )?;
            saved_detections.push(AssetDetection {
                id: det_id,
                asset_id: asset_id.to_string(),
                entity_id: Some(entity_id),
                entity_name: None,
                kind: kind.clone(),
                label: label.clone(),
                bbox: *bbox,
                confidence: *conf,
                manual_lock: false,
                created_at: Utc::now(),
            });
        }

        tx.commit()?;
        Ok(saved_detections)
    }

    fn assign_or_create_entity(
        conn: &Connection,
        kind: &str,
        species: &str,
        detection_id: &str,
        emb: &[f32],
    ) -> Result<String> {
        let threshold: f32 = if kind == "person" { 0.60 } else { 0.72 };
        if !emb.is_empty() {
            let mut stmt = conn.prepare(
                "SELECT id, centroid_blob FROM entities
                 WHERE kind = ?1 AND species = ?2 AND centroid_blob IS NOT NULL",
            )?;
            let mut best: Option<(String, f32)> = None;
            for row in stmt.query_map(params![kind, species], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
            })? {
                let (eid, blob) = row?;
                let centroid = bytes_to_f32_vec(&blob);
                let sim = cosine_similarity(emb, &centroid);
                if sim >= threshold && best.as_ref().map(|b| sim > b.1).unwrap_or(true) {
                    best = Some((eid, sim));
                }
            }
            if let Some((matched_id, _)) = best {
                return Ok(matched_id);
            }
        }

        let entity_id = Self::new_id(if kind == "person" { "per" } else { "pet" });
        let now = Utc::now().to_rfc3339();
        let blob = if emb.is_empty() {
            None
        } else {
            Some(f32_slice_to_bytes(emb))
        };
        conn.execute(
            "INSERT INTO entities (id, kind, species, name, cover_detection_id, centroid_blob, hidden, created_at)
             VALUES (?1, ?2, ?3, NULL, ?4, ?5, 0, ?6)",
            params![entity_id, kind, species, detection_id, blob, now],
        )?;
        Ok(entity_id)
    }

    pub fn list_entities(&self, kind_filter: Option<&str>) -> Result<Vec<EntityCluster>> {
        self.list_entities_filtered(kind_filter, false)
    }

    pub fn list_entities_filtered(
        &self,
        kind_filter: Option<&str>,
        include_hidden: bool,
    ) -> Result<Vec<EntityCluster>> {
        let conn = self.conn.lock().unwrap();
        let where_clause = match (kind_filter.is_some(), include_hidden) {
            (true, false) => "WHERE e.hidden = 0 AND e.kind = ?1",
            (false, false) => "WHERE e.hidden = 0",
            (true, true) => "WHERE e.kind = ?1",
            (false, true) => "",
        };
        let sql = format!(
            "SELECT e.id, e.kind, e.species, e.name, e.cover_detection_id,
                    (SELECT d.asset_id FROM asset_detections d WHERE d.id = e.cover_detection_id LIMIT 1) AS cover_asset_id,
                    e.hidden,
                    COUNT(DISTINCT a.id) AS asset_count,
                    e.created_at
             FROM entities e
             LEFT JOIN asset_detections d ON d.entity_id = e.id
             LEFT JOIN assets a ON a.id = d.asset_id AND a.trashed_at IS NULL
             {where_clause}
             GROUP BY e.id
             HAVING asset_count > 0
             ORDER BY asset_count DESC, e.created_at ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let map_row = |r: &rusqlite::Row<'_>| {
            Ok(EntityCluster {
                id: r.get(0)?,
                kind: r.get(1)?,
                species: r.get(2)?,
                name: r.get(3)?,
                cover_detection_id: r.get(4)?,
                cover_asset_id: r.get(5)?,
                hidden: r.get::<_, i64>(6)? != 0,
                asset_count: r.get(7)?,
                created_at: Self::parse_ts(&r.get::<_, String>(8)?),
            })
        };
        let rows = if let Some(k) = kind_filter {
            stmt.query_map(params![k], map_row)?
                .collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            stmt.query_map([], map_row)?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        Ok(rows)
    }

    pub fn rename_entity(
        &self,
        entity_id: &str,
        name: Option<String>,
        hidden: Option<bool>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        if let Some(n) = name {
            let trimmed = n.trim().to_string();
            let val = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            };
            conn.execute(
                "UPDATE entities SET name = ?1 WHERE id = ?2",
                params![val, entity_id],
            )?;
        }
        if let Some(h) = hidden {
            conn.execute(
                "UPDATE entities SET hidden = ?1 WHERE id = ?2",
                params![if h { 1 } else { 0 }, entity_id],
            )?;
        }
        Ok(())
    }

    pub fn set_entity_cover(&self, entity_id: &str, cover_detection_id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE entities SET cover_detection_id = ?1 WHERE id = ?2",
            params![cover_detection_id, entity_id],
        )?;
        Ok(())
    }

    pub fn merge_entities(&self, source_id: &str, target_id: &str) -> Result<()> {
        if source_id == target_id {
            return Err(MoraError::BadRequest(
                "cannot merge entity into itself".into(),
            ));
        }
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE asset_detections SET entity_id = ?1 WHERE entity_id = ?2",
            params![target_id, source_id],
        )?;
        conn.execute("DELETE FROM entities WHERE id = ?1", params![source_id])?;
        Ok(())
    }

    pub fn list_entity_assets(&self, entity_id: &str) -> Result<Vec<Asset>> {
        let conn = self.conn.lock().unwrap();
        let sql = format!(
            "SELECT DISTINCT {ASSET_SELECT_COLS}
             FROM assets a
             JOIN asset_detections d ON d.asset_id = a.id
             WHERE d.entity_id = ?1 AND a.trashed_at IS NULL
             ORDER BY COALESCE(a.taken_at, a.created_at) DESC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(params![entity_id], Self::row_to_asset)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Self::hydrate_assets(&conn, rows)
    }

    pub fn list_asset_detections(&self, asset_id: &str) -> Result<Vec<AssetDetection>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT d.id, d.asset_id, d.entity_id, e.name, d.kind, d.label,
                    d.bbox_x1, d.bbox_y1, d.bbox_x2, d.bbox_y2, d.confidence, d.created_at,
                    d.manual_lock
             FROM asset_detections d
             LEFT JOIN entities e ON e.id = d.entity_id
             WHERE d.asset_id = ?1
             ORDER BY d.confidence DESC",
        )?;
        let rows = stmt
            .query_map(params![asset_id], |r| {
                Ok(AssetDetection {
                    id: r.get(0)?,
                    asset_id: r.get(1)?,
                    entity_id: r.get(2)?,
                    entity_name: r.get(3)?,
                    kind: r.get(4)?,
                    label: r.get(5)?,
                    bbox: [r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?],
                    confidence: r.get(10)?,
                    manual_lock: r.get::<_, i64>(12)? != 0,
                    created_at: Self::parse_ts(&r.get::<_, String>(11)?),
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_detection(&self, detection_id: &str) -> Result<AssetDetection> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT d.id, d.asset_id, d.entity_id, e.name, d.kind, d.label,
                    d.bbox_x1, d.bbox_y1, d.bbox_x2, d.bbox_y2, d.confidence, d.created_at,
                    d.manual_lock
             FROM asset_detections d
             LEFT JOIN entities e ON e.id = d.entity_id
             WHERE d.id = ?1",
            params![detection_id],
            |r| {
                Ok(AssetDetection {
                    id: r.get(0)?,
                    asset_id: r.get(1)?,
                    entity_id: r.get(2)?,
                    entity_name: r.get(3)?,
                    kind: r.get(4)?,
                    label: r.get(5)?,
                    bbox: [r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?],
                    confidence: r.get(10)?,
                    manual_lock: r.get::<_, i64>(12)? != 0,
                    created_at: Self::parse_ts(&r.get::<_, String>(11)?),
                })
            },
        )
        .optional()?
        .ok_or_else(|| MoraError::NotFound(format!("detection {detection_id}")))
    }

    pub fn search_lexical_ids(&self, query: &str) -> Result<HashSet<String>> {
        let conn = self.conn.lock().unwrap();
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(HashSet::new());
        }
        let like = format!("%{}%", trimmed.to_lowercase());
        let mut ids = HashSet::new();

        // Scan each source once. Joining tags to detections multiplies the
        // rows per asset. SQLite LIKE already folds ASCII case, as LOWER does.
        let mut stmt = conn.prepare(
            "SELECT id FROM assets
             WHERE trashed_at IS NULL AND (
                rel_path LIKE ?1 OR caption LIKE ?1 OR ocr_text LIKE ?1 OR camera_model LIKE ?1
                OR place_city LIKE ?1 OR place_country LIKE ?1 OR place_name LIKE ?1 OR place_name_zh LIKE ?1
             )
             UNION ALL
             SELECT t.asset_id FROM asset_tags t JOIN assets a ON a.id = t.asset_id
             WHERE t.tag LIKE ?1 AND a.trashed_at IS NULL
             UNION ALL
             SELECT d.asset_id FROM entities e
             JOIN asset_detections d ON d.entity_id = e.id
             JOIN assets a ON a.id = d.asset_id
             WHERE e.name LIKE ?1 AND a.trashed_at IS NULL",
        )?;
        for row in stmt.query_map(params![like], |r| r.get::<_, String>(0))? {
            ids.insert(row?);
        }
        // LIKE only folds ASCII. For cased non-ASCII input, also compare
        // the two complete labels in Rust (e.g. ålesund against Ålesund).
        if trimmed.chars().any(|c| !c.is_ascii() && (c.is_lowercase() || c.is_uppercase())) {
            let needle = trimmed.to_lowercase();
            let mut labels = conn.prepare(
                "SELECT id, place_name, place_name_zh FROM assets
                 WHERE trashed_at IS NULL AND place_name IS NOT NULL",
            )?;
            let mut rows = labels.query([])?;
            while let Some(row) = rows.next()? {
                if row.get::<_, String>(1)?.to_lowercase().contains(&needle)
                    || row.get::<_, Option<String>>(2)?.is_some_and(|s| s.to_lowercase().contains(&needle))
                {
                    ids.insert(row.get(0)?);
                }
            }
        }
        Ok(ids)
    }

    pub fn search_facets(&self) -> Result<SearchFacets> {
        let conn = self.conn.lock().unwrap();
        let mut cameras = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT camera_model FROM assets
                 WHERE trashed_at IS NULL AND camera_model IS NOT NULL AND camera_model != ''
                 ORDER BY camera_model ASC",
            )?;
            for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
                cameras.push(row?);
            }
        }
        let mut tags = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT t.tag, COUNT(*) as cnt
                 FROM asset_tags t
                 JOIN assets a ON a.id = t.asset_id AND a.trashed_at IS NULL
                 GROUP BY t.tag
                 ORDER BY cnt DESC, t.tag ASC
                 LIMIT 40",
            )?;
            for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
                tags.push(row?);
            }
        }
        let mut years = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT substr(COALESCE(taken_at, created_at), 1, 4) as yr
                 FROM assets WHERE trashed_at IS NULL ORDER BY yr DESC",
            )?;
            for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
                years.push(row?);
            }
        }
        let geotagged_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM assets WHERE trashed_at IS NULL AND latitude IS NOT NULL AND longitude IS NOT NULL",
            [],
            |r| r.get(0),
        )?;
        let indexed_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM assets WHERE trashed_at IS NULL AND vision_indexed_at IS NOT NULL",
            [],
            |r| r.get(0),
        )?;
        let favorites_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM assets WHERE trashed_at IS NULL AND is_favorite = 1",
            [],
            |r| r.get(0),
        )?;
        let recipes_count: i64 = conn.query_row(
            "SELECT COUNT(DISTINCT asset_id) FROM recipes WHERE is_active = 1",
            [],
            |r| r.get(0),
        )?;
        Ok(SearchFacets {
            cameras,
            tags,
            years,
            geotagged_count,
            indexed_count,
            favorites_count,
            recipes_count,
        })
    }

    // -----------------------------------------------------------------------
    // Albums & Public Share Links
    // -----------------------------------------------------------------------

    pub fn create_album(
        &self,
        title: &str,
        description: &str,
        vault_id: Option<String>,
        created_by_user_id: &str,
        initial_asset_ids: &[String],
    ) -> Result<Album> {
        let conn = self.conn.lock().unwrap();
        Self::create_album_inner(
            &conn,
            title,
            description,
            vault_id,
            created_by_user_id,
            initial_asset_ids,
        )
    }

    fn create_album_inner(
        conn: &Connection,
        title: &str,
        description: &str,
        vault_id: Option<String>,
        created_by_user_id: &str,
        initial_asset_ids: &[String],
    ) -> Result<Album> {
        let now = Utc::now().to_rfc3339();
        let id = Self::new_id("alb");
        let cover = initial_asset_ids.first().cloned();
        conn.execute(
            "INSERT INTO albums (id, vault_id, title, description, cover_asset_id, created_by_user_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![id, vault_id, title, description, cover, created_by_user_id, now],
        )?;
        Self::insert_album_assets(conn, &id, initial_asset_ids, &now)?;
        Self::get_album_inner(conn, &id)
    }

    /// Append to the album's custom order (`position`); already-present assets keep theirs.
    fn insert_album_assets(
        conn: &Connection,
        album_id: &str,
        asset_ids: &[String],
        now: &str,
    ) -> Result<()> {
        let last: i64 = conn.query_row(
            "SELECT COALESCE(MAX(position), 0) FROM album_assets WHERE album_id = ?1",
            params![album_id],
            |r| r.get(0),
        )?;
        let mut ins = conn.prepare_cached(
            "INSERT OR IGNORE INTO album_assets (album_id, asset_id, added_at, position)
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        for (i, aid) in asset_ids.iter().enumerate() {
            ins.execute(params![album_id, aid, now, last + 1 + i as i64])?;
        }
        Ok(())
    }

    pub fn list_albums(&self) -> Result<Vec<Album>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "{ALBUM_SELECT} ORDER BY al.updated_at DESC, al.title ASC"
        ))?;
        let rows = stmt
            .query_map([], Self::row_to_album)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Albums holding this asset or any other layer of its stack.
    pub fn albums_for_asset(&self, asset_id: &str) -> Result<Vec<Album>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "{ALBUM_SELECT} WHERE al.id IN (
                SELECT aa.album_id FROM album_assets aa JOIN assets b ON b.id = aa.asset_id
                WHERE b.stack_id = (SELECT stack_id FROM assets WHERE id = ?1))
             ORDER BY al.title COLLATE NOCASE ASC"
        ))?;
        let rows = stmt
            .query_map(params![asset_id], Self::row_to_album)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_album(&self, album_id: &str) -> Result<Album> {
        let conn = self.conn.lock().unwrap();
        Self::get_album_inner(&conn, album_id)
    }

    fn get_album_inner(conn: &Connection, album_id: &str) -> Result<Album> {
        conn.query_row(
            &format!("{ALBUM_SELECT} WHERE al.id = ?1"),
            params![album_id],
            Self::row_to_album,
        )
        .optional()?
        .ok_or_else(|| MoraError::NotFound(format!("album {album_id}")))
    }

    fn row_to_album(r: &rusqlite::Row<'_>) -> rusqlite::Result<Album> {
        Ok(Album {
            id: r.get(0)?,
            vault_id: r.get(1)?,
            title: r.get(2)?,
            description: r.get(3)?,
            cover_asset_id: r.get(4)?,
            asset_count: r.get(5)?,
            created_by_user_id: r.get(6)?,
            created_at: Self::parse_ts(&r.get::<_, String>(7)?),
            updated_at: Self::parse_ts(&r.get::<_, String>(8)?),
            sort_order: r.get(9)?,
        })
    }

    pub fn add_assets_to_album(&self, album_id: &str, asset_ids: &[String]) -> Result<Album> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now().to_rfc3339();
        Self::insert_album_assets(&conn, album_id, asset_ids, &now)?;
        conn.execute(
            "UPDATE albums SET updated_at = ?1 WHERE id = ?2",
            params![now, album_id],
        )?;
        Self::get_album_inner(&conn, album_id)
    }

    /// Remove the whole stack (RAW + JPEG + edits) so no other layer keeps it in the album.
    pub fn remove_asset_from_album(&self, album_id: &str, asset_id: &str) -> Result<Album> {
        self.remove_assets_from_album(album_id, &[asset_id.to_string()])?;
        self.get_album(album_id)
    }

    /// Stack-aware batch removal in one transaction. Returns removed `album_assets` rows.
    pub fn remove_assets_from_album(&self, album_id: &str, asset_ids: &[String]) -> Result<usize> {
        let mut conn = self.conn.lock().unwrap();
        Self::get_album_inner(&conn, album_id)?;
        let tx = conn.transaction()?;
        let mut removed = 0;
        {
            let mut del = tx.prepare_cached(
                "DELETE FROM album_assets WHERE album_id = ?1 AND (asset_id = ?2 OR asset_id IN (
                    SELECT id FROM assets WHERE stack_id = (SELECT stack_id FROM assets WHERE id = ?2)))",
            )?;
            for aid in asset_ids {
                removed += del.execute(params![album_id, aid])?;
            }
        }
        tx.execute(
            "UPDATE albums SET updated_at = ?1 WHERE id = ?2",
            params![Utc::now().to_rfc3339(), album_id],
        )?;
        tx.commit()?;
        Ok(removed)
    }

    /// Partial update; `cover_asset_id: Some(None)` clears the explicit cover.
    pub fn update_album(
        &self,
        album_id: &str,
        title: Option<String>,
        description: Option<String>,
        cover_asset_id: Option<Option<String>>,
        sort_order: Option<String>,
    ) -> Result<Album> {
        if let Some(s) = &sort_order
            && !ALBUM_SORT_ORDERS.contains(&s.as_str())
        {
            return Err(MoraError::BadRequest(format!(
                "sort_order must be one of {}",
                ALBUM_SORT_ORDERS.join(", ")
            )));
        }
        let conn = self.conn.lock().unwrap();
        Self::get_album_inner(&conn, album_id)?;
        let set_cover = cover_asset_id.is_some();
        conn.execute(
            "UPDATE albums SET
                title = COALESCE(?2, title),
                description = COALESCE(?3, description),
                cover_asset_id = CASE WHEN ?4 THEN ?5 ELSE cover_asset_id END,
                sort_order = COALESCE(?6, sort_order),
                updated_at = ?7
             WHERE id = ?1",
            params![
                album_id,
                title,
                description,
                set_cover,
                cover_asset_id.flatten(),
                sort_order,
                Utc::now().to_rfc3339()
            ],
        )?;
        Self::get_album_inner(&conn, album_id)
    }

    pub fn delete_album(&self, album_id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM albums WHERE id = ?1", params![album_id])?;
        Ok(())
    }

    /// Album contents as stack covers (a stack is in the album if any layer is),
    /// ordered by the album's `sort_order`.
    pub fn list_album_assets(&self, album_id: &str) -> Result<Vec<Asset>> {
        let conn = self.conn.lock().unwrap();
        let sort: String = conn
            .query_row(
                "SELECT sort_order FROM albums WHERE id = ?1",
                params![album_id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default();
        let order = albums::album_order(&sort);
        let sql = format!(
            "SELECT {ASSET_SELECT_COLS}
             FROM assets a
             JOIN (SELECT b.stack_id, MIN(aa.position) AS position
                   FROM album_assets aa JOIN assets b ON b.id = aa.asset_id
                   WHERE aa.album_id = ?1 GROUP BY b.stack_id) s ON s.stack_id = a.stack_id
             WHERE a.trashed_at IS NULL AND {}
             ORDER BY {order}",
            cover_clause()
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(params![album_id], Self::row_to_asset)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Self::hydrate_assets(&conn, rows)
    }

    fn folder_album_groups(conn: &Connection) -> Result<FolderAlbums> {
        let mut groups = FolderAlbums::new();
        {
            let mut stmt = conn.prepare(
                "SELECT id, vault_id, rel_path FROM assets
                 WHERE trashed_at IS NULL AND stack_role != 'recipe'",
            )?;
            for row in stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })? {
                let (aid, vid, rel) = row?;
                let trip = stack::trip_folder(&rel);
                if !trip.is_empty() {
                    groups.entry((vid, trip)).or_default().push(aid);
                }
            }
        }
        Ok(groups)
    }

    /// Group assets by trip folder (`Albums/2024NZ` + `Edited_JPG/2024NZ` -> `2024NZ`).
    pub fn sync_folder_albums(&self, actor_user_id: &str) -> Result<Vec<Album>> {
        let conn = self.conn.lock().unwrap();
        // Drop bucket-named albums created by pre-v0.4 top-folder grouping
        conn.execute(
            "DELETE FROM albums WHERE title IN ('Albums', 'Edited_JPG')
               AND description = 'Auto-organized from vault folder'",
            [],
        )?;
        let groups = Self::folder_album_groups(&conn)?;
        let now = Utc::now().to_rfc3339();
        let tx = conn.unchecked_transaction()?;
        let mut created_or_updated = Vec::new();
        for ((vid, folder_name), asset_ids) in groups {
            let existing: Option<String> = tx
                .query_row(
                    "SELECT id FROM albums WHERE title = ?1 AND vault_id = ?2",
                    params![folder_name, vid],
                    |r| r.get(0),
                )
                .optional()?;

            let alb_id = if let Some(eid) = existing {
                let mut ins = tx.prepare_cached(
                    "INSERT OR IGNORE INTO album_assets (album_id, asset_id, added_at) VALUES (?1, ?2, ?3)",
                )?;
                for aid in &asset_ids {
                    let _ = ins.execute(params![eid, aid, now]);
                }
                eid
            } else {
                let alb = Self::create_album_inner(
                    &tx,
                    &folder_name,
                    "Auto-organized from vault folder",
                    Some(vid),
                    actor_user_id,
                    &asset_ids,
                )?;
                alb.id
            };
            created_or_updated.push(Self::get_album_inner(&tx, &alb_id)?);
        }
        tx.commit()?;
        Ok(created_or_updated)
    }

    pub fn create_shared_link(
        &self,
        title: &str,
        album_id: Option<String>,
        asset_id: Option<String>,
        allow_download: bool,
        expires_in_days: Option<i64>,
        created_by_user_id: &str,
    ) -> Result<SharedLink> {
        if album_id.is_none() && asset_id.is_none() {
            return Err(MoraError::BadRequest(
                "shared link must reference an album_id or asset_id".into(),
            ));
        }
        let conn = self.conn.lock().unwrap();
        let now = Utc::now();
        let expires_at = expires_in_days.map(|d| now + Duration::days(d.max(1)));
        let id = Self::new_id("shr");
        let token = Uuid::now_v7().simple().to_string();
        conn.execute(
            "INSERT INTO shared_links (id, token, title, album_id, asset_id, allow_download, expires_at, created_by_user_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                id,
                token,
                title,
                album_id,
                asset_id,
                if allow_download { 1 } else { 0 },
                expires_at.map(|t| t.to_rfc3339()),
                created_by_user_id,
                now.to_rfc3339()
            ],
        )?;
        Ok(SharedLink {
            id,
            token,
            title: title.to_string(),
            album_id,
            asset_id,
            allow_download,
            expires_at,
            created_by_user_id: created_by_user_id.to_string(),
            created_at: now,
        })
    }

    pub fn list_shared_links(&self) -> Result<Vec<SharedLink>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, token, title, album_id, asset_id, allow_download, expires_at, created_by_user_id, created_at
             FROM shared_links ORDER BY created_at DESC",
        )?;
        let rows = stmt
            .query_map([], Self::row_to_shared_link)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_shared_link_by_token(&self, token: &str) -> Result<SharedLink> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, token, title, album_id, asset_id, allow_download, expires_at, created_by_user_id, created_at
             FROM shared_links WHERE token = ?1",
            params![token],
            Self::row_to_shared_link,
        )
        .optional()?
        .ok_or_else(|| MoraError::NotFound("shared link not found".into()))
    }

    pub fn delete_shared_link(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM shared_links WHERE id = ?1", params![id])?;
        Ok(())
    }

    fn row_to_shared_link(r: &rusqlite::Row<'_>) -> rusqlite::Result<SharedLink> {
        Ok(SharedLink {
            id: r.get(0)?,
            token: r.get(1)?,
            title: r.get(2)?,
            album_id: r.get(3)?,
            asset_id: r.get(4)?,
            allow_download: r.get::<_, i64>(5)? != 0,
            expires_at: r.get::<_, Option<String>>(6)?.map(|s| Self::parse_ts(&s)),
            created_by_user_id: r.get(7)?,
            created_at: Self::parse_ts(&r.get::<_, String>(8)?),
        })
    }

    // -----------------------------------------------------------------------
    // Non-Destructive Darkroom Recipes
    // -----------------------------------------------------------------------

    pub fn save_recipe(
        &self,
        asset_id: &str,
        name: &str,
        nodes: Vec<RecipeNode>,
        created_by_user_id: &str,
        is_active: bool,
    ) -> Result<Recipe> {
        self.save_recipe_full(
            asset_id,
            name,
            nodes,
            json!([]),
            42,
            created_by_user_id,
            is_active,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_recipe_full(
        &self,
        asset_id: &str,
        name: &str,
        nodes: Vec<RecipeNode>,
        stages: Value,
        grain_seed: i64,
        created_by_user_id: &str,
        is_active: bool,
    ) -> Result<Recipe> {
        let conn = self.conn.lock().unwrap();
        Self::save_recipe_inner(
            &conn,
            asset_id,
            name,
            nodes,
            stages,
            grain_seed,
            created_by_user_id,
            is_active,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn save_recipe_inner(
        conn: &Connection,
        asset_id: &str,
        name: &str,
        nodes: Vec<RecipeNode>,
        stages: Value,
        grain_seed: i64,
        created_by_user_id: &str,
        is_active: bool,
    ) -> Result<Recipe> {
        let asset = Self::get_asset_inner(conn, asset_id)?;
        let role = Self::get_member_role_inner(conn, &asset.vault_id, created_by_user_id)?
            .ok_or_else(|| MoraError::Forbidden("actor is not a member of vault".to_string()))?;
        if !role.can_edit_metadata() {
            return Err(MoraError::Forbidden(
                "viewer cannot save darkroom recipes".to_string(),
            ));
        }

        // A virtual copy's recipe is edited in place.
        if let Some(rid) = asset
            .recipe_id
            .as_deref()
            .filter(|_| asset.stack_role == "recipe")
        {
            conn.execute(
                "UPDATE recipes SET name = ?1, nodes_json = ?2, stages_json = ?3, grain_seed = ?4,
                        updated_at = ?5 WHERE id = ?6",
                params![
                    name,
                    serde_json::to_string(&nodes)?,
                    serde_json::to_string(&stages)?,
                    grain_seed,
                    Utc::now().to_rfc3339(),
                    rid
                ],
            )?;
            return Self::get_recipe_inner(conn, rid);
        }

        if is_active {
            conn.execute(
                "UPDATE recipes SET is_active = 0 WHERE asset_id = ?1
                   AND id NOT IN (SELECT recipe_id FROM assets WHERE recipe_id IS NOT NULL)",
                params![asset_id],
            )?;
        }

        let now = Utc::now();
        let recipe = Recipe {
            id: Self::new_id("rcp"),
            asset_id: asset_id.to_string(),
            name: name.to_string(),
            is_active,
            nodes,
            stages,
            grain_seed,
            created_by_user_id: created_by_user_id.to_string(),
            updated_at: now,
        };
        conn.execute(
            "INSERT INTO recipes (id, asset_id, name, is_active, nodes_json, created_by_user_id,
                                  updated_at, stages_json, grain_seed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                recipe.id,
                recipe.asset_id,
                recipe.name,
                if recipe.is_active { 1 } else { 0 },
                serde_json::to_string(&recipe.nodes)?,
                recipe.created_by_user_id,
                now.to_rfc3339(),
                serde_json::to_string(&recipe.stages)?,
                recipe.grain_seed
            ],
        )?;
        Ok(recipe)
    }

    fn row_to_recipe(row: &rusqlite::Row<'_>) -> rusqlite::Result<Recipe> {
        let nodes: Vec<RecipeNode> =
            serde_json::from_str(&row.get::<_, String>(4)?).unwrap_or_default();
        let stages: Value = serde_json::from_str(&row.get::<_, String>(7)?).unwrap_or(json!([]));
        Ok(Recipe {
            id: row.get(0)?,
            asset_id: row.get(1)?,
            name: row.get(2)?,
            is_active: row.get::<_, i64>(3)? != 0,
            nodes,
            stages,
            grain_seed: row.get(8)?,
            created_by_user_id: row.get(5)?,
            updated_at: Self::parse_ts(&row.get::<_, String>(6)?),
        })
    }

    fn get_recipe_inner(conn: &Connection, recipe_id: &str) -> Result<Recipe> {
        conn.query_row(
            &format!("SELECT {RECIPE_COLS} FROM recipes WHERE id = ?1"),
            params![recipe_id],
            Self::row_to_recipe,
        )
        .optional()?
        .ok_or_else(|| MoraError::NotFound(format!("recipe {recipe_id}")))
    }

    pub fn get_recipe(&self, recipe_id: &str) -> Result<Recipe> {
        let conn = self.conn.lock().unwrap();
        Self::get_recipe_inner(&conn, recipe_id)
    }

    pub fn list_recipes_for_asset(&self, asset_id: &str) -> Result<Vec<Recipe>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {RECIPE_COLS} FROM recipes WHERE asset_id = ?1
               OR id = (SELECT recipe_id FROM assets WHERE id = ?1)
             ORDER BY is_active DESC, updated_at DESC"
        ))?;
        let rows = stmt
            .query_map(params![asset_id], Self::row_to_recipe)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // -----------------------------------------------------------------------
    // GPU Compute Nodes & Plugins
    // -----------------------------------------------------------------------

    pub fn upsert_compute_node(
        &self,
        name: &str,
        endpoint_url: &str,
        priority: i64,
    ) -> Result<ComputeNode> {
        let normalized = endpoint_url.trim().trim_end_matches('/').to_string();
        if !normalized.starts_with("http://") && !normalized.starts_with("https://") {
            return Err(MoraError::BadRequest(
                "endpoint_url must start with http:// or https://".to_string(),
            ));
        }
        let conn = self.conn.lock().unwrap();
        let now = Utc::now();
        let id = Self::new_id("gpu");
        conn.execute(
            "INSERT INTO compute_nodes (id, name, endpoint_url, priority, enabled, created_at)
             VALUES (?1, ?2, ?3, ?4, 1, ?5)
             ON CONFLICT(endpoint_url) DO UPDATE SET
                name = excluded.name,
                priority = excluded.priority,
                enabled = 1",
            params![id, name, normalized, priority, now.to_rfc3339()],
        )?;
        conn.query_row(
            "SELECT id, name, endpoint_url, priority, enabled, created_at
             FROM compute_nodes WHERE endpoint_url = ?1",
            params![normalized],
            Self::row_to_compute_node,
        )
        .map_err(MoraError::from)
    }

    pub fn list_compute_nodes(&self) -> Result<Vec<ComputeNode>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, endpoint_url, priority, enabled, created_at
             FROM compute_nodes ORDER BY priority ASC, created_at ASC",
        )?;
        let rows = stmt
            .query_map([], Self::row_to_compute_node)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn delete_compute_node(&self, node_id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let deleted = conn.execute("DELETE FROM compute_nodes WHERE id = ?1", params![node_id])?;
        if deleted == 0 {
            return Err(MoraError::NotFound(format!("compute node {node_id}")));
        }
        Ok(())
    }

    fn row_to_compute_node(row: &rusqlite::Row<'_>) -> rusqlite::Result<ComputeNode> {
        Ok(ComputeNode {
            id: row.get(0)?,
            name: row.get(1)?,
            endpoint_url: row.get(2)?,
            priority: row.get(3)?,
            enabled: row.get::<_, i64>(4)? != 0,
            created_at: Self::parse_ts(&row.get::<_, String>(5)?),
        })
    }

    pub fn register_plugin(&self, manifest: PluginManifest) -> Result<PluginRecord> {
        if manifest.id.trim().is_empty() || manifest.capabilities.is_empty() {
            return Err(MoraError::BadRequest(
                "plugin manifest must specify a non-empty id and at least one capability"
                    .to_string(),
            ));
        }
        for scope in &manifest.scopes {
            if FORBIDDEN_PLUGIN_SCOPES.contains(&scope.as_str()) {
                return Err(MoraError::Forbidden(format!(
                    "scope '{scope}' is forbidden by Mora safety policy; use 'proposals:create'"
                )));
            }
        }

        let conn = self.conn.lock().unwrap();
        let now_str = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO plugins (
                id, name, version, protocol_version, license, author, homepage,
                capabilities_json, execution_modes_json, endpoint_url,
                scopes_json, ui_schema_json, enabled, registered_at, last_seen_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 1, ?13, ?13)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                version = excluded.version,
                protocol_version = excluded.protocol_version,
                license = excluded.license,
                author = excluded.author,
                homepage = excluded.homepage,
                capabilities_json = excluded.capabilities_json,
                execution_modes_json = excluded.execution_modes_json,
                endpoint_url = excluded.endpoint_url,
                scopes_json = excluded.scopes_json,
                ui_schema_json = excluded.ui_schema_json,
                last_seen_at = excluded.last_seen_at",
            params![
                manifest.id,
                manifest.name,
                manifest.version,
                manifest.protocol_version,
                manifest.license,
                manifest.author,
                manifest.homepage,
                serde_json::to_string(&manifest.capabilities)?,
                serde_json::to_string(&manifest.execution_modes)?,
                manifest.endpoint_url,
                serde_json::to_string(&manifest.scopes)?,
                serde_json::to_string(&manifest.ui_schema)?,
                now_str
            ],
        )?;
        Self::get_plugin_inner(&conn, &manifest.id)
    }

    pub fn get_plugin(&self, plugin_id: &str) -> Result<PluginRecord> {
        let conn = self.conn.lock().unwrap();
        Self::get_plugin_inner(&conn, plugin_id)
    }

    fn get_plugin_inner(conn: &Connection, plugin_id: &str) -> Result<PluginRecord> {
        conn.query_row(
            "SELECT id, name, version, protocol_version, license, author, homepage,
                    capabilities_json, execution_modes_json, endpoint_url,
                    scopes_json, ui_schema_json, enabled, registered_at, last_seen_at, config_json
             FROM plugins WHERE id = ?1",
            params![plugin_id],
            Self::row_to_plugin,
        )
        .optional()?
        .ok_or_else(|| MoraError::NotFound(format!("plugin {plugin_id}")))
    }

    pub fn update_plugin(
        &self,
        plugin_id: &str,
        enabled: Option<bool>,
        config: Option<Value>,
    ) -> Result<PluginRecord> {
        let conn = self.conn.lock().unwrap();
        Self::get_plugin_inner(&conn, plugin_id)?;
        if let Some(e) = enabled {
            conn.execute(
                "UPDATE plugins SET enabled = ?1 WHERE id = ?2",
                params![e as i64, plugin_id],
            )?;
        }
        if let Some(c) = config {
            conn.execute(
                "UPDATE plugins SET config_json = ?1 WHERE id = ?2",
                params![serde_json::to_string(&c)?, plugin_id],
            )?;
        }
        Self::get_plugin_inner(&conn, plugin_id)
    }

    pub fn list_plugins(&self) -> Result<Vec<PluginRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, version, protocol_version, license, author, homepage,
                    capabilities_json, execution_modes_json, endpoint_url,
                    scopes_json, ui_schema_json, enabled, registered_at, last_seen_at, config_json
             FROM plugins ORDER BY name ASC",
        )?;
        let rows = stmt
            .query_map([], Self::row_to_plugin)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    fn row_to_plugin(row: &rusqlite::Row<'_>) -> rusqlite::Result<PluginRecord> {
        let capabilities: Vec<String> =
            serde_json::from_str(&row.get::<_, String>(7)?).unwrap_or_default();
        let execution_modes: Vec<String> =
            serde_json::from_str(&row.get::<_, String>(8)?).unwrap_or_default();
        let scopes: Vec<String> =
            serde_json::from_str(&row.get::<_, String>(10)?).unwrap_or_default();
        let ui_schema: Value =
            serde_json::from_str(&row.get::<_, String>(11)?).unwrap_or(Value::Null);
        Ok(PluginRecord {
            manifest: PluginManifest {
                id: row.get(0)?,
                name: row.get(1)?,
                version: row.get(2)?,
                protocol_version: row.get(3)?,
                license: row.get(4)?,
                author: row.get(5)?,
                homepage: row.get(6)?,
                capabilities,
                execution_modes,
                endpoint_url: row.get(9)?,
                scopes,
                ui_schema,
            },
            enabled: row.get::<_, i64>(12)? != 0,
            config: serde_json::from_str(&row.get::<_, String>(15)?).unwrap_or_else(|_| json!({})),
            registered_at: Self::parse_ts(&row.get::<_, String>(13)?),
            last_seen_at: Self::parse_ts(&row.get::<_, String>(14)?),
        })
    }

    // -----------------------------------------------------------------------
    // Durable Pull Queue
    // -----------------------------------------------------------------------

    pub fn enqueue_job(&self, req: NewJob) -> Result<Job> {
        if req.capability.trim().is_empty() {
            return Err(MoraError::BadRequest(
                "job capability must not be empty".to_string(),
            ));
        }
        let conn = self.conn.lock().unwrap();
        let now = Utc::now();
        let id = Self::new_id("job");
        let max_attempts = req.max_attempts.max(1);
        conn.execute(
            "INSERT INTO jobs (
                id, capability, target_plugin_id, asset_id, payload_json,
                status, priority, attempts, max_attempts, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, 'queued', ?6, 0, ?7, ?8, ?8)",
            params![
                id,
                req.capability,
                req.target_plugin_id,
                req.asset_id,
                serde_json::to_string(&req.payload)?,
                req.priority,
                max_attempts,
                now.to_rfc3339()
            ],
        )?;
        Self::get_job_inner(&conn, &id)
    }

    pub fn claim_jobs(&self, req: ClaimJobsRequest) -> Result<Vec<Job>> {
        if req.capabilities.is_empty() {
            return Ok(vec![]);
        }
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let lease_expires =
            (now + Duration::seconds(req.lease_seconds.clamp(10, 3600))).to_rfc3339();

        tx.execute(
            "UPDATE plugins SET last_seen_at = ?1 WHERE id = ?2",
            params![now_str, req.plugin_id],
        )?;

        tx.execute(
            "UPDATE jobs
             SET status = CASE WHEN attempts >= max_attempts THEN 'failed' ELSE 'queued' END,
                 leased_by_worker_id = NULL,
                 lease_expires_at = NULL,
                 last_error = COALESCE(last_error, 'lease expired'),
                 updated_at = ?1
             WHERE status = 'leased' AND lease_expires_at IS NOT NULL AND lease_expires_at <= ?1",
            params![now_str],
        )?;

        let mut candidates = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT id, capability, target_plugin_id
                 FROM jobs WHERE status = 'queued'
                 ORDER BY priority DESC, created_at ASC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?;
            let limit = req.max_jobs.clamp(1, 32) as usize;
            for item in rows {
                let (id, cap, target_plugin) = item?;
                let cap_ok = req.capabilities.iter().any(|c| c == &cap);
                let plugin_ok = target_plugin
                    .as_deref()
                    .map(|p| p == req.plugin_id)
                    .unwrap_or(true);
                if cap_ok && plugin_ok {
                    candidates.push(id);
                    if candidates.len() >= limit {
                        break;
                    }
                }
            }
        }

        let mut claimed = Vec::with_capacity(candidates.len());
        for job_id in candidates {
            tx.execute(
                "UPDATE jobs
                 SET status = 'leased',
                     attempts = attempts + 1,
                     leased_by_worker_id = ?1,
                     lease_expires_at = ?2,
                     updated_at = ?3
                 WHERE id = ?4 AND status = 'queued'",
                params![req.worker_id, lease_expires, now_str, job_id],
            )?;
            claimed.push(Self::get_job_inner(&tx, &job_id)?);
        }

        tx.commit()?;
        Ok(claimed)
    }

    pub fn heartbeat_job(&self, job_id: &str, worker_id: &str, lease_seconds: i64) -> Result<Job> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now();
        let expires = (now + Duration::seconds(lease_seconds.clamp(10, 3600))).to_rfc3339();
        let updated = conn.execute(
            "UPDATE jobs
             SET lease_expires_at = ?1, updated_at = ?2
             WHERE id = ?3 AND status = 'leased' AND leased_by_worker_id = ?4",
            params![expires, now.to_rfc3339(), job_id, worker_id],
        )?;
        if updated == 0 {
            return Err(MoraError::Conflict(format!(
                "job {job_id} is not leased by worker {worker_id}"
            )));
        }
        Self::get_job_inner(&conn, job_id)
    }

    pub fn complete_job(&self, job_id: &str, worker_id: &str, result: Value) -> Result<Job> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now().to_rfc3339();
        let updated = conn.execute(
            "UPDATE jobs
             SET status = 'completed',
                 result_json = ?1,
                 lease_expires_at = NULL,
                 updated_at = ?2
             WHERE id = ?3 AND status = 'leased' AND leased_by_worker_id = ?4",
            params![serde_json::to_string(&result)?, now, job_id, worker_id],
        )?;
        if updated == 0 {
            return Err(MoraError::Conflict(format!(
                "job {job_id} is not actively leased by worker {worker_id}"
            )));
        }
        Self::get_job_inner(&conn, job_id)
    }

    pub fn fail_job(
        &self,
        job_id: &str,
        worker_id: &str,
        error_msg: &str,
        retryable: bool,
    ) -> Result<Job> {
        let conn = self.conn.lock().unwrap();
        let job = Self::get_job_inner(&conn, job_id)?;
        if job.status != JobStatus::Leased || job.leased_by_worker_id.as_deref() != Some(worker_id)
        {
            return Err(MoraError::Conflict(format!(
                "job {job_id} is not actively leased by worker {worker_id}"
            )));
        }

        let next_status = if retryable && job.attempts < job.max_attempts {
            JobStatus::Queued
        } else {
            JobStatus::Failed
        };
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE jobs
             SET status = ?1,
                 leased_by_worker_id = NULL,
                 lease_expires_at = NULL,
                 last_error = ?2,
                 updated_at = ?3
             WHERE id = ?4",
            params![next_status.as_str(), error_msg, now, job_id],
        )?;
        Self::get_job_inner(&conn, job_id)
    }

    pub fn list_jobs(&self, limit: i64) -> Result<Vec<Job>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, capability, target_plugin_id, asset_id, payload_json, status,
                    priority, attempts, max_attempts, leased_by_worker_id, lease_expires_at,
                    result_json, last_error, created_at, updated_at
             FROM jobs ORDER BY created_at DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit.clamp(1, 200)], Self::row_to_job)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    fn get_job_inner(conn: &Connection, job_id: &str) -> Result<Job> {
        conn.query_row(
            "SELECT id, capability, target_plugin_id, asset_id, payload_json, status,
                    priority, attempts, max_attempts, leased_by_worker_id, lease_expires_at,
                    result_json, last_error, created_at, updated_at
             FROM jobs WHERE id = ?1",
            params![job_id],
            Self::row_to_job,
        )
        .optional()?
        .ok_or_else(|| MoraError::NotFound(format!("job {job_id}")))
    }

    fn row_to_job(row: &rusqlite::Row<'_>) -> rusqlite::Result<Job> {
        let payload: Value = serde_json::from_str(&row.get::<_, String>(4)?).unwrap_or(Value::Null);
        let status = JobStatus::parse(&row.get::<_, String>(5)?).unwrap_or(JobStatus::Queued);
        let result: Option<Value> = row
            .get::<_, Option<String>>(11)?
            .and_then(|s| serde_json::from_str(&s).ok());
        Ok(Job {
            id: row.get(0)?,
            capability: row.get(1)?,
            target_plugin_id: row.get(2)?,
            asset_id: row.get(3)?,
            payload,
            status,
            priority: row.get(6)?,
            attempts: row.get(7)?,
            max_attempts: row.get(8)?,
            leased_by_worker_id: row.get(9)?,
            lease_expires_at: row
                .get::<_, Option<String>>(10)?
                .map(|s| Self::parse_ts(&s)),
            result,
            last_error: row.get(12)?,
            created_at: Self::parse_ts(&row.get::<_, String>(13)?),
            updated_at: Self::parse_ts(&row.get::<_, String>(14)?),
        })
    }

    // -----------------------------------------------------------------------
    // Human Review Inbox (With REAL Proposal Execution on Approve!)
    // -----------------------------------------------------------------------

    pub fn create_proposal(&self, req: NewReviewProposal) -> Result<ReviewProposal> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now();
        let id = Self::new_id("rev");
        conn.execute(
            "INSERT INTO review_proposals (
                id, vault_id, kind, target_asset_ids_json, payload_json, rationale,
                confidence, created_by_plugin_id, status, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending', ?9)",
            params![
                id,
                req.vault_id,
                req.kind,
                serde_json::to_string(&req.target_asset_ids)?,
                serde_json::to_string(&req.payload)?,
                req.rationale,
                req.confidence,
                req.created_by_plugin_id,
                now.to_rfc3339()
            ],
        )?;
        Self::get_proposal_inner(&conn, &id)
    }

    pub fn list_proposals(
        &self,
        status_filter: Option<ProposalStatus>,
    ) -> Result<Vec<ReviewProposal>> {
        let conn = self.conn.lock().unwrap();
        let mut rows = Vec::new();
        if let Some(status) = status_filter {
            let mut stmt = conn.prepare(
                "SELECT id, vault_id, kind, target_asset_ids_json, payload_json, rationale,
                        confidence, created_by_plugin_id, status, resolved_by_user_id, created_at, resolved_at
                 FROM review_proposals WHERE status = ?1 ORDER BY created_at DESC",
            )?;
            for item in stmt.query_map(params![status.as_str()], Self::row_to_proposal)? {
                rows.push(item?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, vault_id, kind, target_asset_ids_json, payload_json, rationale,
                        confidence, created_by_plugin_id, status, resolved_by_user_id, created_at, resolved_at
                 FROM review_proposals ORDER BY created_at DESC",
            )?;
            for item in stmt.query_map([], Self::row_to_proposal)? {
                rows.push(item?);
            }
        }
        Ok(rows)
    }

    pub fn resolve_proposal(
        &self,
        proposal_id: &str,
        actor_user_id: &str,
        approve: bool,
    ) -> Result<ReviewProposal> {
        let mut guard = self.conn.lock().unwrap();
        let conn = guard.transaction()?;
        let proposal = Self::get_proposal_inner(&conn, proposal_id)?;
        let role = Self::get_member_role_inner(&conn, &proposal.vault_id, actor_user_id)?
            .ok_or_else(|| MoraError::Forbidden("actor is not a member of vault".to_string()))?;
        if !role.can_edit_metadata() {
            return Err(MoraError::Forbidden(
                "viewer cannot resolve review proposals".to_string(),
            ));
        }

        // Actually execute approved proposals atomically!
        if approve {
            match proposal.kind.as_str() {
                "add_tags" => {
                    let tags: Vec<String> = proposal
                        .payload
                        .get("tags")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|x| x.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default();
                    for aid in &proposal.target_asset_ids {
                        let _ = Self::add_asset_tags_inner(&conn, aid, &tags, "agent");
                    }
                }
                "set_caption" => {
                    if let Some(cap) = proposal.payload.get("caption").and_then(|v| v.as_str()) {
                        for aid in &proposal.target_asset_ids {
                            let _ = conn.execute(
                                "UPDATE assets SET caption = ?1 WHERE id = ?2",
                                params![cap, aid],
                            );
                            let _ = Self::sync_asset_fts(&conn, aid);
                        }
                    }
                }
                "apply_recipe" => {
                    let plugin_id = proposal
                        .payload
                        .get("plugin_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("org.moraphotos.gpu-node")
                        .to_string();
                    let params_val = proposal
                        .payload
                        .get("params")
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    let stock = params_val
                        .get("film_stock")
                        .and_then(|v| v.as_str())
                        .unwrap_or("film");
                    let name = format!("AI Suggested · {stock}");
                    let node = RecipeNode {
                        id: "n1".into(),
                        plugin_id,
                        plugin_version: "0.3.0".into(),
                        enabled: true,
                        params: params_val,
                    };
                    for aid in &proposal.target_asset_ids {
                        let _ = Self::save_recipe_inner(
                            &conn,
                            aid,
                            &name,
                            vec![node.clone()],
                            json!([]),
                            42,
                            actor_user_id,
                            true,
                        );
                    }
                }
                "create_album" => {
                    let title = proposal
                        .payload
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or("AI Curated Collection");
                    let _ = Self::create_album_inner(
                        &conn,
                        title,
                        &proposal.rationale,
                        Some(proposal.vault_id.clone()),
                        actor_user_id,
                        &proposal.target_asset_ids,
                    );
                }
                "keep_or_drop" => {
                    // Red-circle contact sheet: trash every dropped frame's whole stack.
                    let drop_ids = Self::json_ids(&proposal.payload, "drop_ids");
                    let ids = Self::expand_scope(&conn, &drop_ids, &[], "stack", false)?;
                    for id in &ids {
                        Self::trash_asset_inner(
                            &conn,
                            id,
                            actor_user_id,
                            Some(format!("Red-circle cull: {}", proposal.rationale)),
                        )?;
                    }
                }
                "story_album" => {
                    let p = &proposal.payload;
                    let ids = Self::json_ids(p, "asset_ids");
                    let title = p
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or("AI Story");
                    let album = Self::create_album_inner(
                        &conn,
                        title,
                        p.get("rationale")
                            .and_then(|v| v.as_str())
                            .unwrap_or(&proposal.rationale),
                        Some(proposal.vault_id.clone()),
                        actor_user_id,
                        &ids,
                    )?;
                    if let Some(cover) = p.get("cover_asset_id").and_then(|v| v.as_str()) {
                        conn.execute(
                            "UPDATE albums SET cover_asset_id = ?1 WHERE id = ?2",
                            params![cover, album.id],
                        )?;
                    }
                }
                "film_recommendation" => {
                    // Load the roll: one virtual copy per stack, developed on the stack's source.
                    let stock = proposal
                        .payload
                        .get("stock")
                        .and_then(|v| v.as_str())
                        .unwrap_or("kodak_portra_400");
                    let stages =
                        json!([{ "plugin": "spektrafilm", "params": { "film_stock": stock } }]);
                    let name = format!("AI Roll · {stock}");
                    for aid in &proposal.target_asset_ids {
                        let stack_id = Self::get_asset_inner(&conn, aid)?.stack_id;
                        if let Some(src) =
                            Self::stack_pick_inner(&conn, &stack_id, SOURCE_ORDER_SQL, false)?
                        {
                            Self::create_virtual_copy_inner(
                                &conn,
                                &src,
                                &name,
                                stages.clone(),
                                42,
                                actor_user_id,
                            )?;
                        }
                    }
                }
                "suggest_trash" => {
                    for aid in &proposal.target_asset_ids {
                        let _ = Self::trash_asset_inner(
                            &conn,
                            aid,
                            actor_user_id,
                            Some(format!("Approved AI proposal: {}", proposal.rationale)),
                        );
                    }
                }
                _ => {}
            }
        }

        let next_status = if approve {
            ProposalStatus::Approved
        } else {
            ProposalStatus::Rejected
        };
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "UPDATE review_proposals
             SET status = ?1, resolved_by_user_id = ?2, resolved_at = ?3
             WHERE id = ?4",
            params![next_status.as_str(), actor_user_id, now, proposal_id],
        )?;
        Self::write_audit(
            &conn,
            actor_user_id,
            if approve {
                "review.approved"
            } else {
                "review.rejected"
            },
            "review_proposal",
            proposal_id,
            json!({
                "kind": proposal.kind,
                "target_asset_ids": proposal.target_asset_ids
            }),
        )?;
        let resolved = Self::get_proposal_inner(&conn, proposal_id)?;
        conn.commit()?;
        Ok(resolved)
    }

    fn json_ids(v: &Value, key: &str) -> Vec<String> {
        v.get(key)
            .and_then(|x| x.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn get_proposal_inner(conn: &Connection, id: &str) -> Result<ReviewProposal> {
        conn.query_row(
            "SELECT id, vault_id, kind, target_asset_ids_json, payload_json, rationale,
                    confidence, created_by_plugin_id, status, resolved_by_user_id, created_at, resolved_at
             FROM review_proposals WHERE id = ?1",
            params![id],
            Self::row_to_proposal,
        )
        .optional()?
        .ok_or_else(|| MoraError::NotFound(format!("review proposal {id}")))
    }

    fn row_to_proposal(row: &rusqlite::Row<'_>) -> rusqlite::Result<ReviewProposal> {
        let target_asset_ids: Vec<String> =
            serde_json::from_str(&row.get::<_, String>(3)?).unwrap_or_default();
        let payload: Value = serde_json::from_str(&row.get::<_, String>(4)?).unwrap_or(Value::Null);
        let status =
            ProposalStatus::parse(&row.get::<_, String>(8)?).unwrap_or(ProposalStatus::Pending);
        Ok(ReviewProposal {
            id: row.get(0)?,
            vault_id: row.get(1)?,
            kind: row.get(2)?,
            target_asset_ids,
            payload,
            rationale: row.get(5)?,
            confidence: row.get(6)?,
            created_by_plugin_id: row.get(7)?,
            status,
            resolved_by_user_id: row.get(9)?,
            created_at: Self::parse_ts(&row.get::<_, String>(10)?),
            resolved_at: row
                .get::<_, Option<String>>(11)?
                .map(|s| Self::parse_ts(&s)),
        })
    }

    // -----------------------------------------------------------------------
    // Webhooks & Audit Log
    // -----------------------------------------------------------------------

    pub fn create_webhook(
        &self,
        name: &str,
        url: &str,
        secret: &str,
        events: Vec<String>,
    ) -> Result<WebhookEndpoint> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now();
        let id = Self::new_id("whk");
        conn.execute(
            "INSERT INTO webhooks (id, name, url, secret, events_json, enabled, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6)",
            params![
                id,
                name,
                url,
                secret,
                serde_json::to_string(&events)?,
                now.to_rfc3339()
            ],
        )?;
        Ok(WebhookEndpoint {
            id,
            name: name.to_string(),
            url: url.to_string(),
            events,
            enabled: true,
            created_at: now,
        })
    }

    pub fn list_webhooks(&self) -> Result<Vec<WebhookEndpoint>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, url, events_json, enabled, created_at FROM webhooks ORDER BY created_at DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let events: Vec<String> =
                    serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default();
                Ok(WebhookEndpoint {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    url: r.get(2)?,
                    events,
                    enabled: r.get::<_, i64>(4)? != 0,
                    created_at: Self::parse_ts(&r.get::<_, String>(5)?),
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn delete_webhook(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM webhooks WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn list_audit_log(&self, limit: i64) -> Result<Vec<AuditEntry>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, actor_id, action, target_type, target_id, metadata_json, created_at
             FROM audit_log ORDER BY created_at DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit.clamp(1, 200)], |r| {
                let metadata: Value =
                    serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or(Value::Null);
                Ok(AuditEntry {
                    id: r.get(0)?,
                    actor_id: r.get(1)?,
                    action: r.get(2)?,
                    target_type: r.get(3)?,
                    target_id: r.get(4)?,
                    metadata,
                    created_at: Self::parse_ts(&r.get::<_, String>(6)?),
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // -----------------------------------------------------------------------
    // Vision indexing targets (one physical layer per stack)
    // -----------------------------------------------------------------------

    /// Unindexed stack covers (physical layers only): `(asset_id, rel_path, stack_id)`.
    pub fn vision_targets(&self, force: bool) -> Result<Vec<(String, String, String)>> {
        let conn = self.conn.lock().unwrap();
        let unindexed = if force {
            "1"
        } else {
            "NOT EXISTS(SELECT 1 FROM assets c WHERE c.stack_id = a.stack_id AND c.vision_indexed_at IS NOT NULL)"
        };
        let sql = format!(
            "SELECT a.id, a.rel_path, a.stack_id FROM assets a
             WHERE a.trashed_at IS NULL AND a.stack_role != 'recipe' AND a.media_type = 'image'
               AND {unindexed}
               AND a.id = (SELECT b.id FROM assets b WHERE b.stack_id = a.stack_id
                           AND b.trashed_at IS NULL AND b.stack_role != 'recipe'
                           ORDER BY {COVER_ORDER_SQL} LIMIT 1)
             ORDER BY COALESCE(a.taken_at, a.created_at) DESC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Stack ids touched by an album.
    pub fn album_stack_ids(&self, album_id: &str) -> Result<HashSet<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT DISTINCT b.stack_id FROM album_assets aa JOIN assets b ON b.id = aa.asset_id
             WHERE aa.album_id = ?1",
        )?;
        let rows = stmt
            .query_map(params![album_id], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Live stack-cover asset ids for a trip folder (optionally within one vault).
    pub fn trip_cover_ids(&self, trip_folder: &str, vault_id: Option<&str>) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let sql = format!(
            "SELECT a.id, a.rel_path FROM assets a
             WHERE a.trashed_at IS NULL AND (?1 IS NULL OR a.vault_id = ?1) AND {}
             ORDER BY COALESCE(a.taken_at, a.created_at) ASC",
            cover_clause()
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut out = Vec::new();
        for row in stmt.query_map(params![vault_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })? {
            let (id, rel) = row?;
            if stack::trip_folder(&rel) == trip_folder {
                out.push(id);
            }
        }
        Ok(out)
    }

    // -----------------------------------------------------------------------
    // Household authentication: passwords, sessions, invites
    // -----------------------------------------------------------------------

    fn random_token() -> String {
        format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
    }

    fn row_to_user(row: &rusqlite::Row<'_>) -> rusqlite::Result<User> {
        Ok(User {
            id: row.get(0)?,
            email: row.get(1)?,
            display_name: row.get(2)?,
            role_label: row.get(3)?,
            created_at: Self::parse_ts(&row.get::<_, String>(4)?),
        })
    }

    pub fn get_user(&self, user_id: &str) -> Result<User> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, email, display_name, role_label, created_at FROM users WHERE id = ?1",
            params![user_id],
            Self::row_to_user,
        )
        .optional()?
        .ok_or_else(|| MoraError::NotFound(format!("user {user_id}")))
    }

    /// Owner account used when auth is disabled (`--dev-no-auth` / `--demo-seed`).
    pub fn first_owner_user(&self) -> Result<Option<User>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT id, email, display_name, role_label, created_at FROM users
                 ORDER BY role_label = 'owner' DESC, created_at ASC LIMIT 1",
                [],
                Self::row_to_user,
            )
            .optional()?)
    }

    pub fn any_password_set(&self) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM users WHERE password_hash IS NOT NULL",
            [],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    /// Look up by email or display name (case-insensitive) -> `(user, password_hash)`.
    pub fn find_login(&self, login: &str) -> Result<Option<(User, Option<String>)>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT id, email, display_name, role_label, created_at, password_hash FROM users
                 WHERE LOWER(email) = LOWER(?1) OR LOWER(display_name) = LOWER(?1)
                 ORDER BY password_hash IS NOT NULL DESC LIMIT 1",
                params![login.trim()],
                |r| Ok((Self::row_to_user(r)?, r.get(5)?)),
            )
            .optional()?)
    }

    pub fn set_user_credentials(
        &self,
        user_id: &str,
        email: &str,
        display_name: &str,
        role_label: &str,
        password_hash: &str,
    ) -> Result<User> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE users SET email = ?1, display_name = ?2, role_label = ?3, password_hash = ?4
                 WHERE id = ?5",
                params![email, display_name, role_label, password_hash, user_id],
            )?;
        }
        self.get_user(user_id)
    }

    pub fn create_session(
        &self,
        user_id: &str,
        user_agent: Option<&str>,
        days: i64,
    ) -> Result<String> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now();
        let token = Self::random_token();
        conn.execute(
            "INSERT INTO sessions (token, user_id, user_agent, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                token,
                user_id,
                user_agent,
                now.to_rfc3339(),
                (now + Duration::days(days)).to_rfc3339()
            ],
        )?;
        Ok(token)
    }

    pub fn session_user(&self, token: &str) -> Result<Option<User>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT u.id, u.email, u.display_name, u.role_label, u.created_at
                 FROM sessions s JOIN users u ON u.id = s.user_id
                 WHERE s.token = ?1 AND s.expires_at > ?2",
                params![token, Utc::now().to_rfc3339()],
                Self::row_to_user,
            )
            .optional()?)
    }

    pub fn delete_session(&self, token: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM sessions WHERE token = ?1", params![token])?;
        Ok(())
    }

    pub fn create_invite(
        &self,
        role: &str,
        created_by: &str,
        display_hint: Option<String>,
        days: i64,
    ) -> Result<Invite> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now();
        let invite = Invite {
            token: Self::random_token(),
            role: role.to_string(),
            created_by: created_by.to_string(),
            display_hint,
            created_at: now,
            expires_at: now + Duration::days(days),
            used_by: None,
            used_at: None,
        };
        conn.execute(
            "INSERT INTO invites (token, role, created_by, display_hint, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                invite.token,
                invite.role,
                invite.created_by,
                invite.display_hint,
                now.to_rfc3339(),
                invite.expires_at.to_rfc3339()
            ],
        )?;
        Self::write_audit(
            &conn,
            created_by,
            "invite.created",
            "invite",
            &invite.token[..8],
            json!({ "role": role }),
        )?;
        Ok(invite)
    }

    /// Valid (unused, unexpired) invite.
    pub fn get_open_invite(&self, token: &str) -> Result<Invite> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT token, role, created_by, display_hint, created_at, expires_at, used_by, used_at
             FROM invites WHERE token = ?1 AND used_by IS NULL AND expires_at > ?2",
            params![token, Utc::now().to_rfc3339()],
            |r| {
                Ok(Invite {
                    token: r.get(0)?,
                    role: r.get(1)?,
                    created_by: r.get(2)?,
                    display_hint: r.get(3)?,
                    created_at: Self::parse_ts(&r.get::<_, String>(4)?),
                    expires_at: Self::parse_ts(&r.get::<_, String>(5)?),
                    used_by: r.get(6)?,
                    used_at: r.get::<_, Option<String>>(7)?.map(|s| Self::parse_ts(&s)),
                })
            },
        )
        .optional()?
        .ok_or_else(|| MoraError::NotFound("invite is invalid, used or expired".into()))
    }

    /// Create the invited member and add them to every shared vault with the invite role.
    pub fn accept_invite(
        &self,
        token: &str,
        email: &str,
        display_name: &str,
        password_hash: &str,
    ) -> Result<User> {
        let invite = self.get_open_invite(token)?;
        let role = VaultRole::parse(&invite.role).unwrap_or(VaultRole::CoAdmin);
        let user = self.create_user_with_role(email, display_name, role.as_str())?;
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE users SET password_hash = ?1 WHERE id = ?2",
                params![password_hash, user.id],
            )?;
            conn.execute(
                "UPDATE invites SET used_by = ?1, used_at = ?2 WHERE token = ?3",
                params![user.id, Utc::now().to_rfc3339(), token],
            )?;
        }
        for v in self
            .list_vaults()?
            .into_iter()
            .filter(|v| v.kind == VaultKind::Shared)
        {
            self.add_vault_member(&v.id, &user.id, role, true)?;
        }
        Ok(user)
    }

    // -----------------------------------------------------------------------
    // System Stats
    // -----------------------------------------------------------------------

    pub fn system_stats(&self) -> Result<SystemStats> {
        let conn = self.conn.lock().unwrap();
        let count = |sql: &str| -> rusqlite::Result<i64> { conn.query_row(sql, [], |r| r.get(0)) };
        Ok(SystemStats {
            version: env!("CARGO_PKG_VERSION").to_string(),
            plugin_protocol_version: PLUGIN_PROTOCOL_VERSION.to_string(),
            vaults: count("SELECT COUNT(*) FROM vaults")?,
            active_assets: count(
                "SELECT COUNT(*) FROM assets WHERE trashed_at IS NULL AND is_archived = 0",
            )?,
            trashed_assets: count("SELECT COUNT(*) FROM assets WHERE trashed_at IS NOT NULL")?,
            archived_assets: count(
                "SELECT COUNT(*) FROM assets WHERE trashed_at IS NULL AND is_archived = 1",
            )?,
            favorites_assets: count(
                "SELECT COUNT(*) FROM assets WHERE trashed_at IS NULL AND is_favorite = 1",
            )?,
            indexed_assets: count(
                "SELECT COUNT(*) FROM assets WHERE trashed_at IS NULL AND vision_indexed_at IS NOT NULL",
            )?,
            geotagged_assets: count(
                "SELECT COUNT(*) FROM assets WHERE trashed_at IS NULL AND latitude IS NOT NULL AND longitude IS NOT NULL",
            )?,
            albums: count("SELECT COUNT(*) FROM albums")?,
            entities: count(
                "SELECT COUNT(DISTINCT e.id) FROM entities e
                 JOIN asset_detections d ON d.entity_id = e.id
                 JOIN assets a ON a.id = d.asset_id AND a.trashed_at IS NULL
                 WHERE e.hidden = 0",
            )?,
            shared_links: count("SELECT COUNT(*) FROM shared_links")?,
            plugins: count("SELECT COUNT(*) FROM plugins")?,
            compute_nodes: count("SELECT COUNT(*) FROM compute_nodes")?,
            queued_jobs: count("SELECT COUNT(*) FROM jobs WHERE status IN ('queued', 'leased')")?,
            pending_reviews: count(
                "SELECT COUNT(*) FROM review_proposals WHERE status = 'pending'",
            )?,
        })
    }
}

// ---------------------------------------------------------------------------
// v0.5: settings, BYOK AI, curator, People & Pets corrections, Vault backup index
// ---------------------------------------------------------------------------

/// A physical original eligible for the encrypted Vault backup.
#[derive(Debug, Clone)]
pub struct BackupCandidate {
    pub vault_id: String,
    pub root_path: String,
    pub rel_path: String,
    pub size: i64,
    pub mtime_ms: i64,
    pub taken_at: Option<String>,
}

impl BackupCandidate {
    pub fn file_key(&self) -> String {
        format!("{}/{}", self.vault_id, self.rel_path)
    }
}

impl MoraDb {
    pub fn get_setting(&self, key: &str) -> Result<Option<Value>> {
        let conn = self.conn.lock().unwrap();
        let raw: Option<String> = conn
            .query_row(
                "SELECT value_json FROM cloud_settings WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(raw.and_then(|s| serde_json::from_str(&s).ok()))
    }

    pub fn put_setting(&self, key: &str, value: &Value) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO cloud_settings (key, value_json, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![key, serde_json::to_string(value)?, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn delete_setting(&self, key: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM cloud_settings WHERE key = ?1", params![key])?;
        Ok(())
    }

    pub fn get_ai_config(&self) -> Result<Option<AiConfigRecord>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT provider, base_url, model, api_key_enc, key_hint, updated_at
                 FROM ai_configs WHERE id = 'default'",
                [],
                |r| {
                    Ok(AiConfigRecord {
                        provider: r.get(0)?,
                        base_url: r.get(1)?,
                        model: r.get(2)?,
                        api_key_enc: r.get(3)?,
                        key_hint: r.get(4)?,
                        updated_at: Self::parse_ts(&r.get::<_, String>(5)?),
                    })
                },
            )
            .optional()?)
    }

    pub fn put_ai_config(&self, cfg: &AiConfigRecord) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO ai_configs (id, provider, base_url, model, api_key_enc, key_hint, updated_at)
             VALUES ('default', ?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET provider = excluded.provider, base_url = excluded.base_url,
                model = excluded.model, api_key_enc = excluded.api_key_enc,
                key_hint = excluded.key_hint, updated_at = excluded.updated_at",
            params![
                cfg.provider,
                cfg.base_url,
                cfg.model,
                cfg.api_key_enc,
                cfg.key_hint,
                Utc::now().to_rfc3339()
            ],
        )?;
        Ok(())
    }

    pub fn record_curation_run(&self, run: &CurationRun) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO curation_runs (id, vault_id, scope_json, model, reviewed_count, grid_count,
                estimated_usd, proposals_created, captions_updated, created_by_user_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                run.id,
                run.vault_id,
                serde_json::to_string(&run.scope)?,
                run.model,
                run.reviewed_count,
                run.grid_count,
                run.estimated_usd,
                run.proposals_created,
                run.captions_updated,
                run.created_by_user_id,
                run.created_at.to_rfc3339()
            ],
        )?;
        Ok(())
    }

    /// Write curator output straight onto a cover. Reversible: tags carry
    /// `source = 'ai'`, and a human-written caption is never overwritten.
    pub fn apply_ai_annotation(
        &self,
        asset_id: &str,
        caption: &str,
        tags: &[String],
        aesthetic_score: f64,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE assets SET aesthetic_score = ?1,
                caption = CASE WHEN caption = '' OR ai_caption_generated = 1 THEN ?2 ELSE caption END,
                ai_caption_generated = CASE WHEN caption = '' OR ai_caption_generated = 1 THEN 1 ELSE 0 END
             WHERE id = ?3",
            params![aesthetic_score, caption, asset_id],
        )?;
        conn.execute(
            "DELETE FROM asset_tags WHERE asset_id = ?1 AND source = 'ai'",
            params![asset_id],
        )?;
        Self::add_asset_tags_inner(&conn, asset_id, tags, "ai")?;
        Ok(n > 0)
    }

    // ---- People & Pets -----------------------------------------------------

    /// Re-cluster unlocked detections of `kind` at a new cosine threshold.
    /// Locked detections seed their entities; exclusions are never violated;
    /// clusters keep the id (and so the name) of their majority old entity.
    pub fn recluster_entities(&self, kind: &str, threshold: f32) -> Result<Vec<EntityCluster>> {
        struct Det {
            id: String,
            entity_id: Option<String>,
            label: String,
            confidence: f64,
            emb: Vec<f32>,
            locked: bool,
        }
        struct Cluster {
            entity_id: Option<String>,
            label: String,
            sum: Vec<f32>,
            members: Vec<usize>,
            /// Prior entities of its members, and entities its members are excluded from.
            entities: HashSet<String>,
            excluded: HashSet<String>,
        }
        {
            let mut guard = self.conn.lock().unwrap();
            let tx = guard.transaction()?;
            let mut dets: Vec<Det> = {
                let mut stmt = tx.prepare(
                    "SELECT id, entity_id, label, confidence, embedding_blob, manual_lock
                     FROM asset_detections WHERE kind = ?1 AND embedding_blob IS NOT NULL",
                )?;
                stmt.query_map(params![kind], |r| {
                    Ok(Det {
                        id: r.get(0)?,
                        entity_id: r.get(1)?,
                        label: r.get(2)?,
                        confidence: r.get(3)?,
                        emb: bytes_to_f32_vec(&r.get::<_, Vec<u8>>(4)?),
                        locked: r.get::<_, i64>(5)? != 0,
                    })
                })?
                .collect::<std::result::Result<_, _>>()?
            };
            let mut exclusions: HashMap<String, HashSet<String>> = HashMap::new();
            {
                let mut stmt =
                    tx.prepare("SELECT detection_id, entity_id FROM entity_exclusions")?;
                for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))? {
                    let (d, e) = row?;
                    exclusions.entry(d).or_default().insert(e);
                }
            }
            let none = HashSet::new();
            let excl = |d: &Det| exclusions.get(&d.id).unwrap_or(&none);
            dets.sort_by(|a, b| b.confidence.total_cmp(&a.confidence));

            let add = |c: &mut Cluster, i: usize, d: &Det| {
                if c.sum.len() != d.emb.len() {
                    c.sum = vec![0.0; d.emb.len()];
                }
                for (s, x) in c.sum.iter_mut().zip(&d.emb) {
                    *s += x;
                }
                c.members.push(i);
                c.entities.extend(d.entity_id.clone());
                c.excluded.extend(excl(d).iter().cloned());
            };
            let fresh = |entity_id: Option<String>, label: &str| Cluster {
                entity_id,
                label: label.to_string(),
                sum: Vec::new(),
                members: Vec::new(),
                entities: HashSet::new(),
                excluded: HashSet::new(),
            };
            let mut clusters: Vec<Cluster> = Vec::new();
            for (i, d) in dets.iter().enumerate().filter(|(_, d)| d.locked) {
                let Some(eid) = &d.entity_id else { continue };
                let idx = match clusters
                    .iter()
                    .position(|c| c.entity_id.as_ref() == Some(eid))
                {
                    Some(idx) => idx,
                    None => {
                        clusters.push(fresh(Some(eid.clone()), &d.label));
                        clusters.len() - 1
                    }
                };
                add(&mut clusters[idx], i, d);
            }
            for (i, d) in dets.iter().enumerate().filter(|(_, d)| !d.locked) {
                // Never group a box with anyone it was ruled out from, either way round.
                let best = clusters
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.label == d.label)
                    .filter(|(_, c)| excl(d).is_disjoint(&c.entities))
                    .filter(|(_, c)| d.entity_id.as_ref().is_none_or(|e| !c.excluded.contains(e)))
                    .map(|(ci, c)| (ci, cosine_similarity(&d.emb, &c.sum)))
                    .filter(|(_, sim)| *sim >= threshold)
                    .max_by(|a, b| a.1.total_cmp(&b.1));
                match best {
                    Some((ci, _)) => add(&mut clusters[ci], i, d),
                    None => {
                        let mut c = fresh(None, &d.label);
                        add(&mut c, i, d);
                        clusters.push(c);
                    }
                }
            }

            // Reuse old entity ids by majority vote, biggest clusters first.
            let mut claimed: HashSet<String> = clusters
                .iter()
                .filter_map(|c| c.entity_id.clone())
                .collect();
            let mut order: Vec<usize> = (0..clusters.len()).collect();
            order.sort_by_key(|&ci| std::cmp::Reverse(clusters[ci].members.len()));
            let now = Utc::now().to_rfc3339();
            for ci in order {
                let c = &clusters[ci];
                let eid = match &c.entity_id {
                    Some(e) => e.clone(),
                    None => {
                        let mut votes: HashMap<&str, usize> = HashMap::new();
                        for &m in &c.members {
                            if let Some(e) = dets[m].entity_id.as_deref() {
                                *votes.entry(e).or_default() += 1;
                            }
                        }
                        let mut ranked: Vec<(&str, usize)> = votes.into_iter().collect();
                        ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
                        let reuse = ranked
                            .into_iter()
                            .map(|(e, _)| e)
                            .find(|e| !claimed.contains(*e) && !c.excluded.contains(*e));
                        match reuse {
                            Some(e) => e.to_string(),
                            None => {
                                let id = Self::new_id(if kind == "person" { "per" } else { "pet" });
                                tx.execute(
                                    "INSERT INTO entities (id, kind, species, name, hidden, created_at)
                                     VALUES (?1, ?2, ?3, NULL, 0, ?4)",
                                    params![id, kind, c.label, now],
                                )?;
                                id
                            }
                        }
                    }
                };
                claimed.insert(eid.clone());
                let cover = c
                    .members
                    .iter()
                    .map(|&m| &dets[m])
                    .max_by(|a, b| a.confidence.total_cmp(&b.confidence))
                    .map(|d| d.id.clone());
                tx.execute(
                    "UPDATE entities SET centroid_blob = ?1, cover_detection_id = ?2 WHERE id = ?3",
                    params![f32_slice_to_bytes(&c.sum), cover, eid],
                )?;
                for &m in c.members.iter().filter(|&&m| !dets[m].locked) {
                    tx.execute(
                        "UPDATE asset_detections SET entity_id = ?1 WHERE id = ?2",
                        params![eid, dets[m].id],
                    )?;
                }
            }
            tx.execute(
                "DELETE FROM entities WHERE kind = ?1 AND name IS NULL
                   AND NOT EXISTS (SELECT 1 FROM asset_detections d WHERE d.entity_id = entities.id)",
                params![kind],
            )?;
            tx.commit()?;
        }
        self.list_entities(Some(kind))
    }

    /// Top same-kind entity pairs by centroid similarity (mean of member embeddings).
    pub fn entity_merge_suggestions(
        &self,
        kind: &str,
        min_similarity: f32,
        limit: usize,
    ) -> Result<Vec<MergeSuggestion>> {
        let entities = self.list_entities(Some(kind))?;
        let mut sums: HashMap<String, Vec<f32>> = HashMap::new();
        {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare(
                "SELECT entity_id, embedding_blob FROM asset_detections
                 WHERE kind = ?1 AND entity_id IS NOT NULL AND embedding_blob IS NOT NULL",
            )?;
            for row in stmt.query_map(params![kind], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
            })? {
                let (eid, blob) = row?;
                let emb = bytes_to_f32_vec(&blob);
                let sum = sums.entry(eid).or_insert_with(|| vec![0.0; emb.len()]);
                if sum.len() == emb.len() {
                    for (s, x) in sum.iter_mut().zip(&emb) {
                        *s += x;
                    }
                }
            }
        }
        let mut out = Vec::new();
        for (i, a) in entities.iter().enumerate() {
            for b in &entities[i + 1..] {
                if a.species != b.species {
                    continue;
                }
                let (Some(ca), Some(cb)) = (sums.get(&a.id), sums.get(&b.id)) else {
                    continue;
                };
                let similarity = cosine_similarity(ca, cb);
                if similarity >= min_similarity {
                    out.push(MergeSuggestion {
                        entity_a: a.clone(),
                        entity_b: b.clone(),
                        similarity,
                    });
                }
            }
        }
        out.sort_by(|x, y| y.similarity.total_cmp(&x.similarity));
        out.truncate(limit);
        Ok(out)
    }

    /// Lightbox correction of one detection box. Assigning (by id or by name)
    /// locks it against re-clustering; `exclude_entity_id` records "not this
    /// one" and detaches it if it was there.
    pub fn patch_detection(
        &self,
        detection_id: &str,
        entity_id: Option<String>,
        new_name: Option<String>,
        exclude_entity_id: Option<String>,
    ) -> Result<AssetDetection> {
        {
            let mut guard = self.conn.lock().unwrap();
            let tx = guard.transaction()?;
            let (kind, label, current, emb): (String, String, Option<String>, Option<Vec<u8>>) = tx
                .query_row(
                    "SELECT kind, label, entity_id, embedding_blob FROM asset_detections WHERE id = ?1",
                    params![detection_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?
                .ok_or_else(|| MoraError::NotFound(format!("detection {detection_id}")))?;

            if let Some(ex) = &exclude_entity_id {
                tx.execute(
                    "INSERT OR IGNORE INTO entity_exclusions (detection_id, entity_id) VALUES (?1, ?2)",
                    params![detection_id, ex],
                )?;
                if current.as_deref() == Some(ex.as_str()) {
                    tx.execute(
                        "UPDATE asset_detections SET entity_id = NULL, manual_lock = 0 WHERE id = ?1",
                        params![detection_id],
                    )?;
                }
            }

            let target = match (entity_id, new_name.map(|n| n.trim().to_string())) {
                (Some(eid), _) => {
                    let ekind: String = tx
                        .query_row(
                            "SELECT kind FROM entities WHERE id = ?1",
                            params![eid],
                            |r| r.get(0),
                        )
                        .optional()?
                        .ok_or_else(|| MoraError::NotFound(format!("entity {eid}")))?;
                    if ekind != kind {
                        return Err(MoraError::BadRequest(format!(
                            "cannot put a {kind} detection into a {ekind} entity"
                        )));
                    }
                    Some(eid)
                }
                (None, Some(name)) if !name.is_empty() => {
                    let existing: Option<String> = tx
                        .query_row(
                            "SELECT id FROM entities WHERE kind = ?1 AND LOWER(name) = LOWER(?2)
                             ORDER BY created_at ASC LIMIT 1",
                            params![kind, name],
                            |r| r.get(0),
                        )
                        .optional()?;
                    Some(match existing {
                        Some(id) => id,
                        None => {
                            let id = Self::new_id(if kind == "person" { "per" } else { "pet" });
                            tx.execute(
                                "INSERT INTO entities (id, kind, species, name, cover_detection_id,
                                    centroid_blob, hidden, created_at)
                                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)",
                                params![
                                    id,
                                    kind,
                                    label,
                                    name,
                                    detection_id,
                                    emb,
                                    Utc::now().to_rfc3339()
                                ],
                            )?;
                            id
                        }
                    })
                }
                _ => None,
            };
            if let Some(t) = &target {
                tx.execute(
                    "UPDATE asset_detections SET entity_id = ?1, manual_lock = 1 WHERE id = ?2",
                    params![t, detection_id],
                )?;
                tx.execute(
                    "DELETE FROM entity_exclusions WHERE detection_id = ?1 AND entity_id = ?2",
                    params![detection_id, t],
                )?;
            }
            if target.as_ref() != current.as_ref() {
                // The old cluster must not keep this box as its avatar.
                tx.execute(
                    "UPDATE entities SET cover_detection_id = (
                        SELECT d.id FROM asset_detections d WHERE d.entity_id = entities.id
                        ORDER BY d.confidence DESC LIMIT 1)
                     WHERE cover_detection_id = ?1 AND id IS NOT ?2",
                    params![detection_id, target],
                )?;
            }
            tx.commit()?;
        }
        self.get_detection(detection_id)
    }

    // ---- Mora Vault backup index -------------------------------------------

    /// Live physical originals (never virtual copies or caches) in rooted vaults.
    pub fn backup_candidates(&self) -> Result<Vec<BackupCandidate>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT a.vault_id, v.root_path, a.rel_path, a.file_size, a.file_mtime_ms, a.taken_at
             FROM assets a JOIN vaults v ON v.id = a.vault_id
             WHERE a.stack_role != 'recipe' AND a.trashed_at IS NULL AND v.root_path IS NOT NULL
             ORDER BY COALESCE(a.taken_at, a.created_at) ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(BackupCandidate {
                    vault_id: r.get(0)?,
                    root_path: r.get(1)?,
                    rel_path: r.get(2)?,
                    size: r.get(3)?,
                    mtime_ms: r.get(4)?,
                    taken_at: r.get(5)?,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// `file_key -> (size, mtime_ms)` of everything already backed up.
    pub fn backup_index(&self) -> Result<HashMap<String, (i64, i64)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT file_key, size, mtime_ms FROM vault_backup_files")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    pub fn backup_files(&self) -> Result<Vec<BackupFile>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT vault_id, rel_path, size, mtime_ms, sha256, taken_at, segments_json
             FROM vault_backup_files ORDER BY file_key",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(BackupFile {
                    vault_id: r.get(0)?,
                    rel_path: r.get(1)?,
                    size: r.get(2)?,
                    mtime_ms: r.get(3)?,
                    sha256: r.get(4)?,
                    taken_at: r.get(5)?,
                    segments: serde_json::from_str(&r.get::<_, String>(6)?).unwrap_or(Value::Null),
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(rows)
    }

    /// Record a finished sync (called only after the manifest landed remotely).
    /// `packs`: `(pack_id_hex, plain_bytes, cipher_bytes)`.
    pub fn commit_backup(&self, files: &[BackupFile], packs: &[(String, i64, i64)]) -> Result<()> {
        let mut guard = self.conn.lock().unwrap();
        let tx = guard.transaction()?;
        let now = Utc::now().to_rfc3339();
        for (pack_id, plain, cipher) in packs {
            tx.execute(
                "INSERT OR REPLACE INTO vault_backup_packs (pack_id, plain_bytes, cipher_bytes, uploaded_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![pack_id, plain, cipher, now],
            )?;
        }
        for f in files {
            tx.execute(
                "INSERT OR REPLACE INTO vault_backup_files (file_key, vault_id, rel_path, size,
                    mtime_ms, sha256, taken_at, segments_json, backed_up_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    format!("{}/{}", f.vault_id, f.rel_path),
                    f.vault_id,
                    f.rel_path,
                    f.size,
                    f.mtime_ms,
                    f.sha256,
                    f.taken_at,
                    serde_json::to_string(&f.segments)?,
                    now
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// `{ files, plain_bytes, packs, encrypted_bytes, first_year, last_year }`
    pub fn backup_stats(&self) -> Result<Value> {
        let conn = self.conn.lock().unwrap();
        let (files, plain, first, last): (i64, i64, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(size), 0),
                        MIN(substr(taken_at, 1, 4)), MAX(substr(taken_at, 1, 4))
                 FROM vault_backup_files",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
        let (packs, cipher): (i64, i64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(cipher_bytes), 0) FROM vault_backup_packs",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(json!({
            "files": files,
            "plain_bytes": plain,
            "packs": packs,
            "encrypted_bytes": cipher,
            "first_year": first,
            "last_year": last,
        }))
    }
}

// ---------------------------------------------------------------------------
// v0.6: Personal Access Tokens, library stats
// ---------------------------------------------------------------------------

const API_TOKEN_COLS: &str =
    "id, user_id, name, prefix, scopes_json, created_at, expires_at, last_used_at, revoked_at";

fn sha256_hex(s: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl MoraDb {
    fn row_to_api_token(r: &rusqlite::Row<'_>) -> rusqlite::Result<ApiTokenInfo> {
        Ok(ApiTokenInfo {
            id: r.get(0)?,
            user_id: r.get(1)?,
            name: r.get(2)?,
            prefix: r.get(3)?,
            scopes: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
            created_at: r.get(5)?,
            expires_at: r.get(6)?,
            last_used_at: r.get(7)?,
            revoked_at: r.get(8)?,
        })
    }

    /// Mint `mora_pat_<40 hex>`; only its SHA-256 is stored. Returns `(plaintext, info)`.
    pub fn create_api_token(
        &self,
        user_id: &str,
        name: &str,
        scopes: &[String],
        expires_days: Option<i64>,
    ) -> Result<(String, ApiTokenInfo)> {
        use rand::RngCore;
        let name = name.trim();
        if name.is_empty() {
            return Err(MoraError::BadRequest("token name is required".into()));
        }
        let mut scopes: Vec<String> = scopes.iter().map(|s| s.trim().to_lowercase()).collect();
        scopes.retain(|s| !s.is_empty());
        scopes.dedup();
        if let Some(bad) = scopes.iter().find(|s| !API_TOKEN_SCOPES.contains(&s.as_str())) {
            return Err(MoraError::BadRequest(format!(
                "unknown scope `{bad}` (allowed: {})",
                API_TOKEN_SCOPES.join(", ")
            )));
        }
        if scopes.is_empty() {
            scopes.push("admin".into());
        }
        if expires_days.is_some_and(|d| d <= 0) {
            return Err(MoraError::BadRequest("expires_days must be positive".into()));
        }
        let mut bytes = [0u8; 20];
        rand::thread_rng().fill_bytes(&mut bytes);
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let token = format!("mora_pat_{hex}");
        let now = Utc::now();
        let info = ApiTokenInfo {
            id: Self::new_id("tok"),
            user_id: user_id.to_string(),
            name: name.to_string(),
            prefix: token[..14].to_string(),
            scopes,
            created_at: now.to_rfc3339(),
            expires_at: expires_days.map(|d| (now + Duration::days(d)).to_rfc3339()),
            last_used_at: None,
            revoked_at: None,
        };
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO api_tokens (id, user_id, name, token_hash, prefix, scopes_json, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                info.id,
                info.user_id,
                info.name,
                sha256_hex(&token),
                info.prefix,
                serde_json::to_string(&info.scopes)?,
                info.created_at,
                info.expires_at
            ],
        )?;
        Self::write_audit(
            &conn,
            user_id,
            "api_token.created",
            "api_token",
            &info.id,
            json!({ "name": info.name, "prefix": info.prefix, "scopes": info.scopes, "expires_at": info.expires_at }),
        )?;
        Ok((token, info))
    }

    /// Valid (unrevoked, unexpired) token -> its owner; stamps `last_used_at`.
    pub fn authenticate_api_token(&self, plaintext: &str) -> Result<Option<(User, ApiTokenInfo)>> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now().to_rfc3339();
        let info = conn
            .query_row(
                &format!(
                    "SELECT {API_TOKEN_COLS} FROM api_tokens
                     WHERE token_hash = ?1 AND revoked_at IS NULL
                       AND (expires_at IS NULL OR expires_at > ?2)"
                ),
                params![sha256_hex(plaintext.trim()), now],
                Self::row_to_api_token,
            )
            .optional()?;
        let Some(mut info) = info else {
            return Ok(None);
        };
        let user = conn
            .query_row(
                "SELECT id, email, display_name, role_label, created_at FROM users WHERE id = ?1",
                params![info.user_id],
                Self::row_to_user,
            )
            .optional()?;
        let Some(user) = user else {
            return Ok(None);
        };
        // Best-effort: a read-only snapshot cannot record usage.
        let _ = conn.execute(
            "UPDATE api_tokens SET last_used_at = ?1 WHERE id = ?2",
            params![now, info.id],
        );
        info.last_used_at = Some(now);
        Ok(Some((user, info)))
    }

    pub fn list_api_tokens(&self) -> Result<Vec<ApiTokenInfo>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {API_TOKEN_COLS} FROM api_tokens ORDER BY created_at DESC"
        ))?;
        let rows = stmt
            .query_map([], Self::row_to_api_token)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Revoke immediately; `false` when the id is unknown or already revoked.
    pub fn revoke_api_token(&self, id: &str, actor_id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE api_tokens SET revoked_at = ?1 WHERE id = ?2 AND revoked_at IS NULL",
            params![Utc::now().to_rfc3339(), id],
        )?;
        if n > 0 {
            Self::write_audit(&conn, actor_id, "api_token.revoked", "api_token", id, json!({}))?;
        }
        Ok(n > 0)
    }

    pub fn library_counts(&self) -> Result<LibraryCounts> {
        let conn = self.conn.lock().unwrap();
        let count = |sql: &str| -> rusqlite::Result<i64> { conn.query_row(sql, [], |r| r.get(0)) };
        let live = "FROM assets WHERE trashed_at IS NULL";
        let vision_targets = count(
            "SELECT COUNT(DISTINCT stack_id) FROM assets
             WHERE trashed_at IS NULL AND stack_role != 'recipe' AND media_type = 'image'",
        )?;
        Ok(LibraryCounts {
            files: count(&format!("SELECT COUNT(*) {live} AND stack_role != 'recipe'"))?,
            stacks: count(&format!("SELECT COUNT(DISTINCT stack_id) {live}"))?,
            albums: count("SELECT COUNT(*) FROM albums")?,
            trashed: count("SELECT COUNT(*) FROM assets WHERE trashed_at IS NOT NULL")?,
            videos: count(&format!("SELECT COUNT(*) {live} AND media_type = 'video'"))?,
            raws: count(&format!("SELECT COUNT(*) {live} AND stack_role = 'negative'"))?,
            edits: count(&format!("SELECT COUNT(*) {live} AND stack_role = 'edit'"))?,
            virtual_copies: count(&format!("SELECT COUNT(*) {live} AND stack_role = 'recipe'"))?,
            vision_targets,
            vision_indexed: count(
                "SELECT COUNT(DISTINCT stack_id) FROM assets
                 WHERE trashed_at IS NULL AND stack_role != 'recipe' AND media_type = 'image'
                   AND vision_indexed_at IS NOT NULL",
            )?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_token_lifecycle() {
        let db = MoraDb::open_in_memory().unwrap();
        let owner = db.create_user_with_role("o@example.com", "Owner", "owner").unwrap();
        let (token, info) = db
            .create_api_token(&owner.id, "nas", &["read".into()], Some(30))
            .unwrap();
        assert!(token.starts_with("mora_pat_") && token.len() == 49);
        assert!(token[9..].chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_eq!(info.prefix, &token[..14]);
        assert_eq!(info.scopes, vec!["read".to_string()]);
        let (user, auth) = db.authenticate_api_token(&token).unwrap().unwrap();
        assert_eq!(user.id, owner.id);
        assert!(auth.last_used_at.is_some());
        assert!(db.authenticate_api_token("mora_pat_nope").unwrap().is_none());
        let (_, admin) = db.create_api_token(&owner.id, "default", &[], None).unwrap();
        assert_eq!(admin.scopes, vec!["admin".to_string()]);
        assert!(db.create_api_token(&owner.id, "x", &["root".into()], None).is_err());
        assert_eq!(db.list_api_tokens().unwrap().len(), 2);
        assert!(db.revoke_api_token(&info.id, &owner.id).unwrap());
        assert!(!db.revoke_api_token(&info.id, &owner.id).unwrap());
        assert!(db.authenticate_api_token(&token).unwrap().is_none());
        let actions: Vec<String> = db.list_audit_log(10).unwrap().into_iter().map(|a| a.action).collect();
        assert!(actions.contains(&"api_token.created".to_string()));
        assert!(actions.contains(&"api_token.revoked".to_string()));
        // Only the hash is stored.
        let conn = db.conn.lock().unwrap();
        let stored: String = conn
            .query_row("SELECT token_hash FROM api_tokens WHERE id = ?1", params![info.id], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, sha256_hex(&token));
    }

    #[test]
    fn shared_vault_co_admin_can_trash_and_restore_partners_photo() {
        let db = MoraDb::open_in_memory().unwrap();
        let owner = db.create_user("alice@example.com", "Alice").unwrap();
        let partner = db.create_user("bob@example.com", "Bob").unwrap();
        let guest = db.create_user("guest@example.com", "Guest").unwrap();

        let family = db
            .create_vault("Family Archive", VaultKind::Shared, &owner.id, None, false)
            .unwrap();
        db.add_vault_member(&family.id, &partner.id, VaultRole::CoAdmin, true)
            .unwrap();
        db.add_vault_member(&family.id, &guest.id, VaultRole::Viewer, true)
            .unwrap();

        let asset = db
            .insert_asset(
                &family.id,
                &owner.id,
                "2026/kyoto/DSC0001.ARW",
                "image/x-sony-arw",
                None,
                Some(6000),
                Some(4000),
                None,
            )
            .unwrap();

        let err = db.trash_asset(&asset.id, &guest.id, None).unwrap_err();
        assert!(matches!(err, MoraError::Forbidden(_)));

        let trashed = db
            .trash_asset(&asset.id, &partner.id, Some("blurry duplicate".into()))
            .unwrap();
        assert!(trashed.trashed_at.is_some());
        assert_eq!(
            trashed.trashed_by_user_id.as_deref(),
            Some(partner.id.as_str())
        );

        let restored = db.restore_asset(&asset.id, &partner.id).unwrap();
        assert!(restored.trashed_at.is_none());
    }

    #[test]
    fn vision_clustering_albums_and_proposal_execution_work_end_to_end() {
        let db = MoraDb::open_in_memory().unwrap();
        let owner = db.create_user("lucas@moraphotos.com", "Lucas").unwrap();
        let vault = db
            .create_vault("Family", VaultKind::Shared, &owner.id, None, false)
            .unwrap();

        let a1 = db
            .insert_asset(
                &vault.id,
                &owner.id,
                "2024NZ/photo1.jpg",
                "image/jpeg",
                None,
                None,
                None,
                None,
            )
            .unwrap();
        let a2 = db
            .insert_asset(
                &vault.id,
                &owner.id,
                "2024NZ/photo2.jpg",
                "image/jpeg",
                None,
                None,
                None,
                None,
            )
            .unwrap();

        // Store two matching face detections -> should cluster into ONE entity!
        let face_vec = vec![1.0, 0.0, 0.0, 0.0];
        db.store_vision_result(
            &a1.id,
            "siglip2",
            &[0.8, 0.6],
            "CHUMS",
            Some("#aa2222"),
            Some(92.0),
            false,
            &["cat".into()],
            &[(
                "person".into(),
                "human".into(),
                [0.1, 0.1, 0.5, 0.5],
                0.99,
                face_vec.clone(),
            )],
        )
        .unwrap();
        db.store_vision_result(
            &a2.id,
            "siglip2",
            &[0.6, 0.8],
            "",
            Some("#223344"),
            Some(88.0),
            false,
            &["snow".into()],
            &[(
                "person".into(),
                "human".into(),
                [0.2, 0.2, 0.6, 0.6],
                0.98,
                face_vec,
            )],
        )
        .unwrap();

        let entities = db.list_entities(None).unwrap();
        assert_eq!(entities.len(), 1);
        assert_eq!(entities[0].asset_count, 2);

        // Auto folder album
        let albs = db.sync_folder_albums(&owner.id).unwrap();
        assert_eq!(albs.len(), 1);
        assert_eq!(albs[0].title, "2024NZ");
        assert_eq!(albs[0].asset_count, 2);

        // Approve add_tags proposal actually mutates asset tags!
        let prop = db
            .create_proposal(NewReviewProposal {
                vault_id: vault.id.clone(),
                kind: "add_tags".into(),
                target_asset_ids: vec![a1.id.clone()],
                payload: json!({ "tags": ["best-shot", "leica"] }),
                rationale: "Great composition".into(),
                confidence: Some(0.95),
                created_by_plugin_id: "org.moraphotos.vlm-curator".into(),
            })
            .unwrap();
        db.resolve_proposal(&prop.id, &owner.id, true).unwrap();
        let reloaded = db.get_asset(&a1.id).unwrap();
        assert!(reloaded.tags.contains(&"best-shot".to_string()));
        assert!(db.search_lexical_ids("CHUMS").unwrap().contains(&a1.id));
    }

    #[test]
    fn stacks_virtual_copies_stack_trash_and_invites() {
        let db = MoraDb::open_in_memory().unwrap();
        let owner = db.create_user_with_role("o@x", "Owner", "owner").unwrap();
        let v = db
            .create_vault("Family", VaultKind::Shared, &owner.id, None, false)
            .unwrap();
        let raw = db
            .insert_asset(
                &v.id,
                &owner.id,
                "Albums/2024NZ/L1000310.DNG",
                "image/x-adobe-dng",
                None,
                None,
                None,
                None,
            )
            .unwrap();
        let edit = db
            .insert_asset(
                &v.id,
                &owner.id,
                "Edited_JPG/2024NZ/L1000310_edited.jpg",
                "image/jpeg",
                None,
                None,
                None,
                None,
            )
            .unwrap();
        db.insert_asset(
            &v.id,
            &owner.id,
            "Albums/2024NZ/L1000311.JPG",
            "image/jpeg",
            None,
            None,
            None,
            None,
        )
        .unwrap();

        let stats = db.restack_vault(&v.id).unwrap();
        assert_eq!(
            (
                stats.total_files,
                stats.total_stacks,
                stats.multi_layer_stacks
            ),
            (3, 2, 1)
        );
        let edit = db.get_asset(&edit.id).unwrap();
        assert_eq!(edit.stack_id, raw.id);
        assert_eq!(edit.stack_role, "edit");

        // Cover = edit, darkroom source = RAW negative; timeline shows 2 stacks
        let stack = db.get_stack(&raw.id).unwrap();
        assert_eq!(stack.cover_asset_id.as_deref(), Some(edit.id.as_str()));
        assert_eq!(
            stack.darkroom_source_asset_id.as_deref(),
            Some(raw.id.as_str())
        );
        let tl = db.vault_timeline(&v.id, "all").unwrap();
        assert_eq!(tl.len(), 2);
        let item = tl.iter().find(|t| t.stack_id == raw.id).unwrap();
        assert!(item.has_raw && item.has_edit && item.stack_count == 2);
        assert_eq!(item.trip_folder, "2024NZ");

        // Virtual copy becomes the cover; pin moves it back
        let vc = db
            .create_virtual_copy(&raw.id, "Portra", json!([{ "type": "film" }]), 7, &owner.id)
            .unwrap();
        assert_eq!(vc.stack_id, raw.id);
        assert_eq!(
            db.get_stack(&raw.id).unwrap().cover_asset_id.as_deref(),
            Some(vc.id.as_str())
        );
        db.pin_stack_layer(&raw.id, &edit.id, &owner.id).unwrap();
        assert_eq!(
            db.get_stack(&raw.id).unwrap().cover_asset_id.as_deref(),
            Some(edit.id.as_str())
        );
        assert_eq!(db.list_vault_assets(&v.id, false, true).unwrap().len(), 2);
        assert_eq!(db.list_vault_assets(&v.id, false, false).unwrap().len(), 4);

        // Stack-scope trash takes all 3 layers, restore brings them back
        let trashed = db
            .trash_assets(std::slice::from_ref(&edit.id), &owner.id, "stack", None)
            .unwrap();
        assert_eq!(trashed.len(), 3);
        assert_eq!(db.trash_summary(&v.id).unwrap().stack_count, 1);
        assert_eq!(db.vault_timeline(&v.id, "trash").unwrap().len(), 1);
        db.restore_assets(std::slice::from_ref(&vc.id), &[], &owner.id, "stack")
            .unwrap();
        assert_eq!(db.trash_summary(&v.id).unwrap().count, 0);

        // Purge the RAW layer: virtual copy re-points to the edit
        db.trash_assets(std::slice::from_ref(&raw.id), &owner.id, "layer", None)
            .unwrap();
        db.check_purge(&raw.id, &owner.id).unwrap();
        db.delete_purged_asset(&raw.id, &owner.id).unwrap();
        let vc_src = db.physical_asset(&db.get_asset(&vc.id).unwrap()).unwrap();
        assert_eq!(vc_src.id, edit.id);

        // Invite flow
        let inv = db.create_invite("co_admin", &owner.id, None, 7).unwrap();
        let partner = db
            .accept_invite(&inv.token, "p@x", "Partner", "hash")
            .unwrap();
        assert!(db.get_open_invite(&inv.token).is_err());
        let members = db.list_vault_members(&v.id).unwrap();
        assert!(
            members
                .iter()
                .any(|m| m.user_id == partner.id && m.role == VaultRole::CoAdmin)
        );
        let tok = db.create_session(&partner.id, None, 1).unwrap();
        assert_eq!(db.session_user(&tok).unwrap().unwrap().id, partner.id);
    }

    fn face(db: &MoraDb, asset_id: &str, emb: Vec<f32>) -> String {
        db.store_vision_result(
            asset_id,
            "siglip2",
            &[],
            "",
            None,
            None,
            false,
            &[],
            &[(
                "person".into(),
                "human".into(),
                [0.1, 0.1, 0.4, 0.4],
                0.9,
                emb,
            )],
        )
        .unwrap()
        .remove(0)
        .id
    }

    fn photo(db: &MoraDb, vault: &str, owner: &str, path: &str) -> Asset {
        db.insert_asset(vault, owner, path, "image/jpeg", None, None, None, None)
            .unwrap()
    }

    #[test]
    fn album_removal_takes_the_whole_stack_and_sort_order_applies() {
        let db = MoraDb::open_in_memory().unwrap();
        let owner = db.create_user_with_role("o@x", "Owner", "owner").unwrap();
        let v = db
            .create_vault("Family", VaultKind::Shared, &owner.id, None, false)
            .unwrap();
        let raw = photo(&db, &v.id, &owner.id, "Albums/2024NZ/L1000310.DNG");
        let jpg = photo(&db, &v.id, &owner.id, "Albums/2024NZ/L1000310.JPG");
        let (raw, jpg) = (db.get_asset(&raw.id).unwrap(), db.get_asset(&jpg.id).unwrap());
        assert_eq!(raw.stack_id, jpg.stack_id);
        let at = |s: &str| Some(DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc));
        let dated = |path: &str, t: &str| {
            db.insert_asset(&v.id, &owner.id, path, "image/jpeg", None, None, None, at(t))
                .unwrap()
        };
        let early = dated("Albums/2024NZ/A.JPG", "2020-01-01T00:00:00Z");
        let late = dated("Albums/2024NZ/B.JPG", "2023-01-01T00:00:00Z");
        let album = db
            .create_album(
                "Trip",
                "",
                Some(v.id.clone()),
                &owner.id,
                &[late.id.clone(), raw.id.clone(), jpg.id.clone(), early.id.clone()],
            )
            .unwrap();
        assert_eq!((album.asset_count, album.sort_order.as_str()), (3, "newest"));
        let order = || -> Vec<String> {
            db.list_album_assets(&album.id)
                .unwrap()
                .into_iter()
                .map(|a| a.stack_id)
                .collect()
        };
        let stack = raw.stack_id.clone();
        let (e, l) = (early.stack_id.clone(), late.stack_id.clone());
        // Undated stack falls back to created_at (now) -> newest.
        assert_eq!(order(), [stack.clone(), l.clone(), e.clone()]);
        db.update_album(&album.id, None, None, None, Some("oldest".into()))
            .unwrap();
        assert_eq!(order(), [e.clone(), l.clone(), stack.clone()]);
        let updated = db
            .update_album(
                &album.id,
                Some("Kyoto".into()),
                Some("Autumn".into()),
                Some(Some(early.id.clone())),
                Some("custom".into()),
            )
            .unwrap();
        assert_eq!(updated.title, "Kyoto");
        assert_eq!(updated.description, "Autumn");
        assert_eq!(updated.cover_asset_id.as_deref(), Some(early.id.as_str()));
        assert_eq!(updated.sort_order, "custom");
        assert_eq!(order(), [l.clone(), stack.clone(), e.clone()]);
        assert!(matches!(
            db.update_album(&album.id, None, None, None, Some("random".into())),
            Err(MoraError::BadRequest(_))
        ));
        // Title-only update leaves the rest alone.
        let t = db
            .update_album(&album.id, Some("Kyoto 2".into()), None, None, None)
            .unwrap();
        assert_eq!((t.description.as_str(), t.sort_order.as_str()), ("Autumn", "custom"));

        let other = db
            .create_album("Best", "", None, &owner.id, std::slice::from_ref(&jpg.id))
            .unwrap();
        let titles = |id: &str| -> Vec<String> {
            db.albums_for_asset(id).unwrap().into_iter().map(|a| a.title).collect()
        };
        assert_eq!(titles(&raw.id), ["Best", "Kyoto 2"]);

        // Removing the visible cover (camera JPEG) must not leave the RAW keeping the stack in.
        let after = db.remove_asset_from_album(&album.id, &jpg.id).unwrap();
        assert_eq!(after.asset_count, 2);
        assert!(!order().contains(&stack));
        assert_eq!(titles(&raw.id), ["Best"]);
        assert_eq!(
            db.remove_assets_from_album(&other.id, std::slice::from_ref(&raw.id))
                .unwrap(),
            1
        );
        assert!(titles(&raw.id).is_empty());
        assert_eq!(
            db.remove_assets_from_album(&album.id, &[early.id.clone(), late.id.clone()])
                .unwrap(),
            2
        );
        assert_eq!(db.get_album(&album.id).unwrap().asset_count, 0);
    }

    #[test]
    fn personal_vaults_are_private_and_sha256_lookup_skips_trash() {
        let db = MoraDb::open_in_memory().unwrap();
        let a = db.create_user_with_role("a@x", "A", "owner").unwrap();
        let b = db.create_user("b@x", "B").unwrap();
        let shared = db
            .create_vault("Family", VaultKind::Shared, &a.id, None, false)
            .unwrap();
        let a_own = db
            .create_vault("A only", VaultKind::Personal, &a.id, None, false)
            .unwrap();
        let b_own = db
            .create_vault("B only", VaultKind::Personal, &b.id, None, false)
            .unwrap();
        assert_eq!(db.accessible_vault_ids(&b.id).unwrap(), [shared.id.clone(), b_own.id.clone()]);
        assert!(db.user_can_access_vault(&b.id, &shared.id).unwrap());
        assert!(!db.user_can_access_vault(&b.id, &a_own.id).unwrap());
        assert!(db.user_can_access_vault(&a.id, &a_own.id).unwrap());
        assert!(!db.user_can_access_vault(&a.id, "vlt_missing").unwrap());

        let asset = db
            .insert_asset(&shared.id, &a.id, "Uploads/x.jpg", "image/jpeg", Some("abc".into()), None, None, None)
            .unwrap();
        let found = db.find_active_asset_by_sha256(&shared.id, "abc").unwrap();
        assert_eq!(found.map(|f| f.id), Some(asset.id.clone()));
        assert!(db.find_active_asset_by_sha256(&a_own.id, "abc").unwrap().is_none());
        db.trash_assets(std::slice::from_ref(&asset.id), &a.id, "stack", None)
            .unwrap();
        assert!(db.find_active_asset_by_sha256(&shared.id, "abc").unwrap().is_none());
    }

    #[test]
    fn read_only_snapshot_serves_reads_and_refuses_writes() {
        let dir = std::env::temp_dir().join(format!("mora-ro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("mora.db");
        {
            let db = MoraDb::open(&path).unwrap();
            db.create_user("a@example.com", "A").unwrap();
            db.prepare_readonly_snapshot().unwrap();
        }
        assert!(!dir.join("mora.db-wal").exists());
        let ro = MoraDb::open_readonly(&path).unwrap();
        assert_eq!(ro.list_users().unwrap().len(), 1);
        assert!(ro.create_user("b@example.com", "B").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recluster_respects_locks_exclusions_and_keeps_names() {
        let db = MoraDb::open_in_memory().unwrap();
        let owner = db.create_user("o@example.com", "O").unwrap();
        let v = db
            .create_vault("F", VaultKind::Shared, &owner.id, None, false)
            .unwrap();
        let ids: Vec<String> = (0..4)
            .map(|i| photo(&db, &v.id, &owner.id, &format!("t/{i}.jpg")).id)
            .collect();
        let d1 = face(&db, &ids[0], vec![1.0, 0.0, 0.0, 0.0]);
        let d2 = face(&db, &ids[1], vec![0.9, 0.1, 0.0, 0.0]);
        let d3 = face(&db, &ids[2], vec![0.0, 1.0, 0.0, 0.0]);
        let _d4 = face(&db, &ids[3], vec![0.05, 0.95, 0.0, 0.0]);
        let alice = db.get_detection(&d1).unwrap().entity_id.unwrap();
        assert_eq!(
            db.get_detection(&d2).unwrap().entity_id.as_ref(),
            Some(&alice)
        );
        db.rename_entity(&alice, Some("Alice".into()), None)
            .unwrap();

        // "Not Alice": detached, and re-clustering never puts it back.
        let det = db
            .patch_detection(&d2, None, None, Some(alice.clone()))
            .unwrap();
        assert!(det.entity_id.is_none() && !det.manual_lock);
        let people = db.recluster_entities("person", 0.6).unwrap();
        assert!(
            people
                .iter()
                .any(|e| e.id == alice && e.name.as_deref() == Some("Alice"))
        );
        assert_ne!(
            db.get_detection(&d2).unwrap().entity_id,
            Some(alice.clone())
        );

        // Naming a box "alice" (any case) joins the existing entity and locks it.
        let det = db
            .patch_detection(&d3, None, Some("alice".into()), None)
            .unwrap();
        assert_eq!(det.entity_id.as_ref(), Some(&alice));
        assert!(det.manual_lock);
        // A strict threshold splits unlocked look-alikes but never moves the locked box.
        let people = db.recluster_entities("person", 0.95).unwrap();
        assert_eq!(
            db.get_detection(&d3).unwrap().entity_id,
            Some(alice.clone())
        );
        assert!(
            people
                .iter()
                .any(|e| e.id == alice && e.name.as_deref() == Some("Alice"))
        );
        assert!(db.get_detection(&d1).unwrap().entity_id.is_some());

        let pairs = db.entity_merge_suggestions("person", -1.0, 10).unwrap();
        assert!(pairs.windows(2).all(|w| w[0].similarity >= w[1].similarity));
        assert!(pairs.iter().all(|p| p.entity_a.id != p.entity_b.id));
    }

    #[test]
    fn curator_proposals_execute_on_approve_and_captions_stay_human() {
        let db = MoraDb::open_in_memory().unwrap();
        let owner = db.create_user("o@example.com", "O").unwrap();
        let v = db
            .create_vault("F", VaultKind::Shared, &owner.id, None, false)
            .unwrap();
        let a1 = photo(&db, &v.id, &owner.id, "Albums/2024NZ/1.jpg");
        let a2 = photo(&db, &v.id, &owner.id, "Albums/2024NZ/2.jpg");
        let a3 = photo(&db, &v.id, &owner.id, "Albums/2024NZ/3.jpg");
        let propose = |kind: &str, targets: Vec<String>, payload: Value| {
            let p = db
                .create_proposal(NewReviewProposal {
                    vault_id: v.id.clone(),
                    kind: kind.into(),
                    target_asset_ids: targets,
                    payload,
                    rationale: "r".into(),
                    confidence: None,
                    created_by_plugin_id: "org.moraphotos.vlm-curator".into(),
                })
                .unwrap();
            db.resolve_proposal(&p.id, &owner.id, true).unwrap()
        };

        propose(
            "keep_or_drop",
            vec![a3.id.clone()],
            json!({ "drop_ids": [a3.id] }),
        );
        assert!(db.get_asset(&a3.id).unwrap().trashed_at.is_some());

        propose(
            "story_album",
            vec![a1.id.clone(), a2.id.clone()],
            json!({ "title": "Aotearoa", "cover_asset_id": a2.id, "asset_ids": [a1.id, a2.id] }),
        );
        let album = db
            .list_albums()
            .unwrap()
            .into_iter()
            .find(|a| a.title == "Aotearoa")
            .unwrap();
        assert_eq!(album.asset_count, 2);
        assert_eq!(album.cover_asset_id.as_deref(), Some(a2.id.as_str()));

        propose(
            "film_recommendation",
            vec![a1.id.clone()],
            json!({ "stock": "kodak_gold_200", "alternatives": [] }),
        );
        let copies: Vec<Asset> = db
            .list_vault_assets(&v.id, false, false)
            .unwrap()
            .into_iter()
            .filter(|a| a.stack_role == "recipe")
            .collect();
        assert_eq!(copies.len(), 1);
        assert_eq!(copies[0].stack_id, a1.stack_id);

        // AI captions land directly, but never over a human one.
        db.apply_ai_annotation(&a1.id, "Lake at dawn", &["lake".into()], 8.5)
            .unwrap();
        let got = db.get_asset(&a1.id).unwrap();
        assert!(got.ai_caption_generated && got.caption == "Lake at dawn");
        assert_eq!(got.aesthetic_score, Some(8.5));
        assert!(got.tags.contains(&"lake".to_string()));
        db.patch_asset(
            &a1.id,
            &owner.id,
            AssetPatch {
                caption: Some("Our first morning".into()),
                ..Default::default()
            },
        )
        .unwrap();
        db.apply_ai_annotation(&a1.id, "Another", &[], 7.0).unwrap();
        let got = db.get_asset(&a1.id).unwrap();
        assert_eq!(got.caption, "Our first morning");
        assert!(!got.ai_caption_generated);
    }
}
