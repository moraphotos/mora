export interface SystemStats {
  version: string;
  plugin_protocol_version: string;
  vaults: number;
  active_assets: number;
  trashed_assets: number;
  archived_assets: number;
  favorites_assets: number;
  indexed_assets: number;
  geotagged_assets: number;
  albums: number;
  entities: number;
  shared_links: number;
  plugins: number;
  compute_nodes: number;
  queued_jobs: number;
  pending_reviews: number;
}

export interface User {
  id: string;
  email: string;
  display_name: string;
  role_label: string;
}

export interface Vault {
  id: string;
  name: string;
  kind: "personal" | "shared";
  root_path: string | null;
  read_only_fs: boolean;
}

export interface PlaceNames {
  place_name?: string | null;
  place_name_zh?: string | null;
}

export interface PlaceSummary {
  city: string;
  country: string;
  country_code: string;
  place_name: string;
  place_name_zh: string;
  count: number;
  cover_asset_id: string;
  lat: number;
  lng: number;
}

export interface Asset extends PlaceNames {
  place_city?: string | null;
  place_country?: string | null;
  place_country_code?: string | null;
  id: string;
  vault_id: string;
  uploaded_by_user_id: string;
  rel_path: string;
  mime_type: string;
  media_type: string;
  width: number | null;
  height: number | null;
  camera_make: string | null;
  camera_model: string | null;
  exif: {
    lens?: string | null;
    focal_length?: string | null;
    aperture?: string | null;
    shutter?: string | null;
    iso?: string | null;
    date_original?: string | null;
  };
  latitude: number | null;
  longitude: number | null;
  is_favorite: boolean;
  is_archived: boolean;
  rating: number;
  caption: string;
  ocr_text: string;
  dominant_color: string | null;
  quality_score: number | null;
  is_blurry: boolean;
  vision_indexed_at: string | null;
  tags: string[];
  has_recipe: boolean;
  taken_at: string | null;
  trashed_at: string | null;
  trashed_by_user_id: string | null;
  trash_reason: string | null;
  trash_expires_at?: string | null;
  created_at: string;
  stack_id: string;
  stack_role: StackRole;
  stack_pinned?: boolean;
  file_size?: number;
  duration_ms?: number | null;
  recipe_id?: string | null;
  trip_folder?: string;
  stack_count?: number;
  has_raw?: boolean;
  has_edit?: boolean;
}

export type StackRole = "negative" | "camera" | "edit" | "recipe";

/** Ultra-light timeline row (one per stack cover). */
export interface TimelineItem extends PlaceNames {
  id: string;
  stack_id: string;
  stack_count: number;
  stack_role: StackRole;
  has_raw: boolean;
  has_edit: boolean;
  media_type: string;
  duration_ms: number | null;
  captured_at: string;
  width: number | null;
  height: number | null;
  dominant_color: string | null;
  camera_model: string | null;
  has_gps: boolean;
  has_recipe: boolean;
  is_favorite: boolean;
  trip_folder: string;
  original_filename: string;
  /** Set client-side: the vault this row was listed from. */
  vault_id?: string;
}

export interface MemoriesResponse {
  date: string;
  window_days: number;
  groups: MemoryYearGroup[];
}

export interface MemoryYearGroup {
  year: number;
  years_ago: number;
  title_zh: string;
  title_en: string;
  subtitle_zh: string | null;
  subtitle_en: string | null;
  total_count: number;
  cover_asset_id: string;
  items: TimelineItem[];
}

export interface DuplicatesResponse {
  mode: string;
  threshold: number;
  total_groups: number;
  total_reclaimable_bytes: number;
  groups: DuplicateGroup[];
}

export interface DuplicateGroup {
  id: string;
  kind: "exact" | "similar";
  similarity: number;
  recommended_keep_id: string;
  reclaimable_bytes: number;
  captured_at: string | null;
  items: DuplicateItem[];
}

export interface DuplicateItem extends Omit<TimelineItem, "duration_ms" | "has_gps"> {
  rating: number;
  file_size: number;
  is_blurry: boolean;
}

export interface StackLayer extends Asset {
  recipe: Recipe | null;
}

