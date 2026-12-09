use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, Subcommand};
use mora_core::{MoraDb, VaultKind, VaultRole};
use mora_server::media::{self, ContactSheetRequest, Gpu};
use serde_json::{Value, json};
use tokio::io::AsyncBufReadExt;
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(
    name = "mora",
    version,
    about = "Mora Photos — family-first photo library & GPU plugin host"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Start the Mora Core HTTP/API & Web server
    Serve {
        /// Address to bind to
        #[arg(long, env = "MORA_BIND", default_value = "127.0.0.1:8080")]
        bind: SocketAddr,

        /// Path to the SQLite database file
        #[arg(long, env = "MORA_DB", default_value = "./data/mora.db")]
        db: PathBuf,

        /// Directory for cached thumbnails and darkroom derivatives
        #[arg(long, env = "MORA_CACHE_DIR", default_value = "./data/cache")]
        cache_dir: PathBuf,

        /// Optional directory containing built web UI (`web/dist`)
        #[arg(long, env = "MORA_WEB_DIST")]
        web_dist: Option<PathBuf>,

        /// LAN/Cloud GPU compute endpoint(s), e.g. http://192.168.31.25:8120
        #[arg(
            long = "gpu-endpoint",
            env = "MORA_GPU_ENDPOINT",
            value_delimiter = ','
        )]
        gpu_endpoints: Vec<String>,

        /// Photo archive root attached to the household vault (rescanned on start)
        #[arg(long, env = "MORA_SCAN_DIR")]
        scan_dir: Option<PathBuf>,

        /// Where the GPU node mounts the same archive (send `source_path` instead of bytes)
        #[arg(long, env = "MORA_NAS_GPU_ROOT")]
        nas_gpu_root: Option<String>,

        /// Bearer token for the GPU node
        #[arg(long, env = "MORA_GPU_TOKEN")]
        gpu_token: Option<String>,

        /// Seed household users, Family Shared Archive & sample review proposal on an empty DB
        /// (implies --dev-no-auth)
        #[arg(long, env = "MORA_DEMO_SEED")]
        demo_seed: bool,

        /// Disable login; every request acts as the household owner
        #[arg(long, env = "MORA_DEV_NO_AUTH")]
        dev_no_auth: bool,
    },

    /// Inspect registered plugins in the local database
    Plugin {
        #[command(subcommand)]
        action: PluginAction,
    },

    /// Run Mora's built-in stdio MCP server for external coding agents
    Mcp {
        #[arg(long, env = "MORA_DB", default_value = "./data/mora.db")]
        db: PathBuf,
        #[arg(long, env = "MORA_CACHE_DIR", default_value = "./data/cache")]
        cache_dir: PathBuf,
        #[arg(long, env = "MORA_NAS_GPU_ROOT")]
        nas_gpu_root: Option<String>,
        #[arg(long, env = "MORA_GPU_TOKEN")]
        gpu_token: Option<String>,
    },
}

#[derive(Subcommand)]
enum PluginAction {
    /// List registered plugins and their capabilities
    List {
        #[arg(long, default_value = "./data/mora.db")]
        db: PathBuf,
    },
}

