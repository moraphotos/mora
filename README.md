<p align="center">
  <img src="assets/brand/mora-icon.svg" width="96" height="96" alt="Mora Photos logo" />
</p>

<h1 align="center">Mora</h1>

<p align="center">
  <strong>A pause in time, owned together.</strong><br/>
  Open-source, family-first photo library with a Rust + SQLite core, plugin-driven optical film darkroom, and native agentic workflows.
</p>

---

## Why Mora?

Most self-hosted photo apps copy single-owner cloud silos: even when two partners are both admins, one cannot delete shared family photos into Trash without switching accounts. Meanwhile, heavy AI indexing, optical film simulation, and LLM curation remain bolted-on afterthoughts.

Mora is built from first principles around four pillars:

1. **True Family Co-Ownership (`Vault` RBAC)** — Shared household vaults have genuine co-admins (`owner` / `co_admin` / `editor` / `viewer`). Any household admin can curate, organize, and move shared photos to a **Shared Vault Trash** (with full audit trail and recovery) right from their own account. Personal uploads stay private until explicitly shared.
2. **Ultra-Clean Single-Binary Core** — **Rust (Axum + Tokio)** + single-file **SQLite** (WAL + FTS5 + `sqlite-vec`) + **React/TypeScript Web/PWA**. Respects your existing NAS folders without locking originals into opaque storage.
3. **Rich Plugin Architecture (`Mora Plugin Protocol v1`)** — Optical film emulation (e.g., [`spektrafilm`](https://github.com/andreavolpato/spektrafilm)), local/remote GPU vision (SigLIP 2, InsightFace, pet Re-ID, OCR), VLM batch curators, importers, E2EE cold backup, and outbound network relays all plug in cleanly over language-agnostic HTTP + Pull Queue contracts with declarative UI parameter schemas.
4. **Agentic-First Workflows with Human Guardrails** — Built-in Pull Queue API, signed Event Webhooks, native MCP Server (`mora mcp`), and a **Human Review Inbox** so AI agents and coding agents can analyze, caption, score, and propose edits/culling safely while humans keep final approval.

## Repository Layout

```text
mora/
├── crates/
│   ├── mora-core/        # Domain model, Vault RBAC, SQLite schema, Plugin Registry, Pull Queue, Recipes
│   ├── mora-server/      # Axum HTTP API server + Web/PWA host
│   └── mora-cli/         # Single CLI entrypoint (`mora serve`, `mora plugin`, `mora mcp`)
├── web/                  # React + TypeScript + Vite + Tailwind Web/PWA client
├── plugins/
│   ├── sdk-python/       # Official Python SDK (`mora-plugin-sdk`) for building plugins in ~30 lines
│   ├── gpu-service/      # Official LAN/Cloud GPU Compute Node (CUDA thumbnails + real SpektraFilm darkroom)
│   ├── spektrafilm/      # Official GPL-3.0 optical spectral film Pull-Queue worker skeleton
│   └── vlm-curator/      # Official VLM & Agentic batch photo curation plugin
├── docs/
│   ├── ARCHITECTURE.md   # System design, Vault RBAC, Storage, Agentic & Commercialization boundaries
│   ├── PLUGIN_PROTOCOL.md# Full Mora Plugin Protocol v1 specification (8 extension points)
│   └── ROADMAP.md        # Phased v0.1 -> v1.0 delivery milestones
└── assets/brand/         # Official Mora geometric butterfly icon assets
```

## Quick Start (v0.1 Dev Skeleton)

```bash
# 1. Start Rust Core + SQLite server (defaults to http://127.0.0.1:8080)
cargo run -p mora-cli -- serve --db ./data/mora.db

# 2. Run Web UI (in another terminal)
cd web && pnpm install && pnpm dev

# 3. Run the SpektraFilm optical darkroom plugin worker (optional, decoupled)
cd plugins/spektrafilm && uv run python worker.py --server http://127.0.0.1:8080
```

## Documentation

- [Architecture & Design](docs/ARCHITECTURE.md)
- [Plugin Protocol v1 Specification](docs/PLUGIN_PROTOCOL.md)
- [Product Roadmap](docs/ROADMAP.md)

## License

- **Mora Core Server, CLI, Web UI, and Plugin SDK**: [GNU AGPLv3](LICENSE) — free and open source forever with zero paywalled core features, while preventing closed-source commercial SaaS wrapping.
- **Third-party / Official Plugins**: Each plugin runs out-of-process over the Mora Plugin Protocol and carries its own license (for example, `plugins/spektrafilm` is licensed under GPL-3.0 to honor upstream `spektrafilm` and CC BY-SA 4.0 film profile attributions).

Visit [moraphotos.com](https://moraphotos.com) for updates.
