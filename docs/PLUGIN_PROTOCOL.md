# Mora Plugin Protocol v1

Mora is designed as a **thin, fast Rust + SQLite Core** surrounded by a **rich, language-agnostic Plugin Ecosystem**. Plugins run **out-of-process** (on the same NAS, on a LAN GPU workstation, in Docker, or in the cloud) and communicate with Mora Core over standard HTTP/JSON + binary artifact streams.

This decoupling gives Mora four major advantages:
1. **Crash & Dependency Isolation**: Python ML stacks, CUDA/TensorRT runtimes, or RAW libraries never bloat or crash the Rust core.
2. **Heterogeneous Hardware Placement**: Run Mora Core on a low-power NAS while running `spektrafilm` and Vision plugins on a home RTX GPU or Apple Silicon Mac — **with zero inbound firewall ports needed on the worker** (Pull Queue model).
3. **License Cleanliness**: GPL-3.0 libraries like `spektrafilm` run cleanly out-of-process alongside AGPL-3.0 Core, while community or studio authors can also build custom plugins in any language under their own chosen license.
4. **Zero-Frontend-Recompile UI**: Plugins declare typed parameter schemas (`ui_schema`) in their manifest so Mora's Web UI renders sliders, presets, and action buttons dynamically.

---

## 1. Eight Official Extension Points (Capabilities)

A single plugin may declare one or more capabilities in its `manifest.json`:

| Capability ID | Role | Typical Inputs | Typical Outputs | Example Plugins |
| :--- | :--- | :--- | :--- | :--- |
| `darkroom.pipeline` | Non-destructive image / RAW rendering & film simulation | Source image/RAW URL + Recipe `params` + target size (`preview` / `full`) | Rendered image bytes (WebP/JPEG/TIFF/PNG) + color profile metadata | `mora-plugin-spektrafilm`, darktable/RawTherapee bridge, EXIF frame border |
| `vision.analyzer` | Visual indexing & perceptual extraction | Proxy image / video keyframes | Embeddings (`sqlite-vec`), face/pet boxes & vectors, OCR text, blur/aesthetic scores | `mora-plugin-vision` (SigLIP 2, InsightFace, Pet Re-ID, PP-OCRv5) |
| `agent.workflow` | Multi-photo reasoning, VLM curation, coding-agent workflows | Batch of asset proxies + EXIF/metadata + user prompt/trigger | **Review Proposals** (captions, tags, albums, burst picks, recipe suggestions, trash suggestions) | `mora-plugin-vlm-curator`, Claude/Codex agent bridge |
| `metadata.enricher` | Sidecar & external metadata enrichment | Asset EXIF/GPS/timestamp | Normalized tags, reverse-geocoded place names, lens/camera profiles, weather | `mora-plugin-geo-offline`, XMP sidecar sync |
| `ingest.importer` | Import & migrate external photo libraries | External directory / API token / takeout archive | Normalized assets, album trees, timestamps, edit sidecars | Lightroom migrator, Immich migrator, Google Takeout |
| `storage.backup` | Off-site encrypted cold backup & archival | Asset blobs + SQLite snapshots | Remote object manifest, checksums, restore status | S3 / AWS Glacier Deep Archive / R2 / `Mora Vault` |
| `network.relay` | Outbound remote access tunnel | Local Core port + relay credentials | Public HTTPS endpoint & health status | `Mora Link`, Tailscale / WireGuard adapter |
| `ui.slot` | Declarative controls or sandboxed custom panels | Current selection (`asset_ids`, `vault_id`, `recipe`) | Rendered controls (via `ui_schema`) or sandboxed iframe/panel | Darkroom inspector, VLM batch review launcher |

---

## 2. Plugin Manifest (`plugin.json`)

Every plugin identifies itself with a JSON manifest registered at `POST /api/v1/plugins/register`:

```json
{
  "id": "org.moraphotos.spektrafilm",
  "name": "SpektraFilm Optical Darkroom",
  "version": "0.1.0",
  "protocol_version": "1.0",
  "license": "GPL-3.0",
  "author": "Mora Community (powered by andreavolpato/spektrafilm)",
  "homepage": "https://github.com/moraphotos/mora/tree/main/plugins/spektrafilm",
  "capabilities": ["darkroom.pipeline"],
  "execution_modes": ["pull_queue", "direct_rpc"],
  "endpoint_url": "http://192.168.31.25:8120",
  "scopes": [
    "assets:read_proxy",
    "assets:read_original",
    "derivatives:write"
  ],
  "ui_schema": {
    "slot": "darkroom.inspector",
    "controls": [
      {
        "key": "film_stock",
        "type": "select",
        "label": "Film Negative Stock",
        "default": "kodak_portra_400",
        "options": [
          { "value": "kodak_portra_400", "label": "Kodak Portra 400" },
          { "value": "kodak_gold_200", "label": "Kodak Gold 200" },
          { "value": "fuji_pro_400h", "label": "Fujifilm Pro 400H" },
          { "value": "cinestill_800t", "label": "CineStill 800T" },
          { "value": "ilford_hp5_plus", "label": "Ilford HP5 Plus 400" }
        ]
      },
      {
        "key": "exposure_ev",
        "type": "slider",
        "label": "Exposure (EV)",
        "min": -3.0,
        "max": 3.0,
        "step": 0.05,
        "default": 0.0
      },
      {
        "key": "halation_strength",
        "type": "slider",
        "label": "Halation",
        "min": 0.0,
        "max": 1.0,
        "step": 0.05,
        "default": 0.2
      },
      {
        "key": "grain_scale",
        "type": "slider",
        "label": "Silver Halide Grain",
        "min": 0.0,
        "max": 2.0,
        "step": 0.1,
        "default": 1.0
      },
      {
        "key": "print_paper",
        "type": "select",
        "label": "Print Paper",
        "default": "kodak_endura_premier",
        "options": [
          { "value": "kodak_endura_premier", "label": "Kodak Endura Premier" },
          { "value": "fuji_crystal_archive", "label": "Fuji Crystal Archive" },
          { "value": "none_scan", "label": "Direct Negative Scan" }
        ]
      }
    ]
  }
}
```

