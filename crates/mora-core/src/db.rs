use std::path::Path;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use uuid::Uuid;

use crate::error::{MoraError, Result};
use crate::models::{
    Asset, ClaimJobsRequest, ComputeNode, FORBIDDEN_PLUGIN_SCOPES, Job, JobStatus, NewJob,
    NewReviewProposal, PLUGIN_PROTOCOL_VERSION, PluginManifest, PluginRecord, ProposalStatus,
    Recipe, RecipeNode, ReviewProposal, SystemStats, User, Vault, VaultKind, VaultMember,
    VaultRole,
};

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY,
    email TEXT NOT NULL UNIQUE,
    display_name TEXT NOT NULL,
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
    width INTEGER,
    height INTEGER,
    camera_make TEXT,
    camera_model TEXT,
    exif_json TEXT NOT NULL DEFAULT '{}',
    taken_at TEXT,
    trashed_at TEXT,
    trashed_by_user_id TEXT REFERENCES users(id),
    trash_reason TEXT,
    created_at TEXT NOT NULL,
    UNIQUE(vault_id, rel_path)
);

CREATE INDEX IF NOT EXISTS idx_assets_vault_trashed ON assets(vault_id, trashed_at);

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

const ASSET_SELECT_COLS: &str = "id, vault_id, uploaded_by_user_id, rel_path, sha256, mime_type,
    width, height, camera_make, camera_model, exif_json, taken_at,
    trashed_at, trashed_by_user_id, trash_reason, created_at";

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
        // Safe incremental column migrations for existing v0.1 DBs
        for stmt in [
            "ALTER TABLE assets ADD COLUMN camera_make TEXT",
            "ALTER TABLE assets ADD COLUMN camera_model TEXT",
            "ALTER TABLE assets ADD COLUMN exif_json TEXT NOT NULL DEFAULT '{}'",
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

    // -----------------------------------------------------------------------
    // Users & Vaults
    // -----------------------------------------------------------------------

    pub fn create_user(&self, email: &str, display_name: &str) -> Result<User> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now();
        let user = User {
            id: Self::new_id("usr"),
            email: email.to_string(),
            display_name: display_name.to_string(),
            created_at: now,
        };
        conn.execute(
            "INSERT INTO users (id, email, display_name, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![user.id, user.email, user.display_name, now.to_rfc3339()],
        )?;
        Ok(user)
    }

    pub fn list_users(&self) -> Result<Vec<User>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, email, display_name, created_at FROM users ORDER BY created_at ASC",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(User {
                    id: row.get(0)?,
                    email: row.get(1)?,
                    display_name: row.get(2)?,
                    created_at: Self::parse_ts(&row.get::<_, String>(3)?),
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
            serde_json::json!({ "name": vault.name, "kind": vault.kind }),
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

    pub fn get_member_role(&self, vault_id: &str, user_id: &str) -> Result<Option<VaultRole>> {
        let conn = self.conn.lock().unwrap();
        Self::get_member_role_inner(&conn, vault_id, user_id)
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
    // Assets & Shared Vault Trash (RBAC-enforced)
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
            sha256,
            width,
            height,
            None,
            None,
            serde_json::json!({}),
            taken_at,
        )
        .map(|(asset, _)| asset)
    }

    /// Idempotent scanner upsert keyed by `(vault_id, rel_path)`. Returns `(Asset, inserted)`.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_scanned_asset(
        &self,
        vault_id: &str,
        uploaded_by_user_id: &str,
        rel_path: &str,
        mime_type: &str,
        sha256: Option<String>,
        width: Option<i64>,
        height: Option<i64>,
        camera_make: Option<String>,
        camera_model: Option<String>,
        exif: Value,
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
                    taken_at = COALESCE(?7, taken_at)
                 WHERE id = ?8",
                params![
                    sha256,
                    width,
                    height,
                    camera_make,
                    camera_model,
                    serde_json::to_string(&exif)?,
                    taken_at.map(|t| t.to_rfc3339()),
                    id
                ],
            )?;
            return Ok((Self::get_asset_inner(&conn, &id)?, false));
        }

        let now = Utc::now();
        let id = Self::new_id("ast");
        conn.execute(
            "INSERT INTO assets (
                id, vault_id, uploaded_by_user_id, rel_path, sha256, mime_type,
                width, height, camera_make, camera_model, exif_json, taken_at, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                id,
                vault_id,
                uploaded_by_user_id,
                rel_path,
                sha256,
                mime_type,
                width,
                height,
                camera_make,
                camera_model,
                serde_json::to_string(&exif)?,
                taken_at.map(|t| t.to_rfc3339()),
                now.to_rfc3339()
            ],
        )?;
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
                "SELECT {ASSET_SELECT_COLS} FROM assets WHERE vault_id = ?1
                 ORDER BY COALESCE(taken_at, created_at) DESC"
            )
        } else {
            format!(
                "SELECT {ASSET_SELECT_COLS} FROM assets WHERE vault_id = ?1 AND trashed_at IS NULL
                 ORDER BY COALESCE(taken_at, created_at) DESC"
            )
        };
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(params![vault_id], Self::row_to_asset)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn list_timeline_assets(
        &self,
        vault_id: Option<&str>,
        only_trashed: bool,
    ) -> Result<Vec<Asset>> {
        let conn = self.conn.lock().unwrap();
        let trash_clause = if only_trashed {
            "trashed_at IS NOT NULL"
        } else {
            "trashed_at IS NULL"
        };
        let mut rows = Vec::new();
        if let Some(vid) = vault_id {
            let sql = format!(
                "SELECT {ASSET_SELECT_COLS} FROM assets
                 WHERE vault_id = ?1 AND {trash_clause}
                 ORDER BY COALESCE(taken_at, created_at) DESC, rel_path ASC"
            );
            let mut stmt = conn.prepare(&sql)?;
            for item in stmt.query_map(params![vid], Self::row_to_asset)? {
                rows.push(item?);
            }
        } else {
            let sql = format!(
                "SELECT {ASSET_SELECT_COLS} FROM assets
                 WHERE {trash_clause}
                 ORDER BY COALESCE(taken_at, created_at) DESC, rel_path ASC"
            );
            let mut stmt = conn.prepare(&sql)?;
            for item in stmt.query_map([], Self::row_to_asset)? {
                rows.push(item?);
            }
        }
        Ok(rows)
    }

    fn row_to_asset(row: &rusqlite::Row<'_>) -> rusqlite::Result<Asset> {
        let exif_str: String = row.get(10)?;
        let exif: Value = serde_json::from_str(&exif_str).unwrap_or_else(|_| serde_json::json!({}));
        Ok(Asset {
            id: row.get(0)?,
            vault_id: row.get(1)?,
            uploaded_by_user_id: row.get(2)?,
            rel_path: row.get(3)?,
            sha256: row.get(4)?,
            mime_type: row.get(5)?,
            width: row.get(6)?,
            height: row.get(7)?,
            camera_make: row.get(8)?,
            camera_model: row.get(9)?,
            exif,
            taken_at: row.get::<_, Option<String>>(11)?.map(|s| Self::parse_ts(&s)),
            trashed_at: row.get::<_, Option<String>>(12)?.map(|s| Self::parse_ts(&s)),
            trashed_by_user_id: row.get(13)?,
            trash_reason: row.get(14)?,
            created_at: Self::parse_ts(&row.get::<_, String>(15)?),
        })
    }

    fn get_asset_inner(conn: &Connection, asset_id: &str) -> Result<Asset> {
        let sql = format!("SELECT {ASSET_SELECT_COLS} FROM assets WHERE id = ?1");
        conn.query_row(&sql, params![asset_id], Self::row_to_asset)
            .optional()?
            .ok_or_else(|| MoraError::NotFound(format!("asset {asset_id}")))
    }

    pub fn trash_asset(
        &self,
        asset_id: &str,
        actor_user_id: &str,
        reason: Option<String>,
    ) -> Result<Asset> {
        let conn = self.conn.lock().unwrap();
        let asset = Self::get_asset_inner(&conn, asset_id)?;
        let role = Self::get_member_role_inner(&conn, &asset.vault_id, actor_user_id)?.ok_or_else(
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
            &conn,
            actor_user_id,
            "asset.trashed",
            "asset",
            asset_id,
            serde_json::json!({ "vault_id": asset.vault_id, "reason": reason }),
        )?;
        Self::get_asset_inner(&conn, asset_id)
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
            serde_json::json!({ "vault_id": asset.vault_id }),
        )?;
        Self::get_asset_inner(&conn, asset_id)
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
        let asset = Self::get_asset_inner(&conn, asset_id)?;
        let role = Self::get_member_role_inner(&conn, &asset.vault_id, created_by_user_id)?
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
    // GPU Compute Nodes (LAN / Cloud Endpoints)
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

    // -----------------------------------------------------------------------
    // Plugin Registry (Mora Plugin Protocol v1)
    // -----------------------------------------------------------------------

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
    // Durable Pull Queue (Workers & Agentic Pipelines)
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
        let lease_expires = (now + Duration::seconds(req.lease_seconds.clamp(10, 3600))).to_rfc3339();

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
                 FROM jobs
                 WHERE status = 'queued'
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
    // Human Review Inbox (Agentic Guardrail)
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

    pub fn list_proposals(&self, status_filter: Option<ProposalStatus>) -> Result<Vec<ReviewProposal>> {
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
            serde_json::json!({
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
    // System Stats
    // -----------------------------------------------------------------------

    pub fn system_stats(&self) -> Result<SystemStats> {
        let conn = self.conn.lock().unwrap();
        let vaults: i64 = conn.query_row("SELECT COUNT(*) FROM vaults", [], |r| r.get(0))?;
        let active_assets: i64 = conn.query_row(
            "SELECT COUNT(*) FROM assets WHERE trashed_at IS NULL",
            [],
            |r| r.get(0),
        )?;
        let trashed_assets: i64 = conn.query_row(
            "SELECT COUNT(*) FROM assets WHERE trashed_at IS NOT NULL",
            [],
            |r| r.get(0),
        )?;
        let plugins: i64 = conn.query_row("SELECT COUNT(*) FROM plugins", [], |r| r.get(0))?;
        let compute_nodes: i64 =
            conn.query_row("SELECT COUNT(*) FROM compute_nodes", [], |r| r.get(0))?;
        let queued_jobs: i64 = conn.query_row(
            "SELECT COUNT(*) FROM jobs WHERE status IN ('queued', 'leased')",
            [],
            |r| r.get(0),
        )?;
        let pending_reviews: i64 = conn.query_row(
            "SELECT COUNT(*) FROM review_proposals WHERE status = 'pending'",
            [],
            |r| r.get(0),
        )?;
        Ok(SystemStats {
            version: env!("CARGO_PKG_VERSION").to_string(),
            plugin_protocol_version: PLUGIN_PROTOCOL_VERSION.to_string(),
            vaults,
            active_assets,
            trashed_assets,
            plugins,
            compute_nodes,
            queued_jobs,
            pending_reviews,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
        assert!(db.list_vault_assets(&family.id, false).unwrap().is_empty());
        assert_eq!(db.list_vault_assets(&family.id, true).unwrap().len(), 1);

        let restored = db.restore_asset(&asset.id, &partner.id).unwrap();
        assert!(restored.trashed_at.is_none());
        assert_eq!(db.list_vault_assets(&family.id, false).unwrap().len(), 1);
    }

    #[test]
    fn plugin_registry_rejects_hard_delete_scope_and_accepts_spektrafilm() {
        let db = MoraDb::open_in_memory().unwrap();

        let bad = PluginManifest {
            id: "evil.cleaner".into(),
            name: "Bad Plugin".into(),
            version: "0.1.0".into(),
            protocol_version: "1.0".into(),
            license: "MIT".into(),
            author: "Test".into(),
            homepage: None,
            capabilities: vec!["agent.workflow".into()],
            execution_modes: vec!["pull_queue".into()],
            endpoint_url: None,
            scopes: vec!["assets:hard_delete".into()],
            ui_schema: json!({}),
        };
        assert!(matches!(db.register_plugin(bad), Err(MoraError::Forbidden(_))));

        let spektra = PluginManifest {
            id: "org.moraphotos.spektrafilm".into(),
            name: "SpektraFilm Optical Darkroom".into(),
            version: "0.1.0".into(),
            protocol_version: "1.0".into(),
            license: "GPL-3.0".into(),
            author: "Mora Community".into(),
            homepage: Some("https://github.com/moraphotos/mora".into()),
            capabilities: vec!["darkroom.pipeline".into()],
            execution_modes: vec!["pull_queue".into(), "direct_rpc".into()],
            endpoint_url: Some("http://192.168.31.25:8120".into()),
            scopes: vec!["assets:read_original".into(), "derivatives:write".into()],
            ui_schema: json!({
                "slot": "darkroom.inspector",
                "controls": [
                    { "key": "film_stock", "type": "select", "default": "kodak_portra_400" }
                ]
            }),
        };
        let saved = db.register_plugin(spektra).unwrap();
        assert_eq!(saved.manifest.id, "org.moraphotos.spektrafilm");
        assert_eq!(db.list_plugins().unwrap().len(), 1);
    }

    #[test]
    fn durable_pull_queue_and_compute_nodes_lifecycle() {
        let db = MoraDb::open_in_memory().unwrap();
        let owner = db.create_user("lucas@moraphotos.com", "Lucas").unwrap();
        let vault = db
            .create_vault("Family", VaultKind::Shared, &owner.id, None, false)
            .unwrap();

        let node = db
            .upsert_compute_node("lucaspc-rtx3080ti", "http://192.168.31.25:8120/", 10)
            .unwrap();
        assert_eq!(node.endpoint_url, "http://192.168.31.25:8120");
        assert_eq!(db.list_compute_nodes().unwrap().len(), 1);

        let job = db
            .enqueue_job(NewJob {
                capability: "darkroom.pipeline".into(),
                target_plugin_id: Some("org.moraphotos.gpu-node".into()),
                asset_id: None,
                payload: json!({ "film_stock": "kodak_portra_400" }),
                priority: 10,
                max_attempts: 2,
            })
            .unwrap();
        assert_eq!(job.status, JobStatus::Queued);

        let claimed = db
            .claim_jobs(ClaimJobsRequest {
                plugin_id: "org.moraphotos.gpu-node".into(),
                worker_id: "lucaspc".into(),
                capabilities: vec!["darkroom.pipeline".into()],
                max_jobs: 4,
                lease_seconds: 60,
            })
            .unwrap();
        assert_eq!(claimed.len(), 1);

        let failed_once = db
            .fail_job(&job.id, "lucaspc", "transient oom", true)
            .unwrap();
        assert_eq!(failed_once.status, JobStatus::Queued);

        let reclaimed = db
            .claim_jobs(ClaimJobsRequest {
                plugin_id: "org.moraphotos.gpu-node".into(),
                worker_id: "lucaspc".into(),
                capabilities: vec!["darkroom.pipeline".into()],
                max_jobs: 1,
                lease_seconds: 60,
            })
            .unwrap();
        assert_eq!(reclaimed[0].attempts, 2);
        db.heartbeat_job(&job.id, "lucaspc", 120).unwrap();
        let done = db
            .complete_job(&job.id, "lucaspc", json!({ "rendered": true }))
            .unwrap();
        assert_eq!(done.status, JobStatus::Completed);

        let proposal = db
            .create_proposal(NewReviewProposal {
                vault_id: vault.id.clone(),
                kind: "pick_best_in_burst".into(),
                target_asset_ids: vec!["ast_1".into(), "ast_2".into()],
                payload: json!({ "best": "ast_1" }),
                rationale: "Sharpest focus and balanced sky".into(),
                confidence: Some(0.94),
                created_by_plugin_id: "org.moraphotos.vlm-curator".into(),
            })
            .unwrap();
        let approved = db.resolve_proposal(&proposal.id, &owner.id, true).unwrap();
        assert_eq!(approved.status, ProposalStatus::Approved);
    }
}
