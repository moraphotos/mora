//! API-first surface: OpenAPI 3.1 spec, offline docs page, capability manifest, system stats.

use std::path::Path;

use axum::Json;
use axum::extract::State;
use axum::http::{Method, header};
use axum::response::{Html, IntoResponse, Response};
use serde_json::{Map, Value, json};

use crate::{ApiResult, AppState};

/// Response kinds: `j` JSON, `b` binary (image/video/file), `h` HTML, `s` Server-Sent Events.
struct Op {
    method: &'static str,
    path: &'static str,
    tag: &'static str,
    summary: &'static str,
    /// Query params, e.g. `"size:integer, force:boolean"` (`!` marks required).
    query: &'static str,
    /// `""`, `"json:<fields>"`, `"multipart:<fields>"` or `"json:$Ref"`.
    body: &'static str,
    resp: char,
}

const fn op(
    method: &'static str,
    path: &'static str,
    tag: &'static str,
    summary: &'static str,
    query: &'static str,
    body: &'static str,
    resp: char,
) -> Op {
    Op {
        method,
        path,
        tag,
        summary,
        query,
        body,
        resp,
    }
}

const CURATE: &str = "json:vault_id!:string, trip_folder:string, album_id:string, asset_ids:string[], instruction:string, limit:integer";
const ASSET_SCOPE: &str = "json:reason:string, scope:string, actor_user_id:string";

