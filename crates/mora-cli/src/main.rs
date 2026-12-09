use std::io::{self, BufRead, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, Subcommand};
use mora_core::MoraDb;
use serde_json::{Value, json};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(name = "mora", version, about = "Mora Photos — family-first photo library & GPU plugin host")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Start the Mora Core HTTP/API & Web server
    Serve {
        /// Address to bind to
        #[arg(long, default_value = "127.0.0.1:8080")]
        bind: SocketAddr,

        /// Path to the SQLite database file
        #[arg(long, default_value = "./data/mora.db")]
        db: PathBuf,

        /// Directory for cached thumbnails and darkroom derivatives
        #[arg(long, default_value = "./data/cache")]
        cache_dir: PathBuf,

        /// Optional directory containing built web UI (`web/dist`)
        #[arg(long)]
        web_dist: Option<PathBuf>,

        /// Optional LAN/Cloud GPU compute endpoint(s), e.g. http://192.168.31.25:8120
        #[arg(long = "gpu-endpoint")]
        gpu_endpoints: Vec<String>,

        /// Optional local directory to attach & scan into the seeded Family Shared Archive
        #[arg(long)]
        scan_dir: Option<PathBuf>,

        /// Seed household users, Family Shared Archive & sample review proposal on an empty DB
        #[arg(long)]
        demo_seed: bool,
    },

    /// Inspect registered plugins in the local database
    Plugin {
        #[command(subcommand)]
        action: PluginAction,
    },

    /// Run Mora's built-in stdio MCP server for external coding agents
    Mcp {
        #[arg(long, default_value = "./data/mora.db")]
        db: PathBuf,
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

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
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
            demo_seed,
        } => {
            let store = MoraDb::open(&db)?;
            if demo_seed {
                mora_server::seed_demo_data(&store, scan_dir.as_ref())?;
            }

            let http = reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(3))
                .timeout(Duration::from_secs(10))
                .build()?;

            for (idx, endpoint) in gpu_endpoints.iter().enumerate() {
                let label = format!("gpu-node-{}", idx + 1);
                let node = store.upsert_compute_node(&label, endpoint, (idx as i64 + 1) * 10)?;
                mora_server::sync_compute_node_manifest(&store, &http, &node.endpoint_url).await;
                tracing::info!("Registered GPU compute endpoint: {}", node.endpoint_url);
            }

            // Also sync manifests of any previously saved compute nodes
            for node in store.list_compute_nodes()? {
                if node.enabled {
                    mora_server::sync_compute_node_manifest(&store, &http, &node.endpoint_url)
                        .await;
                }
            }

            let app = mora_server::build_router(store, cache_dir, web_dist);
            let listener = tokio::net::TcpListener::bind(bind).await?;
            tracing::info!("Mora Core listening on http://{bind} (db={})", db.display());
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

        Commands::Mcp { db } => {
            run_mcp_stdio(MoraDb::open(&db)?)?;
        }
    }

    Ok(())
}

fn run_mcp_stdio(db: MoraDb) -> io::Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line in stdin.lock().lines() {
        let line = line?;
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
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": [
                        {
                            "name": "mora_system_info",
                            "description": "Read Mora library stats, GPU compute nodes, plugins, and queue depth",
                            "inputSchema": { "type": "object", "properties": {} }
                        },
                        {
                            "name": "mora_list_vaults",
                            "description": "List personal and shared household photo vaults",
                            "inputSchema": { "type": "object", "properties": {} }
                        },
                        {
                            "name": "mora_list_plugins",
                            "description": "List registered Mora plugins and their declarative UI schemas",
                            "inputSchema": { "type": "object", "properties": {} }
                        },
                        {
                            "name": "mora_list_reviews",
                            "description": "List items in the Human Review Inbox",
                            "inputSchema": { "type": "object", "properties": {} }
                        }
                    ]
                }
            }),
            "tools/call" => {
                let tool_name = req
                    .pointer("/params/name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let data = match tool_name {
                    "mora_system_info" => serde_json::to_value(db.system_stats().ok()).unwrap_or(Value::Null),
                    "mora_list_vaults" => serde_json::to_value(db.list_vaults().ok()).unwrap_or(Value::Null),
                    "mora_list_plugins" => serde_json::to_value(db.list_plugins().ok()).unwrap_or(Value::Null),
                    "mora_list_reviews" => serde_json::to_value(db.list_proposals(None).ok()).unwrap_or(Value::Null),
                    _ => json!({ "error": format!("unknown tool: {tool_name}") }),
                };
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": serde_json::to_string_pretty(&data).unwrap_or_default() }]
                    }
                })
            }
            _ => continue,
        };

        writeln!(stdout, "{}", serde_json::to_string(&response)?)?;
        stdout.flush()?;
    }

    Ok(())
}
