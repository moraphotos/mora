mod client;
mod remote;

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
    #[command(flatten)]
    global: client::GlobalArgs,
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

        /// Optional offline map directory (`planet.pmtiles`, `fonts/`, `sprites/`), served at `/maps`
        #[arg(long, env = "MORA_MAP_DIR")]
        map_dir: Option<PathBuf>,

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

    /// Plugins: list / get / enable / disable / config (`list --db` reads SQLite directly)
    Plugin {
        #[command(subcommand)]
        action: remote::PluginAction,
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

    /// Sign in, mint a Personal Access Token and save it to ~/.config/mora/config.toml
    Login {
        /// Email or display name
        #[arg(long)]
        user: String,
        /// Prompted (hidden) when omitted
        #[arg(long, env = "MORA_PASSWORD", hide_env_values = true)]
        password: Option<String>,
        /// Token name (default: mora-cli@<hostname>)
        #[arg(long, default_value = "")]
        token_name: String,
    },
    /// Personal Access Tokens: create (remote or `--db`), list, revoke
    Token {
        #[command(subcommand)]
        action: remote::TokenAction,
    },
    /// Server liveness
    Health,
    /// Library, Vision, cache, compute and pipeline statistics
    Stats,
    /// Capability manifest (version, mode, auth methods, CLI groups)
    Capabilities,
    /// Print the OpenAPI 3.1 document
    Openapi,
    /// Vaults: list, create, scan, dry-run, timeline, trips
    Vault {
        #[command(subcommand)]
        action: remote::VaultAction,
    },
    /// Assets & stacks: get, stack, pin, trash, restore, purge, update, upload, download, thumb, copy, apply-recipe
    Asset {
        #[command(subcommand)]
        action: remote::AssetAction,
    },
    /// Albums: list, create, get, add, remove, delete, roll, share
    #[command(visible_alias = "albums")]
    Album {
        #[command(subcommand)]
        action: remote::AlbumAction,
    },
    /// Most frequently photographed places
    Places {
        #[arg(long, default_value_t = 40)]
        limit: usize,
    },
    /// Photos from this day in earlier years
    Memories {
        #[arg(long)]
        date: Option<String>,
        #[arg(long, default_value_t = 3)]
        window_days: u32,
        #[arg(long, default_value_t = 20)]
        per_year: usize,
    },
    /// Exact duplicates and similar bursts
    Duplicates {
        #[arg(long, default_value = "all", value_parser = ["all", "exact", "similar"])]
        mode: String,
        #[arg(long, default_value_t = 0.975)]
        threshold: f32,
        #[arg(long, default_value_t = 120)]
        window_secs: i64,
        #[arg(long, default_value_t = 60)]
        limit: usize,
    },
    /// Hybrid semantic + lexical + EXIF search
    Search(remote::SearchArgs),
    /// GPU Vision indexing and People & Pets
    Vision {
        #[command(subcommand)]
        action: remote::VisionAction,
    },
    /// Background thumbnail / video-proxy prewarming
    Prewarm {
        #[command(subcommand)]
        action: remote::PrewarmAction,
    },
    /// Optical darkroom: stocks, papers, LUTs, renders, exports, contact sheets
    Darkroom {
        #[command(subcommand)]
        action: remote::DarkroomAction,
    },
    /// AI: BYOK config, VLM curator, assistant, tools, Review Inbox
    Ai {
        #[command(subcommand)]
        action: remote::AiAction,
    },
    /// Public share links
    Share {
        #[command(subcommand)]
        action: remote::ShareAction,
    },
    /// Encrypted Mora Vault backup
    Backup {
        #[command(subcommand)]
        action: remote::BackupAction,
    },
    /// Mora Link remote-access relay
    Link {
        #[command(subcommand)]
        action: remote::LinkAction,
    },
    /// GPU compute nodes
    Nodes {
        #[command(subcommand)]
        action: remote::NodesAction,
    },
    /// Audit log
    Audit {
        #[arg(long, default_value_t = 60)]
        limit: u32,
    },
    /// Authenticated raw API call: `mora api GET /vaults`, `mora api POST /albums --data '{…}'`
    Api {
        /// GET, POST, PUT, PATCH, DELETE
        method: String,
        /// Path under /api/v1 (e.g. /vaults) or a full /api/… path
        path: String,
        /// JSON body (or @file.json)
        #[arg(long, short)]
        data: Option<String>,
        /// Query parameter K=V (repeatable)
        #[arg(long, short)]
        query: Vec<String>,
        /// Save the response body to a file
        #[arg(long, short)]
        output: Option<PathBuf>,
    },
}