/// Every `/api/v1` route registered in `lib.rs` (a unit test keeps them in sync).
const OPS: &[Op] = &[
    // system
    op("GET", "/health", "system", "Liveness probe", "", "", 'j'),
    op(
        "GET",
        "/stats",
        "system",
        "Library, Vision, cache, compute and pipeline statistics",
        "",
        "",
        'j',
    ),
    op(
        "GET",
        "/capabilities",
        "system",
        "Compact capability manifest (public)",
        "",
        "",
        'j',
    ),
    op(
        "GET",
        "/openapi.json",
        "system",
        "This OpenAPI 3.1 document (public)",
        "",
        "",
        'j',
    ),
    op(
        "GET",
        "/docs",
        "system",
        "Interactive offline API docs (public)",
        "",
        "",
        'h',
    ),
    op(
        "GET",
        "/system/info",
        "system",
        "Library counters and versions",
        "",
        "",
        'j',
    ),
    op(
        "GET",
        "/audit",
        "system",
        "Recent audit log",
        "limit:integer",
        "",
        'j',
    ),
    op(
        "GET",
        "/cache/{file}",
        "system",
        "Rendered export saved by a tool (contact sheets)",
        "",
        "",
        'b',
    ),
    // auth
    op(
        "GET",
        "/auth/status",
        "auth",
        "Who am I (session or token), setup state",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/auth/setup",
        "auth",
        "Create the first owner account (first run only)",
        "",
        "json:email:string, username:string, display_name:string, password!:string",
        'j',
    ),
    op(
        "POST",
        "/auth/login",
        "auth",
        "Sign in; sets the mora_session cookie",
        "",
        "json:login!:string, password!:string",
        'j',
    ),
    op("POST", "/auth/logout", "auth", "Sign out", "", "", 'j'),
    op(
        "POST",
        "/auth/invite",
        "auth",
        "Create a household invite link",
        "",
        "json:role:string, display_hint:string",
        'j',
    ),
    op(
        "GET",
        "/auth/invite/{token}",
        "auth",
        "Inspect an invite",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/auth/accept-invite",
        "auth",
        "Join the household with an invite",
        "",
        "json:token!:string, email:string, display_name!:string, password!:string",
        'j',
    ),
    op(
        "GET",
        "/auth/tokens",
        "auth",
        "List Personal Access Tokens",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/auth/tokens",
        "auth",
        "Mint a Personal Access Token (plaintext shown once)",
        "",
        "json:name!:string, scopes:string[], expires_days:integer",
        'j',
    ),
    op(
        "DELETE",
        "/auth/tokens/{id}",
        "auth",
        "Revoke a Personal Access Token",
        "",
        "",
        'j',
    ),
    // users & vaults
    op(
        "GET",
        "/users",
        "users",
        "List household members",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/users",
        "users",
        "Create a member (no password)",
        "",
        "json:email!:string, display_name!:string, role_label:string",
        'j',
    ),
    op("GET", "/vaults", "vaults", "List vaults", "", "", 'j'),
    op(
        "POST",
        "/vaults",
        "vaults",
        "Create a vault",
        "",
        "json:name!:string, kind!:string, owner_user_id:string, root_path:string, read_only_fs:boolean",
        'j',
    ),
    op(
        "GET",
        "/vaults/{vault_id}/members",
        "vaults",
        "List vault members",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/vaults/{vault_id}/members",
        "vaults",
        "Add a vault member",
        "",
        "json:user_id!:string, role!:string, show_in_timeline:boolean",
        'j',
    ),
    op(
        "POST",
        "/vaults/{vault_id}/scan",
        "vaults",
        "Rescan the vault folder",
        "",
        "json:actor_user_id:string",
        'j',
    ),
    op(
        "POST",
        "/vaults/{vault_id}/scan/dry-run",
        "vaults",
        "Preview what a scan would add",
        "",
        "",
        'j',
    ),
    op(
        "GET",
        "/vaults/{vault_id}/timeline",
        "vaults",
        "Light timeline items (gzip)",
        "filter:string",
        "",
        'j',
    ),
    op(
        "GET",
        "/vaults/{vault_id}/trash/summary",
        "vaults",
        "Shared Trash summary",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/vaults/{vault_id}/upload",
        "vaults",
        "Upload files (multipart `file` fields)",
        "",
        "multipart:file!:binary, actor_user_id:string",
        'j',
    ),
    op(
        "GET",
        "/vaults/{vault_id}/assets",
        "vaults",
        "List vault assets",
        "include_trashed:boolean, stacked:boolean",
        "",
        'j',
    ),
    op(
        "POST",
        "/vaults/{vault_id}/assets",
        "vaults",
        "Register an asset record",
        "",
        "json:rel_path!:string, mime_type!:string, sha256:string, width:integer, height:integer, uploaded_by_user_id:string",
        'j',
    ),
    // library
    op(
        "GET",
        "/places",
        "library",
        "Places by visible stack count",
        "limit:integer",
        "",
        'j',
    ),
    op(
        "GET",
        "/memories/on-this-day",
        "library",
        "On this day in earlier years",
        "date:string, window_days:integer, per_year:integer",
        "",
        'j',
    ),
    op(
        "GET",
        "/library/duplicates",
        "library",
        "Exact duplicates and similar bursts",
        "mode:string, threshold:number, window_secs:integer, limit:integer",
        "",
        'j',
    ),
    op(
        "GET",
        "/timeline",
        "library",
        "Timeline of stack covers",
        "vault_id:string, trashed:boolean, favorites:boolean, archived:boolean, geotagged:boolean, stacked:boolean",
        "",
        'j',
    ),
    op(
        "GET",
        "/map/points",
        "library",
        "Lightweight geotagged coordinates for the world map",
        "vault_id:string",
        "",
        'j',
    ),
    op(
        "GET",
        "/search",
        "library",
        "Hybrid semantic + lexical + EXIF search",
        "q:string, camera:string, tag:string, vault_id:string, year:string, favorite:boolean, has_recipe:boolean, trip_folder:string, orientation:string, entity:string, limit:integer",
        "",
        'j',
    ),
    op(
        "GET",
        "/search/facets",
        "library",
        "Search facets (cameras, tags, years)",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/assets/batch",
        "assets",
        "Batch action (favorite, archive, trash, restore, add_to_album, add_tags, shift_time_minutes, set_location, clear_location, apply_recipe)",
        "",
        "json:action!:string, asset_ids:string[], album_id:string, tags:string[], minutes:integer, latitude:number, longitude:number, recipe_params:object, scope:string, stages:array, create_virtual_copy:boolean, name:string, grain_seed:integer, trip_folder:string, vault_id:string",
        'j',
    ),
    op(
        "GET",
        "/assets/{asset_id}",
        "assets",
        "Get an asset",
        "",
        "",
        'j',
    ),
    op(
        "PATCH",
        "/assets/{asset_id}",
        "assets",
        "Update favorite / archive / rating / caption / location / tags / capture time",
        "",
        "json:is_favorite:boolean, is_archived:boolean, rating:integer, caption:string, latitude:number, longitude:number, clear_location:boolean, tags:string[], taken_at:string",
        'j',
    ),
    op(
        "DELETE",
        "/assets/{asset_id}",
        "assets",
        "Move to Shared Trash",
        "scope:string, reason:string",
        "",
        'j',
    ),
    op(
        "GET",
        "/assets/{asset_id}/original",
        "assets",
        "Original bytes (Range supported; 403 via a share link without downloads)",
        "share:string",
        "",
        'b',
    ),
    op(
        "GET",
        "/assets/{asset_id}/stream",
        "assets",
        "Stream (video web proxy unless original=1)",
        "original:boolean, transcode:boolean, share:string",
        "",
        'b',
    ),
    op(
        "GET",
        "/assets/{asset_id}/thumb",
        "assets",
        "Thumbnail (cached)",
        "size:integer, force:boolean, share:string",
        "",
        'b',
    ),
    op(
        "POST",
        "/assets/{asset_id}/darkroom/preview",
        "darkroom",
        "Single-stage darkroom preview render",
        "",
        "json:params:object, max_edge:integer, format:string",
        'b',
    ),
    op(
        "POST",
        "/assets/{asset_id}/trash",
        "assets",
        "Trash (stack or layer)",
        "",
        ASSET_SCOPE,
        'j',
    ),
    op(
        "POST",
        "/assets/{asset_id}/restore",
        "assets",
        "Restore from trash",
        "",
        ASSET_SCOPE,
        'j',
    ),
    op(
        "DELETE",
        "/assets/{asset_id}/purge",
        "assets",
        "Permanently delete a trashed asset",
        "",
        "",
        'j',
    ),
    op(
        "GET",
        "/assets/{asset_id}/recipes",
        "assets",
        "List darkroom recipes",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/assets/{asset_id}/recipes",
        "darkroom",
        "Save a darkroom recipe",
        "",
        "json:name!:string, nodes:array, stages:array, grain_seed:integer, is_active:boolean",
        'j',
    ),
    op(
        "GET",
        "/assets/{asset_id}/detections",
        "people",
        "Faces / pets detected on an asset",
        "",
        "",
        'j',
    ),
    op(
        "GET",
        "/assets/{asset_id}/albums",
        "albums",
        "Albums containing this photo (any layer of its stack)",
        "",
        "",
        'j',
    ),
    op(
        "GET",
        "/stacks/{stack_id}",
        "assets",
        "Stack detail (RAW + edits + virtual copies)",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/stacks/{stack_id}/pin",
        "assets",
        "Pin the stack cover layer",
        "",
        "json:asset_id!:string",
        'j',
    ),
    op(
        "POST",
        "/stacks/{stack_id}/virtual-copy",
        "darkroom",
        "Create a virtual copy",
        "",
        "json:source_asset_id:string, name:string, stages:array, grain_seed:integer",
        'j',
    ),
    op(
        "POST",
        "/trash/restore",
        "trash",
        "Restore many",
        "",
        "json:asset_ids:string[], stack_ids:string[], scope:string",
        'j',
    ),
    op(
        "POST",
        "/trash/purge",
        "trash",
        "Purge many (or empty the trash)",
        "",
        "json:asset_ids:string[], stack_ids:string[], vault_id:string",
        'j',
    ),
    op(
        "DELETE",
        "/trash/{asset_id}",
        "trash",
        "Purge one",
        "",
        "",
        'j',
    ),
    // darkroom
    op(
        "GET",
        "/darkroom/manifest",
        "darkroom",
        "GPU node manifest (stages, film stocks, papers)",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/darkroom/pipeline",
        "darkroom",
        "Render a multi-stage pipeline (preview / export)",
        "",
        "json:asset_id!:string, stages:array, mode:string, max_dim:integer, crop_x:number, crop_y:number, crop_size:integer, grain_seed:integer, quality:string, use_exact_asset:boolean, format:string",
        'b',
    ),
    op(
        "POST",
        "/darkroom/bake-lut",
        "darkroom",
        "Bake stages into a .cube LUT",
        "",
        "json:stages!:array, format:string, size:integer",
        'b',
    ),
    op(
        "GET",
        "/darkroom/preset-luts/{stock}",
        "darkroom",
        "Preset film-stock LUT (WebGL preview)",
        "print_paper:string",
        "",
        'b',
    ),
    op(
        "POST",
        "/darkroom/contact-sheet",
        "darkroom",
        "Contact sheet (roll or stock_compare)",
        "",
        "json:mode:string, asset_id:string, asset_ids:string[], album_id:string, trip_folder:string, vault_id:string, stocks:array, stages:array, title:string, columns:integer",
        'b',
    ),
    op(
        "POST",
        "/darkroom/extract-xmp",
        "darkroom",
        "Recover a recipe from a Mora-exported JPEG",
        "",
        "multipart:file!:binary",
        'j',
    ),
    op("GET", "/luts", "darkroom", "List custom LUTs", "", "", 'j'),
    op(
        "POST",
        "/luts",
        "darkroom",
        "Upload a .cube LUT (multipart `file`)",
        "",
        "multipart:file!:binary",
        'j',
    ),
    op(
        "GET",
        "/luts/{name}",
        "darkroom",
        "Download a LUT",
        "",
        "",
        'b',
    ),
    op(
        "DELETE",
        "/luts/{name}",
        "darkroom",
        "Delete a LUT",
        "",
        "",
        'j',
    ),
    // people & pets
    op(
        "GET",
        "/detections/{detection_id}/crop",
        "people",
        "Face / pet avatar crop",
        "",
        "",
        'b',
    ),
    op(
        "PATCH",
        "/detections/{detection_id}",
        "people",
        "Reassign / exclude a detection",
        "",
        "json:entity_id:string, new_name:string, exclude_entity_id:string",
        'j',
    ),
    op(
        "GET",
        "/entities",
        "people",
        "People & pets clusters",
        "kind:string",
        "",
        'j',
    ),
    op(
        "PATCH",
        "/entities/{entity_id}",
        "people",
        "Rename or hide an entity",
        "",
        "json:name:string, hidden:boolean",
        'j',
    ),
    op(
        "GET",
        "/entities/{entity_id}/assets",
        "people",
        "Assets showing an entity",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/entities/{source_id}/merge/{target_id}",
        "people",
        "Merge two entities",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/entities/recluster",
        "people",
        "Re-cluster at a new threshold",
        "",
        "json:kind!:string, threshold:number",
        'j',
    ),
    op(
        "GET",
        "/entities/merge-suggestions",
        "people",
        "Likely duplicate entities",
        "kind:string, limit:integer",
        "",
        'j',
    ),
    // albums & sharing
    op(
        "PUT",
        "/albums/{album_id}/order",
        "albums",
        "Reorder album stacks",
        "",
        "json:asset_ids!:string[]",
        'j',
    ),
    op(
        "DELETE",
        "/albums/{album_id}/assets",
        "albums",
        "Remove stacks from an album",
        "",
        "json:asset_ids!:string[]",
        'j',
    ),
    op("GET", "/albums", "albums", "List albums", "", "", 'j'),
    op(
        "POST",
        "/albums",
        "albums",
        "Create an album",
        "",
        "json:title!:string, description:string, vault_id:string, asset_ids:string[], created_by_user_id:string",
        'j',
    ),
    op(
        "POST",
        "/albums/auto-from-folders",
        "albums",
        "Sync folder albums",
        "",
        "json:actor_user_id:string",
        'j',
    ),
    op(
        "GET",
        "/albums/{album_id}",
        "albums",
        "Get an album",
        "",
        "",
        'j',
    ),
    op(
        "PATCH",
        "/albums/{album_id}",
        "albums",
        "Update title, description, cover (null clears) and sort order",
        "",
        "json:title:string, description:string, cover_asset_id:string, sort_order:string",
        'j',
    ),
    op(
        "DELETE",
        "/albums/{album_id}",
        "albums",
        "Delete an album",
        "",
        "",
        'j',
    ),
    op(
        "GET",
        "/albums/{album_id}/assets",
        "albums",
        "Album assets",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/albums/{album_id}/assets",
        "albums",
        "Add assets to an album",
        "",
        "json:asset_ids!:string[]",
        'j',
    ),
    op(
        "POST",
        "/albums/{album_id}/assets/remove",
        "albums",
        "Remove photos (whole stacks) from an album",
        "",
        "json:asset_ids!:string[]",
        'j',
    ),
    op(
        "DELETE",
        "/albums/{album_id}/assets/{asset_id}",
        "albums",
        "Remove a photo (whole stack) from an album",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/download/zip",
        "albums",
        "Download photos and/or an album as a stored ZIP (streamed)",
        "",
        "json:asset_ids:string[], album_id:string, filename:string",
        'b',
    ),
    op(
        "GET",
        "/share/{token}/download.zip",
        "sharing",
        "Download a share link as ZIP (no auth; 403 when downloads are disabled)",
        "",
        "",
        'b',
    ),
    op(
        "GET",
        "/share-links",
        "sharing",
        "List share links",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/share-links",
        "sharing",
        "Create a share link (album or asset)",
        "",
        "json:title!:string, album_id:string, asset_id:string, allow_download:boolean, expires_in_days:integer",
        'j',
    ),
    op(
        "DELETE",
        "/share-links/{id}",
        "sharing",
        "Revoke a share link",
        "",
        "",
        'j',
    ),
    op(
        "GET",
        "/public/share/{token}",
        "sharing",
        "Resolve a public share (no auth)",
        "",
        "",
        'j',
    ),
    // vision & background pipelines
    op(
        "POST",
        "/vision/index",
        "vision",
        "Start / resume concurrent Vision indexing",
        "force:boolean, concurrency:integer",
        "json:force:boolean, concurrency:integer",
        'j',
    ),
    op(
        "GET",
        "/vision/status",
        "vision",
        "Vision indexer status",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/vision/pause",
        "vision",
        "Pause Vision indexing",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/vision/resume",
        "vision",
        "Resume Vision indexing",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/vision/prioritize",
        "vision",
        "Index a trip / album / selection first",
        "",
        "json:trip_folder:string, album_id:string, asset_ids:string[]",
        'j',
    ),
    op(
        "POST",
        "/prewarm/thumbs",
        "prewarm",
        "Prewarm stack-cover thumbnails (newest first)",
        "",
        "json:vault_id:string, size:integer, concurrency:integer, force:boolean",
        'j',
    ),
    op(
        "POST",
        "/prewarm/videos",
        "prewarm",
        "Prewarm video web proxies (smallest first)",
        "",
        "json:vault_id:string, concurrency:integer, force:boolean",
        'j',
    ),
    op(
        "GET",
        "/prewarm/status",
        "prewarm",
        "Prewarm pipelines status",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/prewarm/pause",
        "prewarm",
        "Pause both prewarm pipelines",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/prewarm/resume",
        "prewarm",
        "Resume both prewarm pipelines",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/prewarm/cancel",
        "prewarm",
        "Cancel both prewarm pipelines",
        "",
        "",
        'j',
    ),
    // AI
    op(
        "POST",
        "/agent/curate",
        "ai",
        "Heuristic curation pass into the Review Inbox",
        "",
        "",
        'j',
    ),
    op(
        "GET",
        "/ai/config",
        "ai",
        "BYOK model configuration",
        "",
        "",
        'j',
    ),
    op(
        "PUT",
        "/ai/config",
        "ai",
        "Set BYOK provider / model / key",
        "",
        "json:provider!:string, base_url:string, api_key:string, model!:string",
        'j',
    ),
    op(
        "POST",
        "/ai/curate/estimate",
        "ai",
        "Estimate a VLM curation run",
        "",
        CURATE,
        'j',
    ),
    op(
        "POST",
        "/ai/curate",
        "ai",
        "Run the VLM 2x2 curator",
        "",
        CURATE,
        'j',
    ),
    op(
        "POST",
        "/ai/assistant",
        "ai",
        "Agentic assistant (Server-Sent Events)",
        "",
        "json:message!:string, vault_id:string, selected_asset_ids:string[], trip_folder:string, history:array",
        's',
    ),
    op(
        "GET",
        "/ai/prompts",
        "ai",
        "Starter prompts",
        "vault_id:string, lang:string",
        "",
        'j',
    ),
    op(
        "GET",
        "/ai/tools",
        "ai",
        "Assistant / MCP tool definitions",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/ai/tools/{name}",
        "ai",
        "Call one tool directly",
        "",
        "json:args:object, vault_id:string, selected_asset_ids:string[], trip_folder:string",
        'j',
    ),
    op(
        "GET",
        "/reviews",
        "ai",
        "Review Inbox proposals",
        "status:string",
        "",
        'j',
    ),
    op(
        "POST",
        "/reviews",
        "ai",
        "Submit a proposal (plugins)",
        "",
        "json:vault_id!:string, kind!:string, target_asset_ids!:string[], payload:object, rationale!:string, confidence:number, created_by_plugin_id!:string",
        'j',
    ),
    op(
        "POST",
        "/reviews/{proposal_id}/resolve",
        "ai",
        "Approve or reject a proposal",
        "",
        "json:approve!:boolean",
        'j',
    ),
    // compute, plugins, jobs, webhooks
    op(
        "GET",
        "/compute/nodes",
        "compute",
        "GPU compute nodes with live health",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/compute/nodes",
        "compute",
        "Add a GPU compute node",
        "",
        "json:name!:string, endpoint_url!:string, priority:integer",
        'j',
    ),
    op(
        "DELETE",
        "/compute/nodes/{node_id}",
        "compute",
        "Remove a compute node",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/compute/prewarm/{vault_id}",
        "compute",
        "Synchronous thumbnail prewarm of one vault (legacy)",
        "size:integer, force:boolean",
        "",
        'j',
    ),
    op("GET", "/plugins", "plugins", "List plugins", "", "", 'j'),
    op(
        "POST",
        "/plugins/register",
        "plugins",
        "Register a plugin manifest (workers)",
        "",
        "json:id!:string, name!:string, version!:string, protocol_version!:string, license!:string, author!:string, capabilities!:string[], execution_modes:string[], endpoint_url:string",
        'j',
    ),
    op(
        "GET",
        "/plugins/{plugin_id}",
        "plugins",
        "Get a plugin",
        "",
        "",
        'j',
    ),
    op(
        "PATCH",
        "/plugins/{plugin_id}",
        "plugins",
        "Enable / disable / configure a plugin",
        "",
        "json:enabled:boolean, config_json:object",
        'j',
    ),
    op(
        "GET",
        "/jobs",
        "jobs",
        "Recent jobs",
        "limit:integer",
        "",
        'j',
    ),
    op(
        "POST",
        "/jobs",
        "jobs",
        "Enqueue a job",
        "",
        "json:capability!:string, target_plugin_id:string, asset_id:string, payload:object, priority:integer, max_attempts:integer",
        'j',
    ),
    op(
        "POST",
        "/jobs/claim",
        "jobs",
        "Claim jobs (workers)",
        "",
        "json:plugin_id!:string, worker_id!:string, capabilities!:string[], max_jobs:integer, lease_seconds:integer",
        'j',
    ),
    op(
        "POST",
        "/jobs/{job_id}/heartbeat",
        "jobs",
        "Extend a job lease",
        "",
        "json:worker_id!:string, lease_seconds:integer",
        'j',
    ),
    op(
        "POST",
        "/jobs/{job_id}/complete",
        "jobs",
        "Complete a job",
        "",
        "json:worker_id!:string, result:object",
        'j',
    ),
    op(
        "POST",
        "/jobs/{job_id}/fail",
        "jobs",
        "Fail a job",
        "",
        "json:worker_id!:string, error!:string, retryable:boolean",
        'j',
    ),
    op("GET", "/webhooks", "webhooks", "List webhooks", "", "", 'j'),
    op(
        "POST",
        "/webhooks",
        "webhooks",
        "Create a webhook",
        "",
        "json:name!:string, url!:string, secret:string, events:string[]",
        'j',
    ),
    op(
        "DELETE",
        "/webhooks/{id}",
        "webhooks",
        "Delete a webhook",
        "",
        "",
        'j',
    ),
    // cloud, link, backup
    op(
        "GET",
        "/cloud/status",
        "cloud",
        "Mora Cloud connection status",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/cloud/device/start",
        "cloud",
        "Start device pairing",
        "",
        "json:cloud_url:string",
        'j',
    ),
    op(
        "POST",
        "/cloud/device/poll",
        "cloud",
        "Poll device pairing",
        "",
        "json:cloud_url:string, device_code!:string",
        'j',
    ),
    op(
        "POST",
        "/cloud/connect-key",
        "cloud",
        "Connect with a Cloud API key",
        "",
        "json:cloud_url:string, api_key!:string",
        'j',
    ),
    op(
        "DELETE",
        "/cloud/disconnect",
        "cloud",
        "Disconnect Mora Cloud",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/cloud/vault/provision",
        "cloud",
        "Provision a Mora Vault bucket",
        "",
        "",
        'j',
    ),
    op(
        "PATCH",
        "/cloud/settings",
        "cloud",
        "Cloud compute fallback",
        "",
        "json:compute_fallback_enabled!:boolean",
        'j',
    ),
    op(
        "GET",
        "/cloud/link/status",
        "link",
        "Mora Link relay status",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/cloud/link/connect",
        "link",
        "Connect Mora Link",
        "",
        "json:slug!:string, relay_url:string, api_key:string",
        'j',
    ),
    op(
        "POST",
        "/cloud/link/disconnect",
        "link",
        "Disconnect Mora Link",
        "",
        "",
        'j',
    ),
    op(
        "GET",
        "/vault-backup/config",
        "backup",
        "Backup target configuration",
        "",
        "",
        'j',
    ),
    op(
        "PUT",
        "/vault-backup/config",
        "backup",
        "Set the S3 backup target",
        "",
        "json:endpoint_url!:string, region:string, bucket!:string, access_key_id!:string, secret_access_key:string, storage_class:string, prefix:string",
        'j',
    ),
    op(
        "POST",
        "/vault-backup/init-key",
        "backup",
        "Create / import the Vault key (Recovery Kit)",
        "",
        "json:import_key:string",
        'j',
    ),
    op(
        "POST",
        "/vault-backup/sync",
        "backup",
        "Run an encrypted backup sync",
        "",
        "",
        'j',
    ),
    op(
        "GET",
        "/vault-backup/status",
        "backup",
        "Backup status",
        "",
        "",
        'j',
    ),
    op(
        "POST",
        "/vault-backup/drill",
        "backup",
        "Restore drill (verify random files)",
        "",
        "",
        'j',
    ),
];

