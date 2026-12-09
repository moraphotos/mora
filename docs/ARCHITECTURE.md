# Mora Architecture

> **Status**: v0.1 Foundation Specification  
> **Scope**: Core Server + Web/PWA + Plugin Ecosystem (Mobile apps intentionally deferred until Web + Plugin Core mature).

---

## 1. Core Architectural Tenets

1. **Zero-Drama Self-Hosting**: One compiled Rust binary + one SQLite database file + your existing NAS folders. No mandatory PostgreSQL, Redis, or message broker cluster just to run a home library.
2. **True Household Co-Ownership**: Assets belong to **Vaults**, not single user IDs. Shared family vaults support multiple equal co-admins who can organize, edit recipes, and soft-delete into a shared Trash directly from their own login.
3. **Filesystem-First & Non-Destructive**: Original RAW/HEIC/JPG/video files stay untouched in human-readable folder trees (read-write managed or read-only external). Every darkroom edit — including spectral optical film rendering — is a reversible JSON Recipe DAG.
4. **Plugin-First Extensibility**: Heavy compute (optical film simulation, GPU vision, VLM batch analysis, cloud relays, E2EE cold backup, importers) lives **out-of-process** behind the language-agnostic **Mora Plugin Protocol v1**.
5. **Agentic-Native with Human Guardrails**: Coding agents and VLM pipelines are first-class citizens via Pull Queue + Webhooks + MCP, mediated by a **Human Review Inbox** so autonomous tools never silently destroy family memories.
6. **Pure Open Core, Infrastructure Commercialization**: Core software is **AGPL-3.0** with zero paywalled local features. Optional cloud infrastructure (global outbound relay, E2EE off-site cold backup, hosted GPU compute credits) plugs into the exact same open interfaces as local self-hosted equivalents.

---

## 2. System Topology

```mermaid
flowchart TB
    subgraph Clients["Clients (Web / PWA / CLI / Agents)"]
        Web["React + TS Web/PWA"]
        CLI["mora CLI"]
        MCP["External Coding Agents<br/>(Claude / Cursor / Codex via MCP)"]
    end

    subgraph Core["Mora Core (Single Rust Binary · AGPL-3.0)"]
        API["Axum HTTP/SSE API<br/>Auth · Vaults · Assets · Recipes · Review Inbox"]
        RBAC["Vault RBAC Engine<br/>owner / co_admin / editor / viewer"]
        Queue["Durable Pull Queue &<br/>Signed Webhook Dispatcher"]
        Reg["Plugin Registry &<br/>Declarative UI Schema Store"]
        DB[("SQLite (WAL)<br/>Metadata · FTS5 · sqlite-vec")]
        FS[("Filesystem / NAS<br/>Read-Write & Read-Only Vault Roots")]
    end

    subgraph Plugins["Decoupled Out-of-Process Plugins (LAN GPU / Local / Cloud)"]
        Spektra["mora-plugin-spektrafilm<br/>(GPL-3.0 · Optical Film Darkroom)"]
        Vision["mora-plugin-vision<br/>(RTX GPU · SigLIP2 / Face / Pet / OCR)"]
        VLM["mora-plugin-vlm-curator<br/>(BYOK LLM or Local VLM · Batch Curation)"]
        Backup["mora-plugin-vault-backup<br/>(S3 / Glacier / R2 / E2EE Vault)"]
        Relay["mora-plugin-link<br/>(Outbound Tunnel Relay)"]
    end

    Web --> API
    CLI --> API
    MCP --> API
    API --> RBAC
    API --> Queue
    API --> Reg
    API --> DB
    API --> FS

    Spektra <-->|"HTTP + Pull Queue"| Queue
    Vision <-->|"HTTP + Pull Queue"| Queue
    VLM <-->|"HTTP + Pull Queue + Proposals"| Queue
    Backup <-->|"Artifact Stream"| API
    Relay <-->|"Outbound Tunnel"| API
```

---

## 3. Data & Permission Model (Solving Family Co-Ownership)

### Vault-Centric Ownership

Instead of attaching every photo to a single `owner_user_id`, every asset belongs to a **`vault`**:

| Vault Kind | Purpose | Default Visibility |
| :--- | :--- | :--- |
| `personal` | Each user's private camera roll & working library | Private to owner; never auto-shared |
| `shared` | Household archive (e.g. "Family Archive", "Trips") | Visible to all vault members; appears in each member's unified timeline if opted in |

### Role-Based Access Control (`vault_members`)

| Role | View & Download | Add Assets / Curate Albums / Edit Recipes | Move to Shared Trash & Restore | Purge Trash & Manage Members |
| :--- | :---: | :---: | :---: | :---: |
| `owner` | Yes | Yes | Yes | Yes |
| `co_admin` | Yes | Yes | **Yes** | Yes |
| `editor` | Yes | Yes | Own uploads only | No |
| `viewer` | Yes | No | No | No |

