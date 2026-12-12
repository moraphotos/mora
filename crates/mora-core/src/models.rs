use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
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
    pub role_label: String,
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
    pub media_type: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub exif: Value,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub place_city: Option<String>,
    pub place_country: Option<String>,
    pub place_country_code: Option<String>,
    pub place_name: Option<String>,
    pub place_name_zh: Option<String>,
    pub is_favorite: bool,
    pub is_archived: bool,
    pub rating: i64,
    pub caption: String,
    pub ocr_text: String,
    pub dominant_color: Option<String>,
    pub quality_score: Option<f64>,
    pub is_blurry: bool,
    pub vision_indexed_at: Option<DateTime<Utc>>,
    pub tags: Vec<String>,
    pub has_recipe: bool,
    pub taken_at: Option<DateTime<Utc>>,
    pub trashed_at: Option<DateTime<Utc>>,
    pub trashed_by_user_id: Option<String>,
    pub trash_reason: Option<String>,
    pub trash_expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    /// Stack (RAW + camera JPEG + edits + virtual copies) this layer belongs to.
    pub stack_id: String,
    /// `negative` | `camera` | `edit` | `recipe`
    pub stack_role: String,
    pub stack_pinned: bool,
    pub file_size: i64,
    pub file_mtime_ms: i64,
    pub duration_ms: Option<i64>,
    /// Set for `stack_role = 'recipe'` virtual copies (no physical file).
    pub recipe_id: Option<String>,
    /// VLM curator aesthetic score (0..10).
    pub aesthetic_score: Option<f64>,
    /// `caption` was written by the AI curator (safe to overwrite / revert).
    pub ai_caption_generated: bool,
    /// Trip folder derived from `rel_path` (`Albums/2024NZ/x.dng` -> `2024NZ`).
    pub trip_folder: String,
    // Stack aggregates (filled by list queries)
    pub stack_count: i64,
    pub has_raw: bool,
    pub has_edit: bool,
}

/// One file discovered by the scanner, ready to upsert.
#[derive(Debug, Clone, Default)]
pub struct ScannedFile {
    pub rel_path: String,
    pub mime_type: String,
    pub media_type: String,
    pub stack_role: String,
    pub file_size: i64,
    pub file_mtime_ms: i64,
    pub sha256: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub exif: Value,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub taken_at: Option<DateTime<Utc>>,
    pub duration_ms: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StackStats {
    pub total_files: usize,
    pub total_stacks: usize,
    pub multi_layer_stacks: usize,
    pub edit_orphans: usize,
}

/// Ultra-light timeline row (one per stack cover).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineItem {
    pub place_name: Option<String>,
    pub place_name_zh: Option<String>,
    pub id: String,
    pub stack_id: String,
    pub stack_count: i64,
    pub stack_role: String,
    pub has_raw: bool,
    pub has_edit: bool,
    pub media_type: String,
    pub duration_ms: Option<i64>,
    pub captured_at: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub dominant_color: Option<String>,
    pub camera_model: Option<String>,
    pub has_gps: bool,
    pub has_recipe: bool,
    pub is_favorite: bool,
    pub trip_folder: String,
    pub original_filename: String,
}