/// Make sure the archive root is attached to a vault, returning `(vault_id, actor)` to rescan.
fn attach_scan_dir(
    store: &MoraDb,
    dir: &std::path::Path,
) -> mora_core::Result<Option<(String, String)>> {
    let root = dir.to_string_lossy().to_string();
    let Some(owner) = store.first_owner_user()? else {
        return Ok(None); // first-run setup creates the vault
    };
    if let Some(v) = store
        .list_vaults()?
        .into_iter()
        .find(|v| v.root_path.as_deref() == Some(root.as_str()))
    {
        let actor = store
            .list_vault_members(&v.id)?
            .into_iter()
            .find(|m| m.role.can_manage_vault())
            .map(|m| m.user_id)
            .unwrap_or(owner.id);
        return Ok(Some((v.id, actor)));
    }
    let vault = store.create_vault(
        "Family Shared Archive",
        VaultKind::Shared,
        &owner.id,
        Some(root),
        false,
    )?;
    for u in store.list_users()?.into_iter().filter(|u| u.id != owner.id) {
        store.add_vault_member(&vault.id, &u.id, VaultRole::CoAdmin, true)?;
    }
    Ok(Some((vault.id, owner.id)))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    match cli.command {
        Commands::Serve {
            bind,
            db,
            cache_dir,
            web_dist,
            gpu_endpoints,
            scan_dir,
            nas_gpu_root,
            gpu_token,
            demo_seed,
            dev_no_auth,
        } => {
            let gpu_token = gpu_token.filter(|t| !t.trim().is_empty());
            let nas_gpu_root = nas_gpu_root.filter(|r| !r.trim().is_empty());
            let store = MoraDb::open(&db)?;
            if demo_seed {
                mora_server::seed_demo_data(&store, scan_dir.as_ref())?;
            }

            let http = reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(3))
                .timeout(Duration::from_secs(10))
                .build()?;

            for (idx, endpoint) in gpu_endpoints
                .iter()
                .filter(|e| !e.trim().is_empty())
                .enumerate()
            {
                let label = format!("gpu-node-{}", idx + 1);
                let node = store.upsert_compute_node(&label, endpoint, (idx as i64 + 1) * 10)?;
                tracing::info!("Registered GPU compute endpoint: {}", node.endpoint_url);
            }
            for node in store.list_compute_nodes()? {
                if node.enabled {
                    mora_server::sync_compute_node_manifest(
                        &store,
                        &http,
                        &node.endpoint_url,
                        gpu_token.as_deref(),
                    )
                    .await;
                }
            }

            if let Some(dir) = scan_dir.as_ref().filter(|d| d.exists())
                && let Some((vault_id, actor)) = attach_scan_dir(&store, dir)?
            {
                mora_server::spawn_scan(store.clone(), vault_id, actor);
            }
            mora_server::library::spawn_trash_autopurge(store.clone(), cache_dir.clone());

            let auth_disabled = dev_no_auth || demo_seed;
            let app = mora_server::build_router(
                store,
                mora_server::ServerConfig {
                    cache_dir,
                    web_dist,
                    nas_gpu_root,
                    gpu_token,
                    auth_disabled,
                    scan_dir,
                },
            );
            let listener = tokio::net::TcpListener::bind(bind).await?;
            tracing::info!(
                "Mora Core listening on http://{bind} (db={}, auth={})",
                db.display(),
                if auth_disabled {
                    "disabled"
                } else {
                    "household"
                }
            );
            axum::serve(listener, app).await?;
        }

        Commands::Plugin {
            action: PluginAction::List { db },
        } => {
            let store = MoraDb::open(&db)?;
            let plugins = store.list_plugins()?;
            if plugins.is_empty() {
                println!("No plugins registered yet. Start a plugin worker to register.");
            } else {
                for p in plugins {
                    println!(
                        "{} v{} [{}] — capabilities: {} (last seen: {})",
                        p.manifest.id,
                        p.manifest.version,
                        p.manifest.license,
                        p.manifest.capabilities.join(", "),
                        p.last_seen_at.to_rfc3339()
                    );
                }
            }
        }

        Commands::Mcp {
            db,
            cache_dir,
            nas_gpu_root,
            gpu_token,
        } => {
            let store = MoraDb::open(&db)?;
            let gpu = Gpu {
                db: store,
                http: reqwest::Client::builder()
                    .connect_timeout(Duration::from_secs(4))
                    .timeout(Duration::from_secs(600))
                    .build()?,
                cache_dir,
                nas_gpu_root: nas_gpu_root.filter(|r| !r.trim().is_empty()),
                token: gpu_token.filter(|t| !t.trim().is_empty()),
            };
            run_mcp_stdio(gpu).await?;
        }
    }

    Ok(())
}

fn tool(name: &str, description: &str, properties: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": { "type": "object", "properties": properties }
    })
}

