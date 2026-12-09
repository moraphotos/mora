use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PLUGIN_PROTOCOL_VERSION: &str = "1.0";

/// Forbidden scope invariant: plugins must never hard-delete assets directly.
pub const FORBIDDEN_PLUGIN_SCOPES: &[&str] = &["assets:hard_delete", "assets:purge"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VaultKind {
    Personal,
    Shared,
}

impl VaultKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Personal => "personal",
            Self::Shared => "shared",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "personal" => Some(Self::Personal),
            "shared" => Some(Self::Shared),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VaultRole {
    Owner,
    CoAdmin,
    Editor,
    Viewer,
}

impl VaultRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::CoAdmin => "co_admin",
            Self::Editor => "editor",
            Self::Viewer => "viewer",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "owner" => Some(Self::Owner),
            "co_admin" => Some(Self::CoAdmin),
            "editor" => Some(Self::Editor),
            "viewer" => Some(Self::Viewer),
            _ => None,
        }
    }

    pub fn can_edit_metadata(&self) -> bool {
        matches!(self, Self::Owner | Self::CoAdmin | Self::Editor)
    }

    /// Both `owner` and `co_admin` have equal household trash & restore authority.
    pub fn can_trash_asset(&self, uploader_user_id: &str, actor_user_id: &str) -> bool {
        match self {
            Self::Owner | Self::CoAdmin => true,
            Self::Editor => uploader_user_id == actor_user_id,
            Self::Viewer => false,
        }
    }

    pub fn can_manage_vault(&self) -> bool {
        matches!(self, Self::Owner | Self::CoAdmin)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub id: String,
    pub email: String,
    pub display_name: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Vault {
    pub id: String,
    pub name: String,
    pub kind: VaultKind,
    pub root_path: Option<String>,
    pub read_only_fs: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultMember {
    pub vault_id: String,
    pub user_id: String,
    pub role: VaultRole,
    pub show_in_timeline: bool,
    pub joined_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Asset {
    pub id: String,
    pub vault_id: String,
    pub uploaded_by_user_id: String,
    pub rel_path: String,
    pub sha256: Option<String>,
    pub mime_type: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub exif: Value,
    pub taken_at: Option<DateTime<Utc>>,
    pub trashed_at: Option<DateTime<Utc>>,
    pub trashed_by_user_id: Option<String>,
    pub trash_reason: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComputeNode {
    pub id: String,
    pub name: String,
    pub endpoint_url: String,
    pub priority: i64,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecipeNode {
    pub id: String,
    pub plugin_id: String,
    pub plugin_version: String,
    pub enabled: bool,
    pub params: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recipe {
    pub id: String,
    pub asset_id: String,
    pub name: String,
    pub is_active: bool,
    pub nodes: Vec<RecipeNode>,
    pub created_by_user_id: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default = "default_protocol_version")]
    pub protocol_version: String,
    pub license: String,
    pub author: String,
    #[serde(default)]
    pub homepage: Option<String>,
    /// Supported extension points (e.g. "darkroom.pipeline", "vision.analyzer", "agent.workflow")
    pub capabilities: Vec<String>,
    /// Supported execution modes ("pull_queue", "direct_rpc")
    #[serde(default = "default_execution_modes")]
    pub execution_modes: Vec<String>,
    /// Optional Fast-Lane HTTP RPC endpoint (e.g. for interactive darkroom previews)
    #[serde(default)]
    pub endpoint_url: Option<String>,
    /// Declared permission scopes (cannot include `assets:hard_delete`)
    #[serde(default)]
    pub scopes: Vec<String>,
    /// Declarative UI parameter schema rendered dynamically by Mora Web UI
    #[serde(default)]
    pub ui_schema: Value,
}

fn default_protocol_version() -> String {
    PLUGIN_PROTOCOL_VERSION.to_string()
}

fn default_execution_modes() -> Vec<String> {
    vec!["pull_queue".to_string()]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginRecord {
    #[serde(flatten)]
    pub manifest: PluginManifest,
    pub enabled: bool,
    pub registered_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Leased,
    Completed,
    Failed,
}

impl JobStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Leased => "leased",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "queued" => Some(Self::Queued),
            "leased" => Some(Self::Leased),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub capability: String,
    pub target_plugin_id: Option<String>,
    pub asset_id: Option<String>,
    pub payload: Value,
    pub status: JobStatus,
    pub priority: i64,
    pub attempts: i64,
    pub max_attempts: i64,
    pub leased_by_worker_id: Option<String>,
    pub lease_expires_at: Option<DateTime<Utc>>,
    pub result: Option<Value>,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewJob {
    pub capability: String,
    #[serde(default)]
    pub target_plugin_id: Option<String>,
    #[serde(default)]
    pub asset_id: Option<String>,
    #[serde(default)]
    pub payload: Value,
    #[serde(default)]
    pub priority: i64,
    #[serde(default = "default_max_attempts")]
    pub max_attempts: i64,
}

fn default_max_attempts() -> i64 {
    3
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimJobsRequest {
    pub plugin_id: String,
    pub worker_id: String,
    pub capabilities: Vec<String>,
    #[serde(default = "default_max_claim")]
    pub max_jobs: i64,
    #[serde(default = "default_lease_seconds")]
    pub lease_seconds: i64,
}

fn default_max_claim() -> i64 {
    1
}

fn default_lease_seconds() -> i64 {
    120
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    Pending,
    Approved,
    Rejected,
}

impl ProposalStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "approved" => Some(Self::Approved),
            "rejected" => Some(Self::Rejected),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewProposal {
    pub id: String,
    pub vault_id: String,
    pub kind: String,
    pub target_asset_ids: Vec<String>,
    pub payload: Value,
    pub rationale: String,
    pub confidence: Option<f64>,
    pub created_by_plugin_id: String,
    pub status: ProposalStatus,
    pub resolved_by_user_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewReviewProposal {
    pub vault_id: String,
    pub kind: String,
    pub target_asset_ids: Vec<String>,
    #[serde(default)]
    pub payload: Value,
    pub rationale: String,
    #[serde(default)]
    pub confidence: Option<f64>,
    pub created_by_plugin_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemStats {
    pub version: String,
    pub plugin_protocol_version: String,
    pub vaults: i64,
    pub active_assets: i64,
    pub trashed_assets: i64,
    pub plugins: i64,
    pub compute_nodes: i64,
    pub queued_jobs: i64,
    pub pending_reviews: i64,
}