/// Register the archive root before the server starts its background scan.
fn attach_scan_dir(store: &MoraDb, dir: &Path) -> mora_core::Result<()> {
    let root = dir.to_string_lossy().to_string();
    let Some(owner) = store.first_owner_user()? else {
        return Ok(()); // first-run setup creates the vault
    };
    if store
        .list_vaults()?
        .iter()
        .any(|v| v.root_path.as_deref() == Some(root.as_str()))
    {
        return Ok(());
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
    Ok(())
}

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    let g = cli.global;
    let remote = || client::Client::new(&g);
    match cli.command {
        Commands::Serve {
            bind,
            db,
            cache_dir,
            web_dist,
            map_dir,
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
                if let Some(dir) = scan_dir.as_ref().filter(|d| d.exists()) {
                    attach_scan_dir(&store, dir)?;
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
                    map_dir,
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

        Commands::Plugin { action } => remote::plugin(&g, action).await?,
        Commands::Login {
            user,
            password,
            token_name,
        } => remote::login(&g, user, password, token_name).await?,
        Commands::Token { action } => remote::token(&remote()?, action).await?,
        Commands::Health => {
            let c = remote()?;
            c.print(&c.get("/health").await?, &[]);
        }
        Commands::Stats => {
            let c = remote()?;
            c.print(&c.get("/stats").await?, &[]);
        }
        Commands::Capabilities => {
            let c = remote()?;
            c.print(&c.get("/capabilities").await?, &[]);
        }
        Commands::Openapi => {
            let c = remote()?;
            println!(
                "{}",
                serde_json::to_string_pretty(&c.get("/openapi.json").await?)?
            );
        }
        Commands::Vault { action } => remote::vault(&remote()?, action).await?,
        Commands::Asset { action } => remote::asset(&remote()?, action).await?,
        Commands::Places { limit } => {
            let c = remote()?;
            c.print(
                &c.get(&format!("/places?limit={limit}")).await?,
                &["place_name", "place_name_zh", "count", "cover_asset_id"],
            );
        }
        Commands::Memories {
            date,
            window_days,
            per_year,
        } => {
            let c = remote()?;
            let mut q = vec![
                ("window_days".into(), window_days.to_string()),
                ("per_year".into(), per_year.to_string()),
            ];
            if let Some(date) = date {
                q.push(("date".into(), date));
            }
            c.print(&c.get_q("/memories/on-this-day", &q).await?, &[]);
        }
        Commands::Duplicates {
            mode,
            threshold,
            window_secs,
            limit,
        } => {
            let c = remote()?;
            c.print(
                &c.get_q(
                    "/library/duplicates",
                    &[
                        ("mode".into(), mode),
                        ("threshold".into(), threshold.to_string()),
                        ("window_secs".into(), window_secs.to_string()),
                        ("limit".into(), limit.to_string()),
                    ],
                )
                .await?,
                &[],
            );
        }
        Commands::Album { action } => remote::album(&remote()?, action).await?,
        Commands::Search(args) => remote::search(&remote()?, args).await?,
        Commands::Vision { action } => remote::vision(&remote()?, action).await?,
        Commands::Prewarm { action } => remote::prewarm(&remote()?, action).await?,
        Commands::Darkroom { action } => remote::darkroom(&remote()?, action).await?,
        Commands::Ai { action } => remote::ai(&remote()?, action).await?,
        Commands::Share { action } => remote::share(&remote()?, action).await?,
        Commands::Backup { action } => remote::backup(&remote()?, action).await?,
        Commands::Link { action } => remote::link(&remote()?, action).await?,
        Commands::Nodes { action } => remote::nodes(&remote()?, action).await?,
        Commands::Audit { limit } => {
            let c = remote()?;
            c.print(
                &c.get_q("/audit", &[("limit".into(), limit.to_string())])
                    .await?,
                &["created_at", "actor_id", "action", "target_type", "target_id"],
            );
        }
        Commands::Api {
            method,
            path,
            data,
            query,
            output,
        } => remote::api(&remote()?, method, path, data, query, output).await?,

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
                text_embeddings: Default::default(),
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