pub const CLI_GROUPS: &[&str] = &[
    "login",
    "token",
    "health",
    "stats",
    "capabilities",
    "openapi",
    "vault",
    "asset",
    "album",
    "albums",
    "places",
    "memories",
    "duplicates",
    "search",
    "vision",
    "prewarm",
    "darkroom",
    "ai",
    "share",
    "backup",
    "link",
    "plugin",
    "nodes",
    "audit",
    "api",
    "serve",
    "demo-prepare",
    "vault-restore",
    "mcp",
];

pub fn endpoints_count() -> usize {
    OPS.len()
}

fn field_schema(ty: &str) -> Value {
    match ty {
        "string[]" => json!({ "type": "array", "items": { "type": "string" } }),
        "binary" => json!({ "type": "string", "format": "binary" }),
        "array" => json!({ "type": "array", "items": {} }),
        t => json!({ "type": t }),
    }
}

/// `"a!:string, b:integer"` -> `[(name, required, schema)]`.
fn fields(dsl: &str) -> Vec<(&str, bool, Value)> {
    dsl.split(',')
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .filter_map(|f| f.split_once(':'))
        .map(|(n, t)| {
            let req = n.ends_with('!');
            (n.trim_end_matches('!'), req, field_schema(t.trim()))
        })
        .collect()
}