### Supported `ui_schema` Control Types
- `slider` (`min`, `max`, `step`, `default`, `unit`)
- `select` (`options: [{ value, label }]`, `default`)
- `toggle` (`default`)
- `text` / `prompt` (`placeholder`, `multiline`)
- `color` (`default`)
- `action` (`label`, `job_kind`, `confirm`) — renders a 1-click batch button (e.g., `"Analyze Selected Photos with VLM"`).

---

## 3. Two Execution Modes

### A. Pull Queue Mode (Default — Batch, AI, NAT/GPU-Friendly)

Workers initiate outbound connections to Mora Core, so GPU boxes behind home NATs or cloud autoscalers never need inbound ports exposed:

1. **Register / Heartbeat**: `POST /api/v1/plugins/register`
2. **Claim Job**:
   ```http
   POST /api/v1/jobs/claim
   {
     "plugin_id": "org.moraphotos.spektrafilm",
     "worker_id": "lucaspc-3080ti",
     "capabilities": ["darkroom.pipeline"],
     "max_jobs": 2,
     "lease_seconds": 120
   }
   ```
3. **Renew Lease (Long Jobs)**: `POST /api/v1/jobs/{job_id}/heartbeat`
4. **Complete or Fail**:
   - `POST /api/v1/jobs/{job_id}/complete` with structured JSON `result` (plus optional uploaded derivative artifact IDs or Review Proposals).
   - `POST /api/v1/jobs/{job_id}/fail` with `{ "error": "...", "retryable": true }`.

Expired leases are automatically reclaimed by Mora Core and retried up to `max_attempts` with exponential backoff.

### B. Direct RPC Fast-Lane (Interactive Darkroom Previews)

When a user drags an exposure or halation slider in the Web UI, waiting on a polling loop feels sluggish. Plugins declaring `"direct_rpc"` + an `endpoint_url` expose:

```http
POST {endpoint_url}/v1/darkroom/preview
Content-Type: application/json
{
  "asset_id": "ast_01J...",
  "source_url": "http://192.168.31.10:8080/api/v1/artifacts/proxy/ast_01J...?sig=...",
  "params": { "film_stock": "kodak_portra_400", "exposure_ev": 0.35 },
  "max_edge": 1440,
  "format": "webp"
}
```

Mora Core caches responses by `sha256(asset_hash + plugin_id + plugin_version + canonical_json(params) + max_edge)` so revisiting a recipe is instantaneous.

---

## 4. Permission Scopes & Safety Model

Every plugin receives a scoped bearer token (`mora_plg_...`) strictly limited to the scopes approved by the server admin:

| Scope | Grants |
| :--- | :--- |
| `assets:read_proxy` | Download display-resolution proxies & metadata |
| `assets:read_original` | Download full-resolution RAW/original files (needed for `darkroom.pipeline` & `storage.backup`) |
| `derivatives:write` | Upload rendered film outputs, thumbnails, or transcoded previews |
| `embeddings:write` | Write vector embeddings, face/pet detections, and OCR text |
| `proposals:create` | Submit items to the **Human Review Inbox** (captions, tags, albums, burst picks, trash suggestions) |
| `vaults:read` | List accessible vaults and album trees |

> **Hard Safety Invariant**: There is **no** `assets:hard_delete` plugin scope. Plugins and external AI agents can propose trash candidates via `proposals:create`, which require explicit human approval in the Review Inbox.

---

## 5. Event Webhooks & Coding Agent Integration

Admins can register signed webhooks (`POST /api/v1/webhooks`) to connect n8n, custom Python scripts, or local coding agents:
- `asset.ingested` — fired after EXIF extraction & thumbnail generation
- `batch.import_completed` — ideal trigger for VLM batch curation ("look through the 200 photos I just imported from Japan")
- `recipe.applied` — fired when a user saves a darkroom look
- `review.proposal_created` / `review.proposal_resolved`
- `vault.asset_trashed` / `vault.asset_restored`

Every webhook request includes `X-Mora-Signature: sha256=<hmac>` and an idempotency key `X-Mora-Delivery-Id`.