/// Ultra-light geotagged stack cover row for the world map (~90 KB gzipped for 10k photos).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapPoint {
    pub place_name: Option<String>,
    pub place_name_zh: Option<String>,
    pub id: String,
    pub vault_id: String,
    pub stack_id: String,
    pub lat: f64,
    pub lng: f64,
    pub taken_at: Option<String>,
    pub trip_folder: String,
    pub filename: String,
    pub camera_model: Option<String>,
    pub dominant_color: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StackLayer {
    #[serde(flatten)]
    pub asset: Asset,
    pub recipe: Option<Recipe>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StackDetail {
    pub stack_id: String,
    pub cover_asset_id: Option<String>,
    pub darkroom_source_asset_id: Option<String>,
    pub layers: Vec<StackLayer>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrashSummary {
    pub count: i64,
    pub stack_count: i64,
    pub total_bytes: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Invite {
    pub token: String,
    pub role: String,
    pub created_by: String,
    pub display_hint: Option<String>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub used_by: Option<String>,
    pub used_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AssetPatch {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clear_location: bool,
    pub is_favorite: Option<bool>,
    pub is_archived: Option<bool>,
    pub rating: Option<i64>,
    pub caption: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latitude: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub longitude: Option<f64>,
    pub tags: Option<Vec<String>>,
    /// Absent: unchanged; `null`: cleared; RFC 3339 timestamp: set.
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub taken_at: Option<Option<DateTime<Utc>>>,
}

/// Distinguish an absent field (`None`) from an explicit `null` (`Some(None)`).
pub fn double_option<'de, T, D>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

pub const ALBUM_SORT_ORDERS: &[&str] = &["newest", "oldest", "custom"];

fn default_newest() -> String {
    "newest".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Album {
    pub id: String,
    pub vault_id: Option<String>,
    pub title: String,
    pub description: String,
    pub cover_asset_id: Option<String>,
    pub asset_count: i64,
    pub created_by_user_id: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// `newest` | `oldest` | `custom` (order added)
    #[serde(default = "default_newest")]
    pub sort_order: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SharedLink {
    pub id: String,
    pub token: String,
    pub title: String,
    pub album_id: Option<String>,
    pub asset_id: Option<String>,
    pub allow_download: bool,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_by_user_id: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntityCluster {
    pub id: String,
    pub kind: String,
    pub species: String,
    pub name: Option<String>,
    pub cover_detection_id: Option<String>,
    pub cover_asset_id: Option<String>,
    pub hidden: bool,
    pub asset_count: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetDetection {
    pub id: String,
    pub asset_id: String,
    pub entity_id: Option<String>,
    pub entity_name: Option<String>,
    pub kind: String,
    pub label: String,
    pub bbox: [f64; 4],
    pub confidence: f64,
    /// Set by a manual Lightbox correction; re-clustering leaves it alone.
    #[serde(default)]
    pub manual_lock: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub asset: Asset,
    pub score: f64,
    pub match_reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchFacets {
    pub cameras: Vec<String>,
    pub tags: Vec<(String, i64)>,
    pub years: Vec<String>,
    pub geotagged_count: i64,
    pub indexed_count: i64,
    pub favorites_count: i64,
    pub recipes_count: i64,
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
    /// Ordered multi-stage darkroom pipeline.
    pub stages: Value,
    pub grain_seed: i64,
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
    pub capabilities: Vec<String>,
    #[serde(default = "default_execution_modes")]
    pub execution_modes: Vec<String>,
    #[serde(default)]
    pub endpoint_url: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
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
    pub config: Value,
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
pub struct WebhookEndpoint {
    pub id: String,
    pub name: String,
    pub url: String,
    pub events: Vec<String>,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: String,
    pub actor_id: String,
    pub action: String,
    pub target_type: String,
    pub target_id: String,
    pub metadata: Value,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemStats {
    pub version: String,
    pub plugin_protocol_version: String,
    pub vaults: i64,
    pub active_assets: i64,
    pub trashed_assets: i64,
    pub archived_assets: i64,
    pub favorites_assets: i64,
    pub indexed_assets: i64,
    pub geotagged_assets: i64,
    pub albums: i64,
    pub entities: i64,
    pub shared_links: i64,
    pub plugins: i64,
    pub compute_nodes: i64,
    pub queued_jobs: i64,
    pub pending_reviews: i64,
}

/// BYOK AI provider settings (`api_key_enc` is AES-256-GCM sealed by the server).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiConfigRecord {
    pub provider: String,
    pub base_url: String,
    pub model: String,
    #[serde(skip_serializing)]
    pub api_key_enc: Option<String>,
    pub key_hint: Option<String>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CurationRun {
    pub id: String,
    pub vault_id: String,
    pub scope: Value,
    pub model: String,
    pub reviewed_count: i64,
    pub grid_count: i64,
    pub estimated_usd: f64,
    pub proposals_created: i64,
    pub captions_updated: i64,
    pub created_by_user_id: String,
    pub created_at: DateTime<Utc>,
}

/// Same-kind entity pair whose centroids look alike (People & Pets merge triage).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeSuggestion {
    pub entity_a: EntityCluster,
    pub entity_b: EntityCluster,
    pub similarity: f32,
}

/// One physical original as stored in a Mora Vault backup manifest.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupFile {
    pub vault_id: String,
    pub rel_path: String,
    pub size: i64,
    pub mtime_ms: i64,
    pub sha256: String,
    pub taken_at: Option<String>,
    /// `[{ "pack_id": hex, "offset": u64, "length": u64 }]`, in file order.
    pub segments: Value,
}

/// Personal Access Token scopes. `admin` grants everything.
pub const API_TOKEN_SCOPES: &[&str] = &["read", "write", "darkroom", "ai", "admin"];

/// Public metadata of a Personal Access Token (the plaintext is shown only once).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ApiTokenInfo {
    pub id: String,
    pub user_id: String,
    pub name: String,
    pub prefix: String,
    pub scopes: Vec<String>,
    pub created_at: String,
    pub expires_at: Option<String>,
    pub last_used_at: Option<String>,
    pub revoked_at: Option<String>,
}

/// Library composition for `GET /api/v1/stats`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LibraryCounts {
    pub files: i64,
    pub stacks: i64,
    pub albums: i64,
    pub trashed: i64,
    pub videos: i64,
    pub raws: i64,
    pub edits: i64,
    pub virtual_copies: i64,
    /// Image stacks eligible for Vision indexing.
    pub vision_targets: i64,
    pub vision_indexed: i64,
}

#[derive(Debug, Serialize)]
pub struct PlaceSummary {
    pub city: String,
    pub country: String,
    pub country_code: String,
    pub place_name: String,
    pub place_name_zh: String,
    pub count: usize,
    pub cover_asset_id: String,
    pub lat: f64,
    pub lng: f64,
}

#[derive(Debug, Serialize)]
pub struct Memories {
    pub date: chrono::NaiveDate,
    pub window_days: u32,
    pub groups: Vec<MemoryGroup>,
}

#[derive(Debug, Serialize)]
pub struct MemoryGroup {
    pub year: i32,
    pub years_ago: i32,
    pub title_zh: String,
    pub title_en: String,
    pub subtitle_zh: Option<String>,
    pub subtitle_en: Option<String>,
    pub total_count: usize,
    pub cover_asset_id: String,
    pub items: Vec<TimelineItem>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DuplicateMode {
    #[default]
    All,
    Exact,
    Similar,
}

#[derive(Debug, Serialize)]
pub struct Duplicates {
    pub mode: DuplicateMode,
    pub threshold: f32,
    pub total_groups: usize,
    pub total_reclaimable_bytes: i64,
    pub groups: Vec<DuplicateGroup>,
}

#[derive(Debug, Serialize)]
pub struct DuplicateGroup {
    pub id: String,
    pub kind: &'static str,
    pub similarity: f32,
    pub recommended_keep_id: String,
    pub reclaimable_bytes: i64,
    pub captured_at: Option<DateTime<Utc>>,
    pub items: Vec<DuplicateItem>,
}

#[derive(Debug, Serialize)]
pub struct DuplicateItem {
    pub id: String,
    pub stack_id: String,
    pub stack_count: i64,
    pub stack_role: String,
    pub has_raw: bool,
    pub has_edit: bool,
    pub has_recipe: bool,
    pub is_favorite: bool,
    pub rating: i64,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub file_size: i64,
    pub media_type: String,
    pub captured_at: Option<DateTime<Utc>>,
    pub camera_model: Option<String>,
    pub original_filename: String,
    pub trip_folder: String,
    pub dominant_color: Option<String>,
    pub is_blurry: bool,
}