fn object_schema(dsl: &str) -> Value {
    let mut props = Map::new();
    let mut required = vec![];
    for (n, req, schema) in fields(dsl) {
        if req {
            required.push(n);
        }
        props.insert(n.to_string(), schema);
    }
    let mut s = json!({ "type": "object", "properties": props });
    if !required.is_empty() {
        s["required"] = json!(required);
    }
    s
}

fn operation(o: &Op) -> Value {
    let mut params: Vec<Value> = o
        .path
        .split('/')
        .filter_map(|seg| seg.strip_prefix('{')?.strip_suffix('}'))
        .map(|name| json!({ "name": name, "in": "path", "required": true, "schema": { "type": "string" } }))
        .collect();
    params.extend(fields(o.query).into_iter().map(
        |(n, req, schema)| json!({ "name": n, "in": "query", "required": req, "schema": schema }),
    ));
    let content = match o.resp {
        'b' => {
            json!({ "application/octet-stream": { "schema": { "type": "string", "format": "binary" } } })
        }
        'h' => json!({ "text/html": { "schema": { "type": "string" } } }),
        's' => json!({ "text/event-stream": { "schema": { "type": "string" } } }),
        _ => json!({ "application/json": { "schema": {} } }),
    };
    let id = format!(
        "{}{}",
        o.method.to_lowercase(),
        o.path
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|s| !s.is_empty())
            .map(|s| {
                let mut c = s.chars();
                c.next()
                    .map(|f| f.to_uppercase().chain(c).collect::<String>())
                    .unwrap_or_default()
            })
            .collect::<String>()
    );
    let mut v = json!({
        "operationId": id,
        "tags": [o.tag],
        "summary": o.summary,
        "parameters": params,
        "responses": {
            "200": { "description": "OK", "content": content },
            "401": { "$ref": "#/components/responses/Error" },
            "403": { "$ref": "#/components/responses/Error" },
        },
    });
    if let Some((kind, dsl)) = o.body.split_once(':') {
        let mime = if kind == "multipart" {
            "multipart/form-data"
        } else {
            "application/json"
        };
        let required = fields(dsl).iter().any(|f| f.1);
        v["requestBody"] = json!({
            "required": required,
            "content": { mime: { "schema": object_schema(dsl) } },
        });
    }
    let method = Method::from_bytes(o.method.as_bytes()).unwrap_or(Method::GET);
    if crate::auth::is_public(&method, &format!("/api/v1{}", o.path)) {
        v["security"] = json!([]);
    }
    v
}