export interface StackDetail {
  stack_id: string;
  cover_asset_id: string | null;
  darkroom_source_asset_id: string | null;
  layers: StackLayer[];
}

export interface TrashSummary {
  count: number;
  stack_count: number;
  total_bytes: number;
}

export interface AuthStatus {
  setup_needed: boolean;
  authenticated: boolean;
  user: User | null;
  auth_disabled: boolean;
  /** Public `--read-only-demo`: every write except cached darkroom renders is refused. */
  read_only_demo?: boolean;
}

/** One darkroom pipeline stage, as stored in recipes and sent to `/darkroom/pipeline`. */
export interface Stage {
  plugin: string;
  enabled: boolean;
  params: Record<string, unknown>;
}

/** Schema of a stage (builtin or `@mora_filter` custom), from the GPU manifest. */
export interface StageSpec {
  id: string;
  name: string;
  kind?: "builtin" | "custom";
  description?: string;
  controls: UiControl[];
}

export interface Album {
  id: string;
  vault_id: string | null;
  title: string;
  description: string;
  cover_asset_id: string | null;
  sort_order?: "newest" | "oldest" | "custom";
  asset_count: number;
  created_by_user_id: string;
  created_at: string;
  updated_at: string;
}

export interface SharedLink {
  id: string;
  token: string;
  title: string;
  album_id: string | null;
  asset_id: string | null;
  allow_download: boolean;
  expires_at: string | null;
  created_at: string;
}

export interface EntityCluster {
  id: string;
  kind: "person" | "pet";
  species: string;
  name: string | null;
  cover_detection_id: string | null;
  cover_asset_id: string | null;
  hidden: boolean;
  asset_count: number;
}

export interface AssetDetection {
  id: string;
  asset_id: string;
  entity_id: string | null;
  entity_name: string | null;
  kind: string;
  label: string;
  bbox: [number, number, number, number];
  confidence: number;
}

export interface MergeSuggestion {
  entity_a: EntityCluster;
  entity_b: EntityCluster;
  similarity: number;
}

/** Scope for `POST /ai/curate` and `/ai/curate/estimate`. */
export interface CurateScope {
  vault_id: string;
  trip_folder?: string;
  album_id?: string;
  asset_ids?: string[];
}

export interface SearchHit {
  asset: Asset;
  score: number;
  match_reasons: string[];
}

export interface SearchFacets {
  cameras: string[];
  tags: [string, number][];
  years: string[];
  geotagged_count: number;
  indexed_count: number;
  favorites_count: number;
  recipes_count: number;
}

export interface Recipe {
  id: string;
  asset_id: string;
  name: string;
  is_active: boolean;
  nodes: {
    id: string;
    plugin_id: string;
    plugin_version: string;
    enabled: boolean;
    params: Record<string, unknown>;
  }[];
  stages?: Stage[];
  grain_seed?: number;
  updated_at: string;
}

export interface UiControl {
  key: string;
  type: "slider" | "select" | "toggle" | "text" | "color";
  label: string;
  default?: string | number | boolean;
  min?: number;
  max?: number;
  step?: number;
  options?: { value: string; label: string }[];
}

export interface PluginRecord {
  id: string;
  name: string;
  version: string;
  license: string;
  author: string;
  capabilities: string[];
  execution_modes: string[];
  endpoint_url?: string | null;
  scopes: string[];
  ui_schema?: {
    slot?: string;
    title?: string;
    controls?: UiControl[];
    config_controls?: UiControl[];
  };
  enabled?: boolean;
  config?: Record<string, unknown> | null;
  last_seen_at?: string;
}