fn tools_list() -> Value {
    let target = json!({
        "asset_id": { "type": "string" },
        "asset_ids": { "type": "array", "items": { "type": "string" } },
        "album_id": { "type": "string" },
        "trip_folder": { "type": "string", "description": "Trip folder such as 2024NZ (Albums/ + Edited_JPG/ merged)" },
        "vault_id": { "type": "string" }
    });
    let mut apply = target.clone();
    let apply_props = apply.as_object_mut().unwrap();
    apply_props.insert(
        "stock".into(),
        json!({ "type": "string", "description": "Film stock, e.g. kodak_portra_400" }),
    );
    apply_props.insert(
        "stages".into(),
        json!({ "type": "array", "description": "Full multi-stage pipeline (overrides stock)" }),
    );
    apply_props.insert("name".into(), json!({ "type": "string" }));
    apply_props.insert("grain_seed".into(), json!({ "type": "integer" }));
    apply_props.insert("create_virtual_copy".into(), json!({ "type": "boolean", "description": "Add a virtual copy per stack instead of replacing the active recipe" }));
    let mut sheet = target;
    let sheet_props = sheet.as_object_mut().unwrap();
    sheet_props.insert(
        "mode".into(),
        json!({ "type": "string", "enum": ["roll", "stock_compare"] }),
    );
    sheet_props.insert("stocks".into(), json!({ "type": "array", "items": { "type": "string" }, "description": "stock_compare: stocks to compare" }));
    sheet_props.insert(
        "stock".into(),
        json!({ "type": "string", "description": "roll: one shared film stock" }),
    );
    sheet_props.insert("stages".into(), json!({ "type": "array" }));
    sheet_props.insert("columns".into(), json!({ "type": "integer" }));
    sheet_props.insert("title".into(), json!({ "type": "string" }));
    sheet_props.insert("output_path".into(), json!({ "type": "string" }));

    json!([
        tool(
            "mora_system_info",
            "Read Mora library stats, GPU compute nodes, plugins, and queue depth",
            json!({})
        ),
        tool(
            "mora_list_vaults",
            "List personal and shared household photo vaults",
            json!({})
        ),
        tool(
            "mora_list_plugins",
            "List registered Mora plugins and their declarative UI schemas",
            json!({})
        ),
        tool(
            "mora_list_reviews",
            "List items in the Human Review Inbox",
            json!({})
        ),
        tool(
            "apply_film_recipe",
            "Apply a named film stock or a multi-stage recipe to an asset, asset list, album or whole trip",
            apply
        ),
        tool(
            "render_contact_sheet",
            "Render a 35mm contact sheet (a roll of photos × one recipe, or one photo × several stocks) and save it to disk",
            sheet
        ),
    ])
}

fn stock_stages(stock: &str) -> Value {
    json!([{ "plugin": "spektrafilm", "params": { "film_stock": stock } }])
}

fn mcp_targets(db: &MoraDb, args: &Value) -> mora_core::Result<Vec<String>> {
    let s = |k: &str| args.get(k).and_then(|v| v.as_str());
    if let Some(ids) = args.get("asset_ids").and_then(|v| v.as_array()) {
        return Ok(ids
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect());
    }
    if let Some(id) = s("asset_id") {
        return Ok(vec![id.to_string()]);
    }
    if let Some(album) = s("album_id") {
        return Ok(db
            .list_album_assets(album)?
            .into_iter()
            .map(|a| a.id)
            .collect());
    }
    if let Some(trip) = s("trip_folder") {
        return db.trip_cover_ids(trip, s("vault_id"));
    }
    Err(mora_core::MoraError::BadRequest(
        "give asset_id, asset_ids, album_id or trip_folder".into(),
    ))
}