pub fn build_spec() -> Value {
    let mut paths = Map::new();
    for o in OPS {
        let entry = paths.entry(o.path.to_string()).or_insert_with(|| json!({}));
        entry[o.method.to_lowercase()] = operation(o);
    }
    let mut tags: Vec<&str> = OPS.iter().map(|o| o.tag).collect();
    tags.dedup();
    let mut seen = std::collections::HashSet::new();
    tags.retain(|t| seen.insert(*t));
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "Mora Photos API",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "Family-first photo library. Authenticate with a Personal Access Token \
                (`Authorization: Bearer mora_pat_…` or `X-API-Key`) or the `mora_session` cookie. \
                Token scopes: read, write, darkroom, ai, admin.",
            "license": { "name": "AGPL-3.0-only" },
        },
        "servers": [{ "url": "/api/v1" }],
        "tags": tags.iter().map(|t| json!({ "name": t })).collect::<Vec<_>>(),
        "security": [{ "bearerAuth": [] }, { "apiKeyAuth": [] }, { "cookieAuth": [] }],
        "paths": paths,
        "components": {
            "securitySchemes": {
                "bearerAuth": { "type": "http", "scheme": "bearer", "bearerFormat": "mora_pat_<40 hex>" },
                "apiKeyAuth": { "type": "apiKey", "in": "header", "name": "X-API-Key" },
                "cookieAuth": { "type": "apiKey", "in": "cookie", "name": crate::auth::SESSION_COOKIE },
            },
            "responses": {
                "Error": {
                    "description": "Error",
                    "content": { "application/json": { "schema": {
                        "type": "object", "properties": { "error": { "type": "string" } }
                    } } },
                },
            },
        },
    })
}