export interface ComputeNodeStatus {
  id: string;
  name: string;
  endpoint_url: string;
  priority: number;
  enabled: boolean;
  online: boolean;
  latency_ms: number | null;
  health?: {
    node_name?: string;
    version?: string;
    nas_mount_root?: string | null;
    caches?: Record<string, { entries?: number; bytes?: number; ram_bytes?: number; disk_bytes?: number; [k: string]: unknown }>;
    gpu?: {
      backend: string;
      device_name: string;
      cuda_version: string | null;
      vram_total_mib: number;
      vram_used_mib: number;
      vram_free_mib: number;
    };
    capabilities?: string[];
    engines?: {
      thumbnail?: string;
      spektrafilm?: {
        available: boolean;
        version: string | null;
        film_stocks?: number;
        print_papers?: number;
        grain?: string;
      };
      heif?: boolean;
      ffmpeg?: boolean;
      vision?: { device: string; siglip_model: string; modules: Record<string, string> };
      rawpy?: boolean;
    };
    metrics?: {
      thumbnails_rendered: number;
      darkroom_rendered: number;
      vision_analyzed?: number;
      avg_thumbnail_ms: number;
      avg_darkroom_ms: number;
      avg_vision_ms?: number;
      uptime_seconds: number;
    };
  } | null;
}

export interface VisionIndexState {
  running: boolean;
  paused?: boolean;
  total: number;
  completed: number;
  failed: number;
  last_error: string | null;
  elapsed_ms: number;
  current_asset_id?: string | null;
  priority_queue?: number;
  recent_failures?: { asset_id: string; error: string; at: string }[];
  concurrency?: number;
  rate_per_sec?: number;
  eta_secs?: number | null;
}

/** One background prewarm pipeline (`GET /prewarm/status`). */
export interface PrewarmPipelineState {
  running: boolean;
  paused: boolean;
  total: number;
  completed: number;
  skipped: number;
  failed: number;
  concurrency: number;
  rate_per_sec: number;
  eta_secs: number | null;
  last_error: string | null;
}

export interface PrewarmStatus {
  thumbs: PrewarmPipelineState;
  videos: PrewarmPipelineState;
}

/** Personal access token metadata (`/auth/tokens`); the secret is only returned once, on create. */
export interface ApiTokenInfo {
  id: string;
  user_id: string;
  name: string;
  prefix: string;
  scopes: string[];
  created_at: string;
  expires_at?: string | null;
  last_used_at?: string | null;
  revoked_at?: string | null;
}

export interface ReviewProposal {
  id: string;
  vault_id: string;
  kind: string;
  target_asset_ids: string[];
  payload: Record<string, unknown>;
  rationale: string;
  confidence: number | null;
  created_by_plugin_id: string;
  status: "pending" | "approved" | "rejected";
}

export interface WebhookEndpoint {
  id: string;
  name: string;
  url: string;
  events: string[];
  enabled: boolean;
  created_at: string;
}

export interface AuditEntry {
  id: string;
  actor_id: string;
  action: string;
  target_type: string;
  target_id: string;
  metadata: Record<string, unknown>;
  created_at: string;
}

export type NavSection =
  | "photos"
  | "explore"
  | "people"
  | "map"
  | "albums"
  | "favorites"
  | "archive"
  | "trash"
  | "duplicates"
  | "reviews"
  | "compute";

export function formatCamera(asset: Asset): string {
  if (asset.camera_model) {
    return asset.camera_model
      .replace(/^LEICA\s+/i, "Leica ")
      .replace(/^FUJIFILM\s+/i, "Fuji ")
      .trim();
  }
  return asset.camera_make?.trim() ?? "";
}

/** Full asset → the light timeline row shape (Explore / Trash reuse the virtual grid). */
export function assetToItem(a: Asset): TimelineItem {
  return {
    id: a.id,
    place_name: a.place_name,
    place_name_zh: a.place_name_zh,
    stack_id: a.stack_id ?? a.id,
    stack_count: a.stack_count ?? 1,
    stack_role: a.stack_role ?? "camera",
    has_raw: a.has_raw ?? false,
    has_edit: a.has_edit ?? false,
    media_type: a.media_type,
    duration_ms: a.duration_ms ?? null,
    captured_at: a.taken_at ?? a.created_at,
    width: a.width,
    height: a.height,
    dominant_color: a.dominant_color,
    camera_model: a.camera_model,
    has_gps: a.latitude !== null && a.longitude !== null,
    has_recipe: a.has_recipe,
    is_favorite: a.is_favorite,
    trip_folder: a.trip_folder ?? "",
    original_filename: a.rel_path.split("/").pop() ?? a.rel_path,
  };
}
