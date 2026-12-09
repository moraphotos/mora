use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::error::{MoraError, Result};
use crate::models::{
    Album, Asset, AssetDetection, AssetPatch, AuditEntry, ClaimJobsRequest, ComputeNode,
    EntityCluster, FORBIDDEN_PLUGIN_SCOPES, Job, JobStatus, NewJob, NewReviewProposal,
    PLUGIN_PROTOCOL_VERSION, PluginManifest, PluginRecord, ProposalStatus, Recipe, RecipeNode,
    ReviewProposal, SearchFacets, SharedLink, SystemStats, User, Vault, VaultKind, VaultMember,
    VaultRole, WebhookEndpoint,
};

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
    EXISTS(SELECT 1 FROM recipes r WHERE r.asset_id = a.id) AS has_recipe
";

pub fn f32_slice_to_bytes(v: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 4);
    for &x in v {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

pub fn bytes_to_f32_vec(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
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

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init_conn(conn)
    }

    fn init_conn(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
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
        ] {
            let _ = conn.execute(stmt, []);
        }
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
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
        conn.execute("DELETE FROM assets_fts WHERE asset_id = ?1", params![asset_id])?;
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
        for a in &mut assets {
            if let Some(tags) = map.remove(&a.id) {
                a.tags = tags;
            }
        }
        Ok(assets)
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
        self.upsert_scanned_asset(
            vault_id,
            uploaded_by_user_id,
            rel_path,
            mime_type,
            "image",
            sha256,
            width,
            height,
            None,
            None,
            json!({}),
            None,
            None,
            taken_at,
        )
        .map(|(asset, _)| asset)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_scanned_asset(
        &self,
        vault_id: &str,
        uploaded_by_user_id: &str,
        rel_path: &str,
        mime_type: &str,
        media_type: &str,
        sha256: Option<String>,
        width: Option<i64>,
        height: Option<i64>,
        camera_make: Option<String>,
        camera_model: Option<String>,
        exif: Value,
        latitude: Option<f64>,
        longitude: Option<f64>,
        taken_at: Option<DateTime<Utc>>,
    ) -> Result<(Asset, bool)> {
        let conn = self.conn.lock().unwrap();
        let role = Self::get_member_role_inner(&conn, vault_id, uploaded_by_user_id)?.ok_or_else(
            || MoraError::Forbidden("user is not a member of this vault".to_string()),
        )?;
        if !role.can_edit_metadata() {
            return Err(MoraError::Forbidden(
                "viewer role cannot add assets to vault".to_string(),
            ));
        }

        let existing_id: Option<String> = conn
            .query_row(
                "SELECT id FROM assets WHERE vault_id = ?1 AND rel_path = ?2",
                params![vault_id, rel_path],
                |r| r.get(0),
            )
            .optional()?;

        if let Some(id) = existing_id {
            conn.execute(
                "UPDATE assets SET
                    sha256 = COALESCE(?1, sha256),
                    width = COALESCE(?2, width),
                    height = COALESCE(?3, height),
                    camera_make = COALESCE(?4, camera_make),
                    camera_model = COALESCE(?5, camera_model),
                    exif_json = ?6,
                    latitude = COALESCE(?7, latitude),
                    longitude = COALESCE(?8, longitude),
                    taken_at = COALESCE(?9, taken_at)
                 WHERE id = ?10",
                params![
                    sha256,
                    width,
                    height,
                    camera_make,
                    camera_model,
                    serde_json::to_string(&exif)?,
                    latitude,
                    longitude,
                    taken_at.map(|t| t.to_rfc3339()),
                    id
                ],
            )?;
            Self::sync_asset_fts(&conn, &id)?;
            return Ok((Self::get_asset_inner(&conn, &id)?, false));
        }

        let now = Utc::now();
        let id = Self::new_id("ast");
        conn.execute(
            "INSERT INTO assets (
                id, vault_id, uploaded_by_user_id, rel_path, sha256, mime_type, media_type,
                width, height, camera_make, camera_model, exif_json, latitude, longitude,
                taken_at, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                id,
                vault_id,
                uploaded_by_user_id,
                rel_path,
                sha256,
                mime_type,
                media_type,
                width,
                height,
                camera_make,
                camera_model,
                serde_json::to_string(&exif)?,
                latitude,
                longitude,
                taken_at.map(|t| t.to_rfc3339()),
                now.to_rfc3339()
            ],
        )?;
        Self::sync_asset_fts(&conn, &id)?;
        Ok((Self::get_asset_inner(&conn, &id)?, true))
    }

    pub fn get_asset(&self, asset_id: &str) -> Result<Asset> {
        let conn = self.conn.lock().unwrap();
        Self::get_asset_inner(&conn, asset_id)
    }

    pub fn list_vault_assets(&self, vault_id: &str, include_trashed: bool) -> Result<Vec<Asset>> {
        let conn = self.conn.lock().unwrap();
        let sql = if include_trashed {
            format!(
                "SELECT {ASSET_SELECT_COLS} FROM assets a WHERE a.vault_id = ?1
                 ORDER BY COALESCE(a.taken_at, a.created_at) DESC, a.rel_path ASC"
            )
        } else {
            format!(
                "SELECT {ASSET_SELECT_COLS} FROM assets a
                 WHERE a.vault_id = ?1 AND a.trashed_at IS NULL
                 ORDER BY COALESCE(a.taken_at, a.created_at) DESC, a.rel_path ASC"
            )
        };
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
    ) -> Result<Vec<Asset>> {
        let conn = self.conn.lock().unwrap();
        let mut clauses = Vec::new();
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
            conn.execute(
                "UPDATE assets SET caption = ?1 WHERE id = ?2",
                params![caption, asset_id],
            )?;
        }
        if let (Some(lat), Some(lng)) = (patch.latitude, patch.longitude) {
            conn.execute(
                "UPDATE assets SET latitude = ?1, longitude = ?2 WHERE id = ?3",
                params![lat, lng, asset_id],
            )?;
        }
        if let Some(tags) = patch.tags {
            conn.execute("DELETE FROM asset_tags WHERE asset_id = ?1", params![asset_id])?;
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
            vision_indexed_at: row.get::<_, Option<String>>(22)?.map(|s| Self::parse_ts(&s)),
            tags: Vec::new(),
            has_recipe: row.get::<_, i64>(28)? != 0,
            taken_at: row.get::<_, Option<String>>(23)?.map(|s| Self::parse_ts(&s)),
            trashed_at: row.get::<_, Option<String>>(24)?.map(|s| Self::parse_ts(&s)),
            trashed_by_user_id: row.get(25)?,
            trash_reason: row.get(26)?,
            created_at: Self::parse_ts(&row.get::<_, String>(27)?),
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
        conn.execute(
            "UPDATE assets SET trashed_at = ?1, trashed_by_user_id = ?2, trash_reason = ?3
             WHERE id = ?4",
            params![now.to_rfc3339(), actor_user_id, reason, asset_id],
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

    pub fn restore_asset(&self, asset_id: &str, actor_user_id: &str) -> Result<Asset> {
        let conn = self.conn.lock().unwrap();
        let asset = Self::get_asset_inner(&conn, asset_id)?;
        let role = Self::get_member_role_inner(&conn, &asset.vault_id, actor_user_id)?.ok_or_else(
            || MoraError::Forbidden("actor is not a member of asset vault".to_string()),
        )?;

        if !role.can_trash_asset(&asset.uploaded_by_user_id, actor_user_id) {
            return Err(MoraError::Forbidden(
                "insufficient permissions to restore asset".to_string(),
            ));
        }

        conn.execute(
            "UPDATE assets SET trashed_at = NULL, trashed_by_user_id = NULL, trash_reason = NULL
             WHERE id = ?1",
            params![asset_id],
        )?;
        Self::write_audit(
            &conn,
            actor_user_id,
            "asset.restored",
            "asset",
            asset_id,
            json!({ "vault_id": asset.vault_id }),
        )?;
        Self::get_asset_inner(&conn, asset_id)
    }

    pub fn purge_trashed_asset(&self, asset_id: &str, actor_user_id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let asset = Self::get_asset_inner(&conn, asset_id)?;
        if asset.trashed_at.is_none() {
            return Err(MoraError::BadRequest(
                "asset must be moved to Shared Trash before permanent purge".to_string(),
            ));
        }
        let role = Self::get_member_role_inner(&conn, &asset.vault_id, actor_user_id)?.ok_or_else(
            || MoraError::Forbidden("actor is not a member of vault".to_string()),
        )?;
        if !role.can_manage_vault() {
            return Err(MoraError::Forbidden(
                "only owner or co_admin can permanently purge Shared Trash".to_string(),
            ));
        }
        conn.execute("DELETE FROM assets_fts WHERE asset_id = ?1", params![asset_id])?;
        conn.execute("DELETE FROM assets WHERE id = ?1", params![asset_id])?;
        Self::write_audit(
            &conn,
            actor_user_id,
            "asset.purged",
            "asset",
            asset_id,
            json!({ "vault_id": asset.vault_id, "rel_path": asset.rel_path }),
        )?;
        Ok(())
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
        detections: &[(String, String, [f64; 4], f64, Vec<f32>)],
    ) -> Result<Vec<AssetDetection>> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now().to_rfc3339();

        conn.execute(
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
            conn.execute(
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
        conn.execute(
            "DELETE FROM asset_tags WHERE asset_id = ?1 AND source = 'vision'",
            params![asset_id],
        )?;
        Self::add_asset_tags_inner(&conn, asset_id, auto_tags, "vision")?;

        // Replace detections for this asset and assign to existing/new People & Pets clusters
        conn.execute(
            "DELETE FROM asset_detections WHERE asset_id = ?1",
            params![asset_id],
        )?;

        let mut saved_detections = Vec::new();
        for (kind, label, bbox, conf, det_emb) in detections {
            let det_id = Self::new_id("det");
            let entity_id = Self::assign_or_create_entity(&conn, kind, label, &det_id, det_emb)?;
            let blob = if det_emb.is_empty() {
                None
            } else {
                Some(f32_slice_to_bytes(det_emb))
            };
            conn.execute(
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
                created_at: Utc::now(),
            });
        }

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
        let conn = self.conn.lock().unwrap();
        let where_clause = match kind_filter {
            Some(_) => "WHERE e.hidden = 0 AND e.kind = ?1",
            None => "WHERE e.hidden = 0",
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

    pub fn rename_entity(&self, entity_id: &str, name: Option<String>, hidden: Option<bool>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        if let Some(n) = name {
            let trimmed = n.trim().to_string();
            let val = if trimmed.is_empty() { None } else { Some(trimmed) };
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

    pub fn merge_entities(&self, source_id: &str, target_id: &str) -> Result<()> {
        if source_id == target_id {
            return Err(MoraError::BadRequest("cannot merge entity into itself".into()));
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
                    d.bbox_x1, d.bbox_y1, d.bbox_x2, d.bbox_y2, d.confidence, d.created_at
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
                    d.bbox_x1, d.bbox_y1, d.bbox_x2, d.bbox_y2, d.confidence, d.created_at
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

        // Direct substring match across rel_path, caption, ocr_text, camera_model, tags, entity names
        let mut stmt = conn.prepare(
            "SELECT DISTINCT a.id
             FROM assets a
             LEFT JOIN asset_tags t ON t.asset_id = a.id
             LEFT JOIN asset_detections d ON d.asset_id = a.id
             LEFT JOIN entities e ON e.id = d.entity_id
             WHERE a.trashed_at IS NULL AND (
                LOWER(a.rel_path) LIKE ?1
                OR LOWER(a.caption) LIKE ?1
                OR LOWER(a.ocr_text) LIKE ?1
                OR LOWER(COALESCE(a.camera_model, '')) LIKE ?1
                OR LOWER(COALESCE(t.tag, '')) LIKE ?1
                OR LOWER(COALESCE(e.name, '')) LIKE ?1
             )",
        )?;
        for row in stmt.query_map(params![like], |r| r.get::<_, String>(0))? {
            ids.insert(row?);
        }
        Ok(ids)
    }

    pub fn score_semantic_embeddings(&self, query_vec: &[f32]) -> Result<HashMap<String, f32>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT e.asset_id, e.vector_blob
             FROM asset_embeddings e
             JOIN assets a ON a.id = e.asset_id
             WHERE a.trashed_at IS NULL",
        )?;
        let mut scores = HashMap::new();
        for row in stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        })? {
            let (aid, blob) = row?;
            let vec = bytes_to_f32_vec(&blob);
            if vec.len() == query_vec.len() {
                scores.insert(aid, cosine_similarity(query_vec, &vec));
            }
        }
        Ok(scores)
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
            "SELECT COUNT(DISTINCT asset_id) FROM recipes",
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
        for aid in initial_asset_ids {
            let _ = conn.execute(
                "INSERT OR IGNORE INTO album_assets (album_id, asset_id, added_at) VALUES (?1, ?2, ?3)",
                params![id, aid, now],
            );
        }
        Self::get_album_inner(conn, &id)
    }

    pub fn list_albums(&self) -> Result<Vec<Album>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT al.id, al.vault_id, al.title, al.description,
                    COALESCE(al.cover_asset_id, (SELECT aa.asset_id FROM album_assets aa JOIN assets a ON a.id = aa.asset_id WHERE aa.album_id = al.id AND a.trashed_at IS NULL LIMIT 1)) AS cover_id,
                    (SELECT COUNT(*) FROM album_assets aa JOIN assets a ON a.id = aa.asset_id WHERE aa.album_id = al.id AND a.trashed_at IS NULL) AS cnt,
                    al.created_by_user_id, al.created_at, al.updated_at
             FROM albums al
             ORDER BY al.updated_at DESC, al.title ASC",
        )?;
        let rows = stmt
            .query_map([], Self::row_to_album)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_album(&self, album_id: &str) -> Result<Album> {
        let conn = self.conn.lock().unwrap();
        Self::get_album_inner(&conn, album_id)
    }

    fn get_album_inner(conn: &Connection, album_id: &str) -> Result<Album> {
        conn.query_row(
            "SELECT al.id, al.vault_id, al.title, al.description,
                    COALESCE(al.cover_asset_id, (SELECT aa.asset_id FROM album_assets aa JOIN assets a ON a.id = aa.asset_id WHERE aa.album_id = al.id AND a.trashed_at IS NULL LIMIT 1)) AS cover_id,
                    (SELECT COUNT(*) FROM album_assets aa JOIN assets a ON a.id = aa.asset_id WHERE aa.album_id = al.id AND a.trashed_at IS NULL) AS cnt,
                    al.created_by_user_id, al.created_at, al.updated_at
             FROM albums al WHERE al.id = ?1",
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
        })
    }

    pub fn add_assets_to_album(&self, album_id: &str, asset_ids: &[String]) -> Result<Album> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now().to_rfc3339();
        for aid in asset_ids {
            conn.execute(
                "INSERT OR IGNORE INTO album_assets (album_id, asset_id, added_at) VALUES (?1, ?2, ?3)",
                params![album_id, aid, now],
            )?;
        }
        conn.execute(
            "UPDATE albums SET updated_at = ?1 WHERE id = ?2",
            params![now, album_id],
        )?;
        Self::get_album_inner(&conn, album_id)
    }

    pub fn remove_asset_from_album(&self, album_id: &str, asset_id: &str) -> Result<Album> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM album_assets WHERE album_id = ?1 AND asset_id = ?2",
            params![album_id, asset_id],
        )?;
        Self::get_album_inner(&conn, album_id)
    }

    pub fn delete_album(&self, album_id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM albums WHERE id = ?1", params![album_id])?;
        Ok(())
    }

    pub fn list_album_assets(&self, album_id: &str) -> Result<Vec<Asset>> {
        let conn = self.conn.lock().unwrap();
        let sql = format!(
            "SELECT {ASSET_SELECT_COLS}
             FROM assets a
             JOIN album_assets aa ON aa.asset_id = a.id
             WHERE aa.album_id = ?1 AND a.trashed_at IS NULL
             ORDER BY COALESCE(a.taken_at, a.created_at) DESC, a.rel_path ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(params![album_id], Self::row_to_asset)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Self::hydrate_assets(&conn, rows)
    }

    /// Group assets by their top-level folder inside vaults and create albums cleanly.
    pub fn sync_folder_albums(&self, actor_user_id: &str) -> Result<Vec<Album>> {
        let conn = self.conn.lock().unwrap();
        let mut groups: HashMap<(String, String), Vec<String>> = HashMap::new();
        {
            let mut stmt = conn.prepare(
                "SELECT id, vault_id, rel_path FROM assets WHERE trashed_at IS NULL",
            )?;
            for row in stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })? {
                let (aid, vid, rel) = row?;
                if let Some((folder, _rest)) = rel.split_once('/')
                    && !folder.is_empty()
                {
                    groups.entry((vid, folder.to_string())).or_default().push(aid);
                }
            }
        }

        let now = Utc::now().to_rfc3339();
        let mut created_or_updated = Vec::new();
        for ((vid, folder_name), asset_ids) in groups {
            let existing: Option<String> = conn
                .query_row(
                    "SELECT id FROM albums WHERE title = ?1 AND vault_id = ?2",
                    params![folder_name, vid],
                    |r| r.get(0),
                )
                .optional()?;

            let alb_id = if let Some(eid) = existing {
                for aid in &asset_ids {
                    let _ = conn.execute(
                        "INSERT OR IGNORE INTO album_assets (album_id, asset_id, added_at) VALUES (?1, ?2, ?3)",
                        params![eid, aid, now],
                    );
                }
                eid
            } else {
                let alb = Self::create_album_inner(
                    &conn,
                    &folder_name,
                    "Auto-organized from vault folder",
                    Some(vid),
                    actor_user_id,
                    &asset_ids,
                )?;
                alb.id
            };
            created_or_updated.push(Self::get_album_inner(&conn, &alb_id)?);
        }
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
        let conn = self.conn.lock().unwrap();
        Self::save_recipe_inner(&conn, asset_id, name, nodes, created_by_user_id, is_active)
    }

    fn save_recipe_inner(
        conn: &Connection,
        asset_id: &str,
        name: &str,
        nodes: Vec<RecipeNode>,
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

        if is_active {
            conn.execute(
                "UPDATE recipes SET is_active = 0 WHERE asset_id = ?1",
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
            created_by_user_id: created_by_user_id.to_string(),
            updated_at: now,
        };
        conn.execute(
            "INSERT INTO recipes (id, asset_id, name, is_active, nodes_json, created_by_user_id, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                recipe.id,
                recipe.asset_id,
                recipe.name,
                if recipe.is_active { 1 } else { 0 },
                serde_json::to_string(&recipe.nodes)?,
                recipe.created_by_user_id,
                now.to_rfc3339()
            ],
        )?;
        Ok(recipe)
    }

    pub fn list_recipes_for_asset(&self, asset_id: &str) -> Result<Vec<Recipe>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, asset_id, name, is_active, nodes_json, created_by_user_id, updated_at
             FROM recipes WHERE asset_id = ?1 ORDER BY is_active DESC, updated_at DESC",
        )?;
        let rows = stmt
            .query_map(params![asset_id], |row| {
                let nodes_str: String = row.get(4)?;
                let nodes: Vec<RecipeNode> = serde_json::from_str(&nodes_str).unwrap_or_default();
                Ok(Recipe {
                    id: row.get(0)?,
                    asset_id: row.get(1)?,
                    name: row.get(2)?,
                    is_active: row.get::<_, i64>(3)? != 0,
                    nodes,
                    created_by_user_id: row.get(5)?,
                    updated_at: Self::parse_ts(&row.get::<_, String>(6)?),
                })
            })?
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
                    scopes_json, ui_schema_json, enabled, registered_at, last_seen_at
             FROM plugins WHERE id = ?1",
            params![plugin_id],
            Self::row_to_plugin,
        )
        .optional()?
        .ok_or_else(|| MoraError::NotFound(format!("plugin {plugin_id}")))
    }

    pub fn list_plugins(&self) -> Result<Vec<PluginRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, version, protocol_version, license, author, homepage,
                    capabilities_json, execution_modes_json, endpoint_url,
                    scopes_json, ui_schema_json, enabled, registered_at, last_seen_at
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

    pub fn heartbeat_job(
        &self,
        job_id: &str,
        worker_id: &str,
        lease_seconds: i64,
    ) -> Result<Job> {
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
        if job.status != JobStatus::Leased
            || job.leased_by_worker_id.as_deref() != Some(worker_id)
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
        let payload: Value =
            serde_json::from_str(&row.get::<_, String>(4)?).unwrap_or(Value::Null);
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
        let conn = self.conn.lock().unwrap();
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
        Self::get_proposal_inner(&conn, proposal_id)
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
        let payload: Value =
            serde_json::from_str(&row.get::<_, String>(4)?).unwrap_or(Value::Null);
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(trashed.trashed_by_user_id.as_deref(), Some(partner.id.as_str()));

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
            .insert_asset(&vault.id, &owner.id, "2024NZ/photo1.jpg", "image/jpeg", None, None, None, None)
            .unwrap();
        let a2 = db
            .insert_asset(&vault.id, &owner.id, "2024NZ/photo2.jpg", "image/jpeg", None, None, None, None)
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
            &[("person".into(), "human".into(), [0.1, 0.1, 0.5, 0.5], 0.99, face_vec.clone())],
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
            &[("person".into(), "human".into(), [0.2, 0.2, 0.6, 0.6], 0.98, face_vec)],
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
}