pub async fn spec() -> Json<Value> {
    Json(build_spec())
}

pub async fn docs() -> Response {
    ([(header::CACHE_CONTROL, "no-cache")], Html(DOCS_HTML)).into_response()
}

pub async fn capabilities(State(state): State<AppState>) -> Json<Value> {
    let mode = if state.read_only_demo {
        "read_only_demo"
    } else if state.auth_disabled {
        "auth_disabled"
    } else {
        "household"
    };
    Json(json!({
        "name": "mora",
        "version": env!("CARGO_PKG_VERSION"),
        "mode": mode,
        "auth_methods": ["cookie", "bearer", "api_key"],
        "token_scopes": mora_core::API_TOKEN_SCOPES,
        "endpoints_count": endpoints_count(),
        "cli_groups": CLI_GROUPS,
        "openapi_url": "/api/v1/openapi.json",
        "docs_url": "/api/v1/docs",
    }))
}

/// `(files, bytes)` under `dir`, recursively; `.meta.json` / temp files excluded.
fn dir_usage(dir: &Path) -> Value {
    let (mut files, mut bytes) = (0u64, 0u64);
    for e in walkdir::WalkDir::new(dir).into_iter().flatten() {
        let name = e.file_name().to_string_lossy();
        if e.file_type().is_file() && !name.ends_with(".meta.json") && !name.ends_with(".tmp") {
            files += 1;
            bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    json!({ "files": files, "bytes": bytes })
}

pub async fn stats(State(state): State<AppState>) -> ApiResult<Value> {
    let db = state.db.clone();
    let cache = state.cache_dir.clone();
    let (lib, cache) = tokio::task::spawn_blocking(move || {
        let lib = db.library_counts();
        let cache = json!({
            "thumbs": dir_usage(&cache.join("thumbs")),
            "videos": dir_usage(&cache.join("videos")),
            "darkroom": dir_usage(&cache.join("darkroom")),
        });
        (lib, cache)
    })
    .await
    .map_err(|e| mora_core::MoraError::BadRequest(e.to_string()))?;
    let lib = lib?;
    let nodes = state.db.list_compute_nodes()?;
    let unindexed = lib.vision_targets - lib.vision_indexed;
    let percent = if lib.vision_targets > 0 {
        (lib.vision_indexed as f64 * 1000.0 / lib.vision_targets as f64).round() / 10.0
    } else {
        100.0
    };
    Ok(Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "library": {
            "files": lib.files,
            "stacks": lib.stacks,
            "albums": lib.albums,
            "trashed": lib.trashed,
            "videos": lib.videos,
            "raws": lib.raws,
            "edits": lib.edits,
            "virtual_copies": lib.virtual_copies,
        },
        "vision": {
            "indexed": lib.vision_indexed,
            "unindexed": unindexed,
            "total": lib.vision_targets,
            "percent": percent,
        },
        "cache": cache,
        "compute": {
            "nodes": nodes.len(),
            "enabled": nodes.iter().filter(|n| n.enabled).count(),
            "list": nodes,
        },
        "pipelines": {
            "vision": state.indexer.status(),
            "prewarm": state.prewarm.status(),
            "interactive_requests": state.interactive.load(std::sync::atomic::Ordering::Relaxed),
        },
    })))
}

