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

export interface Asset {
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
  created_at: string;
}

export interface Album {
  id: string;
  vault_id: string | null;
  title: string;
  description: string;
  cover_asset_id: string | null;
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
  updated_at: string;
}

export interface UiControl {
  key: string;
  type: "slider" | "select" | "toggle" | "text";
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
  };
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
      spektrafilm?: { available: boolean; version: string | null };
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
  total: number;
  completed: number;
  failed: number;
  last_error: string | null;
  elapsed_ms: number;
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
