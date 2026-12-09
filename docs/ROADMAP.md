# Mora Roadmap

> **Focus**: Nail the Rust + SQLite Core, Family Co-Ownership, Web/PWA experience, and the Plugin Ecosystem first. Mobile clients are deliberately deferred until the server and plugin contracts stabilize.

---

## Phase 1 · v0.1 — Core Foundation & Plugin Skeleton (Current)
- [x] Domain (`moraphotos.com`), GitHub org (`moraphotos`), brand identity, AGPL-3.0 license
- [x] Architecture & Mora Plugin Protocol v1 specification
- [x] Rust Workspace (`mora-core`, `mora-server`, `mora-cli`) with SQLite WAL migrations
- [x] Vault RBAC model (`personal` & `shared` vaults, `co_admin` Shared Trash permissions, audit log)
- [x] Plugin Registry + declarative `ui_schema` storage + Durable Pull Queue (`/api/v1/jobs/*`)
- [x] Non-destructive Recipe & Human Review Inbox API endpoints
- [x] Minimal React + TypeScript + Vite + Tailwind Web shell
- [x] Python Plugin SDK (`mora-plugin-sdk`) + `spektrafilm` & `vlm-curator` plugin skeletons

## Phase 2 · v0.2 — Real Media Pipeline & Daily-Driver Family Library
- [ ] Filesystem Vault Scanner (read-write & read-only external NAS folders, SHA-256 dedup, incremental watch)
- [ ] EXIF / XMP / video metadata extraction + fast multi-size thumbnail/proxy generator (WebP/AVIF + RAW decode via LibRaw/darktable)
- [ ] Authentication (Passkey/JWT sessions, household invite flow)
- [ ] Virtualized 60fps Unified Timeline (Personal + Shared Vault toggle, Shared Trash view & 1-click restore)
- [ ] Lightbox with full EXIF inspector, Shared Albums, and immich/Lightroom import script

## Phase 3 · v0.3 — Optical Film Darkroom (`mora-plugin-spektrafilm`)
- [ ] Wire real `andreavolpato/spektrafilm` 81-wavelength spectral engine into `plugins/spektrafilm`
- [ ] Fast-lane Direct RPC preview (`<= 1440px`) + disk derivative cache
- [ ] Dynamic Darkroom Inspector in Web UI driven 100% by plugin `ui_schema` (before/after split wipe, film stock cards, virtual copies)
- [ ] Batch RAW film rendering via Pull Queue on remote LAN GPU (CUDA/Metal)

## Phase 4 · v0.4 — Local GPU Vision & Agentic Workflows
- [ ] `mora-plugin-vision`: SigLIP 2 embeddings (`sqlite-vec`), InsightFace clustering, Pet Re-ID, PP-OCRv5 (`FTS5`)
- [ ] `mora-plugin-vlm-curator`: Batch VLM curation (BYOK Claude / Gemini / OpenAI / local Ollama/vLLM) writing directly into Human Review Inbox
- [ ] Complete `mora mcp` MCP Server + signed Event Webhooks (`batch.import_completed`, `asset.ingested`)
- [ ] Human Review Inbox UI (keyboard triage: `A` approve, `R` reject, batch approve)

## Phase 5 · v0.5+ — Ecosystem & Optional Cloud Infrastructure
- [ ] Plugin Registry & 1-click installer (`plugins.moraphotos.com`)
- [ ] `mora-plugin-vault-backup`: E2EE off-site cold backup (S3 / AWS Glacier / R2 / `Mora Vault`)
- [ ] `mora-plugin-link`: Zero-config outbound remote access relay (LAN direct / domestic / global automatic routing)
- [ ] `Mora Cloud Compute` worker adapter for GPU-less NAS users
- [ ] Native mobile companion apps (iOS / Android) once v0.5 server & plugin APIs lock
