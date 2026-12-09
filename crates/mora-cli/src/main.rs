use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{Parser, Subcommand};
use mora_core::{MoraDb, VaultKind, VaultRole};
use mora_server::crypto::Secrets;
use mora_server::media::Gpu;
use mora_server::tools::{self, ToolContext};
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

        /// Public demo: open the DB read-only, no login, reject writes, serve cached renders
        #[arg(long, env = "MORA_READ_ONLY_DEMO")]
        read_only_demo: bool,
    },

    /// Fold the WAL into a snapshot DB so it can be mounted read-only (`serve --read-only-demo`)
    DemoPrepare {
        #[arg(long, env = "MORA_DB", default_value = "./data/mora.db")]
        db: PathBuf,
        #[arg(long, env = "MORA_CACHE_DIR", default_value = "./data/cache")]
        cache_dir: PathBuf,
    },

    /// Rebuild a whole library from a Mora Vault bucket with only the Recovery Kit key
    VaultRestore {
        /// Recovery Kit key (base64)
        #[arg(long, env = "MORA_VAULT_KEY")]
        key: String,
        /// S3-compatible endpoint, e.g. https://s3.us-east-1.amazonaws.com
        #[arg(long)]
        endpoint: String,
        #[arg(long)]
        bucket: String,
        #[arg(long, default_value = "us-east-1")]
        region: String,
        #[arg(long, env = "AWS_ACCESS_KEY_ID")]
        access_key_id: String,
        #[arg(long, env = "AWS_SECRET_ACCESS_KEY")]
        secret_access_key: String,
        /// Object prefix inside the bucket, if the backup used one
        #[arg(long, default_value = "")]
        prefix: String,
        /// Output directory (created if missing)
        #[arg(long)]
        out: PathBuf,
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
            read_only_demo,
        } => {
            let gpu_token = gpu_token.filter(|t| !t.trim().is_empty());
            let nas_gpu_root = nas_gpu_root.filter(|r| !r.trim().is_empty());
            let store = if read_only_demo {
                MoraDb::open_readonly(&db)?
            } else {
                MoraDb::open(&db)?
            };

            if !read_only_demo {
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
                    let node =
                        store.upsert_compute_node(&label, endpoint, (idx as i64 + 1) * 10)?;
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
            }

            let auth_disabled = dev_no_auth || demo_seed || read_only_demo;
            let local_ip = if bind.ip().is_unspecified() {
                IpAddr::V4(Ipv4Addr::LOCALHOST)
            } else {
                bind.ip()
            };
            let app = mora_server::build_router(
                store,
                mora_server::ServerConfig {
                    cache_dir,
                    web_dist,
                    nas_gpu_root,
                    gpu_token,
                    auth_disabled,
                    scan_dir,
                    data_dir: data_dir_of(&db),
                    read_only_demo,
                    local_base: format!("http://{}", SocketAddr::new(local_ip, bind.port())),
                },
            );
            let listener = tokio::net::TcpListener::bind(bind).await?;
            tracing::info!(
                "Mora Core listening on http://{bind} (db={}, mode={})",
                db.display(),
                if read_only_demo {
                    "read-only demo"
                } else if auth_disabled {
                    "auth disabled"
                } else {
                    "household"
                }
            );
            axum::serve(listener, app).await?;
        }

        Commands::DemoPrepare { db, cache_dir } => {
            // Open read-write once so the snapshot carries every migration.
            let store = MoraDb::open(&db)?;
            let covers = store.list_timeline_assets(None, false, false, false, false, true)?;
            let ids: std::collections::HashSet<&str> =
                covers.iter().map(|c| c.id.as_str()).collect();
            let mut sizes: std::collections::BTreeMap<u32, usize> = Default::default();
            for e in std::fs::read_dir(cache_dir.join("thumbs"))
                .into_iter()
                .flatten()
                .flatten()
            {
                let name = e.file_name().to_string_lossy().to_string();
                if let Some((id, size)) = name
                    .strip_suffix(".webp")
                    .and_then(|stem| stem.rsplit_once('_'))
                    && ids.contains(id)
                    && let Ok(size) = size.parse()
                {
                    *sizes.entry(size).or_default() += 1;
                }
            }
            store.prepare_readonly_snapshot()?;
            drop(store);
            println!(
                "{} is ready to mount read-only ({} stack covers).",
                db.display(),
                covers.len()
            );
            if sizes.is_empty() {
                println!(
                    "No cached thumbnails found in {}/thumbs.",
                    cache_dir.display()
                );
            }
            for (size, n) in sizes {
                println!("  thumbnails {size}px: {n}/{} cached", covers.len());
            }
            println!(
                "Serve with: mora serve --read-only-demo --db {} --cache-dir {}",
                db.display(),
                cache_dir.display()
            );
        }

        Commands::VaultRestore {
            key,
            endpoint,
            bucket,
            region,
            access_key_id,
            secret_access_key,
            prefix,
            out,
        } => {
            let master = mora_server::crypto::parse_key(&key)?;
            let http = reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .build()?;
            let s3 = mora_server::s3::S3::new(
                &endpoint,
                &region,
                &bucket,
                &access_key_id,
                &secret_access_key,
                http,
            )?;
            std::fs::create_dir_all(&out)?;
            let (files, bytes) =
                mora_server::vault_backup::restore(&s3, &prefix, &master, &out, |m| {
                    eprintln!("{m}")
                })
                .await?;
            println!(
                "Restored and verified {files} files ({:.2} GB) into {}",
                bytes as f64 / 1e9,
                out.display()
            );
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
            let actor = store
                .first_owner_user()?
                .map(|u| u.id)
                .ok_or("no household owner yet: run `mora serve` and finish setup first")?;
            let gpu = Gpu {
                db: store,
                http: reqwest::Client::builder()
                    .connect_timeout(Duration::from_secs(4))
                    .timeout(Duration::from_secs(600))
                    .build()?,
                cache_dir,
                nas_gpu_root: nas_gpu_root.filter(|r| !r.trim().is_empty()),
                token: gpu_token.filter(|t| !t.trim().is_empty()),
                secrets: Secrets::new(&data_dir_of(&db)),
                read_only: false,
            };
            run_mcp_stdio(ToolContext {
                gpu,
                actor_user_id: actor,
                vault_id: None,
                selected_asset_ids: vec![],
                trip_folder: None,
            })
            .await?;
        }
    }

    Ok(())
}

fn data_dir_of(db: &Path) -> PathBuf {
    db.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

async fn run_mcp_stdio(ctx: ToolContext) -> io::Result<()> {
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
                let list: Vec<Value> = tools::definitions()
                    .into_iter()
                    .map(|d| json!({ "name": d.name, "description": d.description, "inputSchema": d.schema }))
                    .collect();
                json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": list } })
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
                let result = tools::call(&ctx, tool_name, &args).await;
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