fn apply_film_recipe(db: &MoraDb, args: &Value) -> mora_core::Result<Value> {
    let owner = db
        .first_owner_user()?
        .ok_or_else(|| mora_core::MoraError::BadRequest("no household owner yet".into()))?;
    let stock = args
        .get("stock")
        .and_then(|v| v.as_str())
        .unwrap_or("kodak_portra_400");
    let stages = args
        .get("stages")
        .cloned()
        .unwrap_or_else(|| stock_stages(stock));
    let name = args
        .get("name")
        .and_then(|v| v.as_str())
        .map(String::from)
        .unwrap_or_else(|| format!("Film · {stock}"));
    let seed = args
        .get("grain_seed")
        .and_then(|v| v.as_i64())
        .unwrap_or(42);
    let as_copy = args
        .get("create_virtual_copy")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let targets = mcp_targets(db, args)?;
    let mut applied = 0;
    let mut copies = Vec::new();
    let mut errors = Vec::new();
    for id in &targets {
        let res = if as_copy {
            db.get_asset(id)
                .and_then(|a| db.darkroom_source(&a.stack_id))
                .and_then(|src| {
                    db.create_virtual_copy(&src.id, &name, stages.clone(), seed, &owner.id)
                })
                .map(|a| copies.push(a.id))
        } else {
            db.save_recipe_full(id, &name, vec![], stages.clone(), seed, &owner.id, true)
                .map(|_| ())
        };
        match res {
            Ok(()) => applied += 1,
            Err(e) => errors.push(json!({ "asset_id": id, "error": e.to_string() })),
        }
    }
    Ok(
        json!({ "targets": targets.len(), "applied": applied, "virtual_copies": copies, "errors": errors, "stages": stages }),
    )
}

async fn render_contact_sheet(gpu: &Gpu, args: &Value) -> mora_core::Result<Value> {
    let mut req: ContactSheetRequest = serde_json::from_value(args.clone())?;
    if req.stages.is_none()
        && let Some(stock) = args.get("stock").and_then(|v| v.as_str())
    {
        req.stages = Some(stock_stages(stock));
    }
    if req.mode != "stock_compare" && req.asset_ids.is_empty() {
        req.asset_ids = mcp_targets(&gpu.db, args)?;
    }
    let reply = media::render_contact_sheet(gpu, &req).await?;
    let ext = match reply.content_type.as_str() {
        "image/png" => "png",
        "image/webp" => "webp",
        "application/pdf" => "pdf",
        _ => "jpg",
    };
    let path = match args.get("output_path").and_then(|v| v.as_str()) {
        Some(p) => PathBuf::from(p),
        None => gpu
            .cache_dir
            .join("exports")
            .join(format!("contact-sheet-{}.{ext}", chrono_stamp())),
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(&path, &reply.bytes).map_err(|e| {
        mora_core::MoraError::BadRequest(format!("cannot write {}: {e}", path.display()))
    })?;
    Ok(json!({
        "path": path.display().to_string(),
        "bytes": reply.bytes.len(),
        "content_type": reply.content_type,
        "frames": if req.mode == "stock_compare" { 1 } else { req.asset_ids.len() },
    }))
}

fn chrono_stamp() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

async fn run_mcp_stdio(gpu: Gpu) -> io::Result<()> {
    let db = gpu.db.clone();
    let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = io::stdout();

    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");

        let response = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "serverInfo": { "name": "mora", "version": env!("CARGO_PKG_VERSION") },
                    "capabilities": { "tools": {} }
                }
            }),
            "tools/list" => {
                json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": tools_list() } })
            }
            "tools/call" => {
                let tool_name = req
                    .pointer("/params/name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let args = req
                    .pointer("/params/arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let result: mora_core::Result<Value> = match tool_name {
                    "mora_system_info" => db.system_stats().map(|v| json!(v)),
                    "mora_list_vaults" => db.list_vaults().map(|v| json!(v)),
                    "mora_list_plugins" => db.list_plugins().map(|v| json!(v)),
                    "mora_list_reviews" => db.list_proposals(None).map(|v| json!(v)),
                    "apply_film_recipe" => apply_film_recipe(&db, &args),
                    "render_contact_sheet" => render_contact_sheet(&gpu, &args).await,
                    other => Err(mora_core::MoraError::BadRequest(format!(
                        "unknown tool: {other}"
                    ))),
                };
                let (text, is_error) = match result {
                    Ok(v) => (serde_json::to_string_pretty(&v).unwrap_or_default(), false),
                    Err(e) => (e.to_string(), true),
                };
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "content": [{ "type": "text", "text": text }], "isError": is_error }
                })
            }
            _ => continue,
        };

        writeln!(stdout, "{}", serde_json::to_string(&response)?)?;
        stdout.flush()?;
    }

    Ok(())
}