Key guarantees:
- **Shared Trash**: Deleting a photo in a `shared` vault moves it to `trashed_at = now()`, recording `trashed_by_user_id` and `trash_reason`. Both `owner` and `co_admin` can inspect, restore, or purge after the retention window (default 30 days).
- **Zero-Touch Filesystem Safety**: For `read_only` external NAS mounts, soft-delete hides the asset in Mora's Shared Trash without touching the disk; for `read_write` vaults, optional `.mora-trash/` filesystem quarantine happens only on explicit purge confirmation.

---

## 4. SQLite Storage Engine

Why single-file SQLite (WAL mode) over Postgres + Redis?
- **Backup & portability**: Backing up your entire library metadata, albums, recipes, review proposals, and embeddings is a single atomic `VACUUM INTO` / Litestream snapshot.
- **Speed**: Local NVMe/SSD SQLite serves sub-millisecond reads for 100k–1M+ photo timelines without network round-trips.
- **Unified indexing**:
  - **Relational tables**: `users`, `vaults`, `vault_members`, `assets`, `albums`, `album_assets`, `recipes`, `plugins`, `jobs`, `webhooks`, `review_proposals`, `audit_log`.
  - **FTS5**: Instant full-text search over captions, OCR text, filenames, camera/lens EXIF, locations, and agent notes.
  - **`sqlite-vec`**: In-process vector cosine search for SigLIP 2 / CLIP semantic image embeddings and face/pet cluster centroids.

---

## 5. Non-Destructive Darkroom & Recipe DAG

Every asset has an immutable original file plus zero or more **Edit Recipes** (default active recipe + named virtual copies, e.g. `"Portra 400 Print"`, `"HP5 B&W"`):

```json
{
  "asset_id": "ast_01J...",
  "recipe_id": "rcp_01J...",
  "name": "Kodak Portra 400 · Warm Print",
  "nodes": [
    {
      "id": "n1",
      "plugin_id": "org.moraphotos.spektrafilm",
      "plugin_version": "^0.1.0",
      "enabled": true,
      "params": {
        "film_stock": "kodak_portra_400",
        "print_paper": "kodak_endura_premier",
        "exposure_ev": 0.35,
        "halation_strength": 0.25,
        "grain_scale": 1.0,
        "enlarger_y": 5.0,
        "enlarger_m": 2.0
      }
    }
  ]
}
```

- **Fast Interactive Preview**: Web UI renders proxy frames (`<= 1600px`) via the plugin's fast-lane HTTP endpoint and caches `(asset_hash, recipe_hash)` derivatives on disk.
- **Full-Resolution Export / Batch Apply**: Submitted to the durable SQLite Pull Queue so a LAN GPU (e.g. RTX 3080 Ti) or cloud worker processes 500 RAWs overnight cleanly with progress reporting and retries.

---

## 6. Agentic Workflows & Human Review Inbox

Mora treats LLMs, VLMs, and coding agents as native power-users — **without letting them run amok**:

1. **Pull Queue (`jobs`)**: Any worker (local Python script, remote GPU daemon, CI job, or personal coding agent) claims typed jobs (`vision.embed`, `darkroom.render`, `agent.curate_batch`), heartbeats, and submits structured results.
2. **Event Webhooks (`webhooks`)**: HMAC-SHA256 signed HTTP callbacks emitted on `asset.ingested`, `batch.imported`, `recipe.updated`, `review.created`, `review.resolved`.
3. **Built-in MCP Server (`mora mcp`)**: Exposes structured tools (`search_photos`, `list_vaults`, `inspect_asset`, `enqueue_darkroom_recipe`, `create_review_proposal`) directly to Claude / Codex / Cursor.
4. **Human Review Inbox (`review_proposals`)**:
   - Proposals carry `{ kind, target_asset_ids, payload, rationale, confidence, created_by_plugin }`.
   - Supported proposal kinds: `add_tags`, `set_caption`, `create_album`, `apply_recipe`, `pick_best_in_burst`, `suggest_trash`.
   - Humans review proposals in bulk or one-by-one in the Web UI; approving executes atomically and writes an `audit_log` entry.

---

## 7. License Isolation & Commercialization Boundaries

| Layer | License | Boundary & Purpose |
| :--- | :--- | :--- |
| **Mora Core** (`mora-core`, `mora-server`, `mora-cli`, `web`) | **AGPL-3.0** | Zero paywalled local features; prevents closed-source commercial SaaS wrapping. |
| **Plugin SDK** (`plugins/sdk-python`, protocol spec) | **AGPL-3.0 / MIT-compatible wire spec** | Wire protocol (`Mora Plugin Protocol v1`) is open and language-agnostic; third parties may write open-source or commercial plugins under any license. |
| **Official `spektrafilm` Plugin** (`plugins/spektrafilm`) | **GPL-3.0** (+ CC BY-SA 4.0 film profiles) | Strictly out-of-process worker communicating over HTTP/Pull Queue; honors upstream `andreavolpato/spektrafilm` license and attribution cleanly with zero core linking. |
| **Optional Cloud Services** (Future L1–L4) | Service offerings | Supporter Keys (L1), `Mora Link` Outbound Relay + `Mora Vault` E2EE Backup (L2), `Mora Cloud Compute` GPU Credits (L3), Managed `Mora Cloud` (L4) — all plug into the exact same open protocol interfaces. |