const DOCS_HTML: &str = include_str!("docs.html");

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `.route("…")` in lib.rs is documented, and nothing undocumented sneaks in.
    #[test]
    fn spec_covers_every_registered_route() {
        let src = include_str!("lib.rs");
        let spec = build_spec();
        let paths = spec["paths"].as_object().unwrap();
        let mut registered = std::collections::HashSet::new();
        for chunk in src.split(".route(").skip(1) {
            let path = chunk.trim_start().trim_start_matches('"');
            let path = &path[..path.find('"').unwrap()];
            registered.insert(path.to_string());
            assert!(
                paths.contains_key(path),
                "route {path} missing from OpenAPI"
            );
            // Every method handler on the route is documented too.
            let end = [chunk.find(".route("), chunk.find(';')]
                .into_iter()
                .flatten()
                .min()
                .unwrap_or(chunk.len());
            let handlers = &chunk[..end];
            for m in ["get", "post", "put", "patch", "delete"] {
                if handlers.contains(&format!("{m}(")) {
                    assert!(
                        paths[path].get(m).is_some(),
                        "{} {path} missing from OpenAPI",
                        m.to_uppercase()
                    );
                }
            }
        }
        for p in paths.keys() {
            assert!(registered.contains(p), "documented {p} is not registered");
        }
        assert_eq!(spec["openapi"], "3.1.0");
        for s in ["bearerAuth", "apiKeyAuth", "cookieAuth"] {
            assert!(spec["components"]["securitySchemes"].get(s).is_some());
        }
    }
}
