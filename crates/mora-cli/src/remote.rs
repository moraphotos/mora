//! Remote subcommands: every Mora capability over the HTTP API.

use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{Args, Subcommand};
use mora_core::MoraDb;
use reqwest::Method;
use serde_json::{Value, json};

use crate::client::{Client, Config, GlobalArgs, Res, compact, json_arg, progress_line};

fn csv(v: &[String]) -> Vec<String> {
    v.iter()
        .flat_map(|s| s.split(','))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn opt_json(s: &Option<String>) -> Res<Option<Value>> {
    s.as_deref().map(json_arg).transpose()
}

fn ext_for(content_type: &str) -> &'static str {
    match content_type.split(';').next().unwrap_or("").trim() {
        "image/webp" => "webp",
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/tiff" => "tif",
        "application/pdf" => "pdf",
        "video/mp4" => "mp4",
        "text/plain" | "application/octet-stream" => "bin",
        _ => "bin",
    }
}

fn save(out: Option<PathBuf>, default_stem: &str, bytes: &[u8], ct: &str, c: &Client) -> Res<()> {
    let path = out.unwrap_or_else(|| PathBuf::from(format!("{default_stem}.{}", ext_for(ct))));
    std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    c.print(
        &json!({ "saved": path.display().to_string(), "bytes": bytes.len(), "content_type": ct }),
        &[],
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// Command tree
// ---------------------------------------------------------------------------

#[derive(Subcommand)]
pub enum TokenAction {
    /// Mint a Personal Access Token (remote, or `--db` for direct NAS issuance)
    Create {
        /// Token name
        #[arg(long, default_value = "cli")]
        name: String,
        /// Scopes: read, write, darkroom, ai, admin (comma-separated; default admin)
        #[arg(long, value_delimiter = ',')]
        scopes: Vec<String>,
        /// Expire after N days (default: never)
        #[arg(long)]
        expires_days: Option<i64>,
        /// Issue directly into this SQLite DB (no server, no password) for the owner
        #[arg(long)]
        db: Option<PathBuf>,
        /// With --db: issue for this member (email or display name) instead of the owner
        #[arg(long)]
        user: Option<String>,
    },
    /// List tokens (prefix, scopes, last use)
    List {
        #[arg(long)]
        db: Option<PathBuf>,
    },
    /// Revoke a token by id
    Revoke {
        id: String,
        #[arg(long)]
        db: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
pub enum VaultAction {
    /// List vaults
    List,
    /// Create a vault
    Create {
        name: String,
        /// shared | personal
        #[arg(long, default_value = "shared")]
        kind: String,
        /// Folder on the server to scan
        #[arg(long)]
        root: Option<String>,
        #[arg(long)]
        read_only_fs: bool,
    },
    /// Rescan a vault folder now
    Scan { vault_id: String },
    /// Preview what a scan would add or change
    DryRun { vault_id: String },
    /// Light timeline items
    Timeline {
        vault_id: String,
        /// all | photos | videos | raw | edited | favorites …
        #[arg(long, default_value = "all")]
        filter: String,
    },
    /// Trips (top-level folders) with photo counts
    Trips { vault_id: String },
}

#[derive(Subcommand)]
pub enum AssetAction {
    /// Show an asset
    Get { asset_id: String },
    /// Show a stack (RAW + JPEG + edits + virtual copies)
    Stack { stack_id: String },
    /// Pin which layer covers a stack
    Pin { stack_id: String, asset_id: String },
    /// Move to Shared Trash
    Trash {
        asset_id: String,
        /// Trash only this layer instead of the whole stack
        #[arg(long)]
        layer: bool,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Restore from Shared Trash
    Restore {
        asset_id: String,
        #[arg(long)]
        layer: bool,
    },
    /// Permanently delete a trashed asset (real unlink)
    Purge { asset_id: String },
    /// Update favorite / archive / rating / caption / tags / location
    Update {
        asset_id: String,
        #[arg(long)]
        favorite: Option<bool>,
        #[arg(long)]
        archived: Option<bool>,
        #[arg(long)]
        rating: Option<i64>,
        #[arg(long)]
        caption: Option<String>,
        /// Replace tags (comma-separated)
        #[arg(long, value_delimiter = ',')]
        tags: Option<Vec<String>>,
        #[arg(long)]
        lat: Option<f64>,
        #[arg(long)]
        lon: Option<f64>,
    },
    /// Upload files into a vault
    Upload {
        #[arg(long)]
        vault: String,
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    /// Download the original file
    Download {
        asset_id: String,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Save a thumbnail
    Thumb {
        asset_id: String,
        #[arg(long, default_value_t = 480)]
        size: u32,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Create a virtual copy of a stack
    Copy {
        stack_id: String,
        #[arg(long)]
        name: Option<String>,
        /// Darkroom stages JSON (or @file.json)
        #[arg(long)]
        stages: Option<String>,
        #[arg(long)]
        source: Option<String>,
    },
    /// Apply a darkroom recipe to assets, an album or a trip
    ApplyRecipe {
        asset_ids: Vec<String>,
        /// Stages JSON (or @file.json)
        #[arg(long)]
        stages: Option<String>,
        /// Shortcut: SpektraFilm stock id, e.g. kodak_portra_400
        #[arg(long)]
        stock: Option<String>,
        #[arg(long)]
        album: Option<String>,
        #[arg(long)]
        trip: Option<String>,
        #[arg(long)]
        vault: Option<String>,
        #[arg(long)]
        name: Option<String>,
        /// Create virtual copies instead of replacing the active recipe
        #[arg(long)]
        virtual_copy: bool,
    },
}

#[derive(Subcommand)]
pub enum AlbumAction {
    List,
    Create {
        title: String,
        #[arg(long, default_value = "")]
        description: String,
        #[arg(long)]
        vault: Option<String>,
        #[arg(long, value_delimiter = ',')]
        assets: Vec<String>,
    },
    /// Album with its assets
    Get {
        album_id: String,
    },
    Add {
        album_id: String,
        #[arg(required = true)]
        asset_ids: Vec<String>,
    },
    /// Put these stacks first, preserving the remaining order
    Reorder {
        album_id: String,
        #[arg(required = true)]
        asset_ids: Vec<String>,
    },
    Remove {
        album_id: String,
        asset_id: String,
    },
    Delete {
        album_id: String,
    },
    /// Render a roll-of-film contact sheet of the album
    Roll {
        album_id: String,
        #[arg(long)]
        stages: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Create a public share link for the album
    Share {
        album_id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        days: Option<i64>,
        #[arg(long)]
        no_download: bool,
    },
}

#[derive(Args)]
pub struct SearchArgs {
    /// Free text (semantic + lexical)
    query: Vec<String>,
    #[arg(long)]
    trip: Option<String>,
    #[arg(long)]
    camera: Option<String>,
    /// Person or pet (id or name)
    #[arg(long)]
    entity: Option<String>,
    #[arg(long)]
    tag: Option<String>,
    #[arg(long)]
    year: Option<String>,
    #[arg(long)]
    vault: Option<String>,
    #[arg(long)]
    favorite: bool,
    #[arg(long, default_value_t = 60)]
    limit: usize,
}

#[derive(Subcommand)]
pub enum VisionAction {
    /// Start / resume indexing unindexed stack covers
    Index {
        #[arg(long)]
        concurrency: Option<usize>,
        #[arg(long)]
        force: bool,
        /// Follow progress until done
        #[arg(long)]
        wait: bool,
    },
    Status,
    Pause,
    Resume,
    /// Index a trip, album or selection first
    Prioritize {
        #[arg(long)]
        trip: Option<String>,
        #[arg(long)]
        album: Option<String>,
        #[arg(long, value_delimiter = ',')]
        assets: Vec<String>,
    },
    /// People & pets
    Entities {
        /// person | pet
        #[arg(long)]
        kind: Option<String>,
    },
    /// Rename (or hide) a person / pet
    Rename {
        entity_id: String,
        name: Option<String>,
        #[arg(long)]
        hide: bool,
        #[arg(long)]
        unhide: bool,
    },
    /// Merge SOURCE into TARGET
    Merge {
        source_id: String,
        target_id: String,
    },
    /// Re-cluster faces or pets at a threshold
    Recluster {
        /// person | pet
        kind: String,
        #[arg(long)]
        threshold: Option<f32>,
    },
}

#[derive(Subcommand)]
pub enum PrewarmAction {
    /// Prewarm stack-cover thumbnails (newest first)
    Thumbs {
        #[arg(long)]
        vault: Option<String>,
        #[arg(long, default_value_t = 480)]
        size: u32,
        #[arg(long, default_value_t = 12)]
        concurrency: usize,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        wait: bool,
    },
    /// Prewarm video web proxies (smallest first)
    Videos {
        #[arg(long)]
        vault: Option<String>,
        #[arg(long, default_value_t = 2)]
        concurrency: usize,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        wait: bool,
    },
    Status,
    Pause,
    Resume,
    Cancel,
}

#[derive(Subcommand)]
pub enum DarkroomAction {
    /// Film stocks from the GPU node
    Stocks,
    /// Print papers from the GPU node
    Papers,
    /// Custom LUTs
    Luts,
    UploadLut {
        file: PathBuf,
    },
    DeleteLut {
        name: String,
    },
    /// Render a preview of an asset (active recipe unless --stages)
    Render {
        asset_id: String,
        #[arg(long)]
        stages: Option<String>,
        #[arg(long, default_value_t = 1600)]
        max_dim: u32,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Full-resolution export
    Export {
        asset_id: String,
        #[arg(long)]
        stages: Option<String>,
        /// jpeg | png | tiff
        #[arg(long, default_value = "jpeg")]
        format: String,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Bake stages into a .cube LUT
    BakeLut {
        #[arg(long)]
        stages: String,
        #[arg(long, default_value_t = 33)]
        size: u32,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Contact sheet (roll: N photos x 1 recipe, stock_compare: 1 photo x N stocks)
    ContactSheet {
        #[arg(long, default_value = "roll")]
        mode: String,
        #[arg(long)]
        asset: Option<String>,
        #[arg(long, value_delimiter = ',')]
        assets: Vec<String>,
        #[arg(long)]
        album: Option<String>,
        #[arg(long)]
        trip: Option<String>,
        #[arg(long)]
        vault: Option<String>,
        #[arg(long, value_delimiter = ',')]
        stocks: Vec<String>,
        #[arg(long)]
        stages: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
}

#[derive(Args, Clone)]
pub struct CurateScope {
    #[arg(long)]
    vault: String,
    #[arg(long)]
    trip: Option<String>,
    #[arg(long)]
    album: Option<String>,
    #[arg(long, value_delimiter = ',')]
    assets: Vec<String>,
    #[arg(long)]
    instruction: Option<String>,
    #[arg(long)]
    limit: Option<usize>,
}

#[derive(Subcommand)]
pub enum AiAction {
    /// Show the BYOK model configuration
    Config,
    /// Set provider / model / key
    SetConfig {
        #[arg(long)]
        provider: String,
        #[arg(long)]
        model: String,
        #[arg(long)]
        base_url: Option<String>,
        /// Omit to keep the stored key; empty string removes it
        #[arg(long, env = "MORA_AI_API_KEY", hide_env_values = true)]
        api_key: Option<String>,
    },
    /// Estimate a VLM curation run
    Estimate(CurateScope),
    /// Run the VLM curator (proposals land in the Review Inbox)
    Curate(CurateScope),
    /// Ask the assistant (streams the answer)
    Ask {
        #[arg(required = true)]
        message: Vec<String>,
        #[arg(long)]
        vault: Option<String>,
        #[arg(long)]
        trip: Option<String>,
        #[arg(long, value_delimiter = ',')]
        assets: Vec<String>,
    },
    /// List assistant tools, or call one with --call
    Tools {
        #[arg(long)]
        call: Option<String>,
        /// Tool arguments JSON (or @file.json)
        #[arg(long)]
        args: Option<String>,
    },
    /// Review Inbox
    Reviews {
        /// pending | approved | rejected
        #[arg(long)]
        status: Option<String>,
    },
    Approve {
        proposal_id: String,
    },
    Reject {
        proposal_id: String,
    },
}

#[derive(Subcommand)]
pub enum ShareAction {
    List,
    Create {
        #[arg(long)]
        album: Option<String>,
        #[arg(long)]
        asset: Option<String>,
        #[arg(long, default_value = "Shared from Mora")]
        title: String,
        #[arg(long)]
        days: Option<i64>,
        #[arg(long)]
        no_download: bool,
    },
    Revoke {
        id: String,
    },
}

#[derive(Subcommand)]
pub enum BackupAction {
    Status,
    /// Show the target, or set it when --endpoint/--bucket are given
    Config {
        #[arg(long)]
        endpoint: Option<String>,
        #[arg(long)]
        bucket: Option<String>,
        #[arg(long)]
        region: Option<String>,
        #[arg(long, env = "AWS_ACCESS_KEY_ID")]
        access_key_id: Option<String>,
        #[arg(long, env = "AWS_SECRET_ACCESS_KEY", hide_env_values = true)]
        secret_access_key: Option<String>,
        #[arg(long)]
        prefix: Option<String>,
        #[arg(long)]
        storage_class: Option<String>,
    },
    /// Create (or import) the Vault key — prints the Recovery Kit once
    InitKey {
        #[arg(long)]
        import_key: Option<String>,
    },
    Sync,
    /// Restore drill: verify random files from the bucket
    Drill,
}

#[derive(Subcommand)]
pub enum LinkAction {
    Status,
    Connect {
        #[arg(long)]
        slug: String,
        #[arg(long)]
        relay_url: Option<String>,
        #[arg(long)]
        api_key: Option<String>,
    },
    Disconnect,
}

#[derive(Subcommand)]
pub enum PluginAction {
    /// List registered plugins (`--db` reads the local SQLite file directly)
    List {
        #[arg(long)]
        db: Option<PathBuf>,
    },
    Get {
        plugin_id: String,
    },
    Enable {
        plugin_id: String,
    },
    Disable {
        plugin_id: String,
    },
    /// Replace a plugin's config (JSON or @file.json)
    Config {
        plugin_id: String,
        config: String,
    },
}

#[derive(Subcommand)]
pub enum NodesAction {
    /// GPU compute nodes with live health
    List,
    Add {
        name: String,
        endpoint_url: String,
        #[arg(long, default_value_t = 10)]
        priority: i64,
    },
    Remove {
        node_id: String,
    },
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

const TOKEN_COLS: &[&str] = &[
    "id",
    "name",
    "prefix",
    "scopes",
    "created_at",
    "expires_at",
    "last_used_at",
    "revoked_at",
];

fn local_owner(db: &MoraDb, user: &Option<String>) -> Res<mora_core::User> {
    Ok(match user {
        Some(login) => db
            .find_login(login)?
            .map(|(u, _)| u)
            .ok_or_else(|| format!("no member named {login}"))?,
        None => db
            .first_owner_user()?
            .ok_or("no household owner yet: run `mora serve` and finish setup first")?,
    })
}

pub async fn token(c: &Client, action: TokenAction) -> Res<()> {
    match action {
        TokenAction::Create {
            name,
            scopes,
            expires_days,
            db: Some(db),
            user,
        } => {
            let store = MoraDb::open(&db)?;
            let owner = local_owner(&store, &user)?;
            let (token, info) = store.create_api_token(&owner.id, &name, &scopes, expires_days)?;
            if c.json {
                c.print(&json!({ "token": token, "info": info }), &[]);
            } else {
                println!("{token}");
                eprintln!(
                    "Created token {} ({}) for {} with scopes [{}]. It is shown only once.",
                    info.id,
                    info.prefix,
                    owner.display_name,
                    info.scopes.join(", ")
                );
            }
        }
        TokenAction::Create {
            name,
            scopes,
            expires_days,
            db: None,
            ..
        } => {
            let body = json!({ "name": name, "scopes": (!scopes.is_empty()).then_some(scopes), "expires_days": expires_days });
            let v = c.post("/auth/tokens", compact(body)).await?;
            if c.json {
                c.print(&v, &[]);
            } else {
                println!("{}", v["token"].as_str().unwrap_or_default());
                eprintln!(
                    "Created token {} ({}). It is shown only once.",
                    v["info"]["id"], v["info"]["prefix"]
                );
            }
        }
        TokenAction::List { db: Some(db) } => {
            c.print(&json!(MoraDb::open(&db)?.list_api_tokens()?), TOKEN_COLS)
        }
        TokenAction::List { db: None } => {
            let v = c.get("/auth/tokens").await?;
            c.print(&v["tokens"], TOKEN_COLS)
        }
        TokenAction::Revoke { id, db: Some(db) } => {
            let store = MoraDb::open(&db)?;
            let owner = local_owner(&store, &None)?;
            if !store.revoke_api_token(&id, &owner.id)? {
                return Err(format!("no active token {id}").into());
            }
            c.print(&json!({ "revoked": true, "id": id }), &[])
        }
        TokenAction::Revoke { id, db: None } => {
            c.print(&c.delete(&format!("/auth/tokens/{id}")).await?, &[])
        }
    }
    Ok(())
}

pub async fn login(
    g: &GlobalArgs,
    user: String,
    password: Option<String>,
    token_name: String,
) -> Res<()> {
    let anon = Client::new(&GlobalArgs {
        token: None,
        ..g.clone()
    })?;
    let password = match password {
        Some(p) => p,
        None => prompt_password(&format!("Password for {user} @ {}: ", anon.base))?,
    };
    let resp = anon
        .send(
            Method::POST,
            "/auth/login",
            &[],
            Some(&json!({ "login": user, "password": password })),
        )
        .await?;
    let cookie = resp
        .headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|v| v.split(';').next())
        .find(|kv| kv.starts_with("mora_session="))
        .ok_or("login succeeded but no session cookie was returned")?
        .to_string();
    let who: Value = resp.json().await.unwrap_or(Value::Null);
    let session = Client::new(&GlobalArgs {
        token: None,
        ..g.clone()
    })?
    .with_cookie(cookie.clone());
    let host = std::process::Command::new("hostname")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty());
    let name = if token_name.is_empty() {
        format!("mora-cli@{}", host.unwrap_or_else(|| "cli".into()))
    } else {
        token_name
    };
    let minted = session
        .post("/auth/tokens", json!({ "name": name }))
        .await?;
    // The session was only needed to mint the token.
    let _ = session.post_empty("/auth/logout").await;
    let token = minted["token"]
        .as_str()
        .ok_or("server did not return a token")?;
    let path = Config {
        url: Some(anon.base.clone()),
        token: Some(token.to_string()),
    }
    .save()?;
    let out = json!({
        "url": anon.base,
        "user": who["user"]["display_name"],
        "token_prefix": minted["info"]["prefix"],
        "token_id": minted["info"]["id"],
        "config": path.display().to_string(),
    });
    if anon.json {
        anon.print(&out, &[]);
    } else {
        println!(
            "Logged in to {} as {}. Token {} saved to {}",
            anon.base,
            who["user"]["display_name"].as_str().unwrap_or(&user),
            minted["info"]["prefix"].as_str().unwrap_or(""),
            path.display()
        );
    }
    Ok(())
}

fn prompt_password(prompt: &str) -> Res<String> {
    use std::io::{BufRead, Write};
    eprint!("{prompt}");
    std::io::stderr().flush()?;
    let stty = |arg: &str| {
        std::process::Command::new("stty")
            .arg(arg)
            .stdin(std::process::Stdio::inherit())
            .status()
            .is_ok_and(|s| s.success())
    };
    let hidden = stty("-echo");
    let mut line = String::new();
    let read = std::io::stdin().lock().read_line(&mut line);
    if hidden {
        stty("echo");
        eprintln!();
    }
    read?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

pub async fn vault(c: &Client, action: VaultAction) -> Res<()> {
    match action {
        VaultAction::List => c.print(&c.get("/vaults").await?, &["id", "name", "kind", "root_path", "read_only_fs"]),
        VaultAction::Create { name, kind, root, read_only_fs } => c.print(
            &c.post(
                "/vaults",
                compact(json!({ "name": name, "kind": kind, "root_path": root, "read_only_fs": read_only_fs })),
            )
            .await?,
            &[],
        ),
        VaultAction::Scan { vault_id } => {
            c.print(&c.post_empty(&format!("/vaults/{vault_id}/scan")).await?, &[])
        }
        VaultAction::DryRun { vault_id } => {
            c.print(&c.post_empty(&format!("/vaults/{vault_id}/scan/dry-run")).await?, &[])
        }
        VaultAction::Timeline { vault_id, filter } => c.print(
            &c.get_q(&format!("/vaults/{vault_id}/timeline"), &[("filter".into(), filter)])
                .await?,
            &["id", "captured_at", "media_type", "stack_count", "trip_folder", "original_filename"],
        ),
        VaultAction::Trips { vault_id } => {
            let items = c.get(&format!("/vaults/{vault_id}/timeline")).await?;
            let mut trips: Vec<(String, u64, String, String)> = Vec::new();
            for it in items.as_array().into_iter().flatten() {
                let trip = it["trip_folder"].as_str().unwrap_or("").to_string();
                let at = it["captured_at"].as_str().unwrap_or("").to_string();
                match trips.iter_mut().find(|t| t.0 == trip) {
                    Some(t) => {
                        t.1 += 1;
                        if at < t.2 {
                            t.2 = at;
                        } else if at > t.3 {
                            t.3 = at;
                        }
                    }
                    None => trips.push((trip, 1, at.clone(), at)),
                }
            }
            let rows: Vec<Value> = trips
                .into_iter()
                .map(|(t, n, a, b)| json!({ "trip": t, "stacks": n, "from": a.get(..10), "to": b.get(..10) }))
                .collect();
            c.print(&json!(rows), &["trip", "stacks", "from", "to"])
        }
    }
    Ok(())
}

const ASSET_COLS: &[&str] = &[
    "id",
    "rel_path",
    "media_type",
    "stack_count",
    "is_favorite",
    "taken_at",
];

pub async fn asset(c: &Client, action: AssetAction) -> Res<()> {
    match action {
        AssetAction::Get { asset_id } => c.print(&c.get(&format!("/assets/{asset_id}")).await?, &[]),
        AssetAction::Stack { stack_id } => c.print(&c.get(&format!("/stacks/{stack_id}")).await?, &[]),
        AssetAction::Pin { stack_id, asset_id } => c.print(
            &c.post(&format!("/stacks/{stack_id}/pin"), json!({ "asset_id": asset_id })).await?,
            &[],
        ),
        AssetAction::Trash { asset_id, layer, reason } => c.print(
            &c.post(
                &format!("/assets/{asset_id}/trash"),
                compact(json!({ "scope": if layer { "layer" } else { "stack" }, "reason": reason })),
            )
            .await?,
            &[],
        ),
        AssetAction::Restore { asset_id, layer } => c.print(
            &c.post(
                &format!("/assets/{asset_id}/restore"),
                json!({ "scope": if layer { "layer" } else { "stack" } }),
            )
            .await?,
            &[],
        ),
        AssetAction::Purge { asset_id } => {
            c.print(&c.delete(&format!("/assets/{asset_id}/purge")).await?, &[])
        }
        AssetAction::Update { asset_id, favorite, archived, rating, caption, tags, lat, lon } => {
            let body = compact(json!({
                "is_favorite": favorite, "is_archived": archived, "rating": rating,
                "caption": caption, "tags": tags, "latitude": lat, "longitude": lon,
            }));
            if body.as_object().is_some_and(|o| o.is_empty()) {
                return Err("nothing to update: pass --favorite, --archived, --rating, --caption, --tags, --lat/--lon".into());
            }
            c.print(&c.call(Method::PATCH, &format!("/assets/{asset_id}"), Some(body)).await?, &[])
        }
        AssetAction::Upload { vault, files } => {
            let mut form = reqwest::multipart::Form::new();
            for f in &files {
                let bytes = std::fs::read(f).map_err(|e| format!("{}: {e}", f.display()))?;
                let name = f
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "upload".into());
                form = form.part("file", reqwest::multipart::Part::bytes(bytes).file_name(name));
            }
            c.print(&c.multipart(&format!("/vaults/{vault}/upload"), form).await?, ASSET_COLS)
        }
        AssetAction::Download { asset_id, output } => {
            let (bytes, ct) = c
                .bytes(Method::GET, &format!("/assets/{asset_id}/original"), &[("original".into(), "1".into())], None)
                .await?;
            let output = match output {
                Some(o) => o,
                None => {
                    let a = c.get(&format!("/assets/{asset_id}")).await?;
                    let rel = a["rel_path"].as_str().unwrap_or(&asset_id);
                    PathBuf::from(Path::new(rel).file_name().map(|n| n.to_os_string()).unwrap_or_else(|| asset_id.clone().into()))
                }
            };
            save(Some(output), "", &bytes, &ct, c)?
        }
        AssetAction::Thumb { asset_id, size, output } => {
            let (bytes, ct) = c
                .bytes(Method::GET, &format!("/assets/{asset_id}/thumb"), &[("size".into(), size.to_string())], None)
                .await?;
            save(output, &format!("{asset_id}_{size}"), &bytes, &ct, c)?
        }
        AssetAction::Copy { stack_id, name, stages, source } => c.print(
            &c.post(
                &format!("/stacks/{stack_id}/virtual-copy"),
                compact(json!({ "name": name, "stages": opt_json(&stages)?, "source_asset_id": source })),
            )
            .await?,
            &[],
        ),
        AssetAction::ApplyRecipe { asset_ids, stages, stock, album, trip, vault, name, virtual_copy } => {
            if stages.is_none() && stock.is_none() {
                return Err("pass --stages JSON or --stock <film stock id>".into());
            }
            let body = compact(json!({
                "action": "apply_recipe",
                "asset_ids": asset_ids,
                "stages": opt_json(&stages)?,
                "recipe_params": stock.map(|s| json!({ "film_stock": s })),
                "album_id": album, "trip_folder": trip, "vault_id": vault, "name": name,
                "create_virtual_copy": virtual_copy,
            }));
            c.print(&c.post("/assets/batch", body).await?, &[])
        }
    }
    Ok(())
}

pub async fn album(c: &Client, action: AlbumAction) -> Res<()> {
    let cols = &["id", "title", "asset_count", "vault_id", "updated_at"];
    match action {
        AlbumAction::List => c.print(&c.get("/albums").await?, cols),
        AlbumAction::Create { title, description, vault, assets } => c.print(
            &c.post(
                "/albums",
                compact(json!({ "title": title, "description": description, "vault_id": vault, "asset_ids": csv(&assets) })),
            )
            .await?,
            &[],
        ),
        AlbumAction::Get { album_id } => {
            let album = c.get(&format!("/albums/{album_id}")).await?;
            let assets = c.get(&format!("/albums/{album_id}/assets")).await?;
            if c.json {
                c.print(&json!({ "album": album, "assets": assets }), &[]);
            } else {
                c.print(&album, &[]);
                println!();
                c.print(&assets, ASSET_COLS);
            }
        }
        AlbumAction::Add { album_id, asset_ids } => c.print(
            &c.post(&format!("/albums/{album_id}/assets"), json!({ "asset_ids": csv(&asset_ids) })).await?,
            &[],
        ),
        AlbumAction::Reorder { album_id, asset_ids } => c.print(
            &c.call(Method::PUT, &format!("/albums/{album_id}/order"),
                Some(json!({ "asset_ids": csv(&asset_ids) }))).await?,
            &[],
        ),
        AlbumAction::Remove { album_id, asset_id } => {
            c.print(&c.delete(&format!("/albums/{album_id}/assets/{asset_id}")).await?, &[])
        }
        AlbumAction::Delete { album_id } => c.print(&c.delete(&format!("/albums/{album_id}")).await?, &[]),
        AlbumAction::Roll { album_id, stages, title, output } => {
            let body = compact(json!({ "mode": "roll", "album_id": album_id, "stages": opt_json(&stages)?, "title": title }));
            let (bytes, ct) = c.bytes(Method::POST, "/darkroom/contact-sheet", &[], Some(body)).await?;
            save(output, &format!("roll-{album_id}"), &bytes, &ct, c)?
        }
        AlbumAction::Share { album_id, title, days, no_download } => {
            let title = match title {
                Some(t) => t,
                None => c.get(&format!("/albums/{album_id}")).await?["title"]
                    .as_str()
                    .unwrap_or("Shared album")
                    .to_string(),
            };
            share_create(c, Some(album_id), None, title, days, no_download).await?
        }
    }
    Ok(())
}

async fn share_create(
    c: &Client,
    album: Option<String>,
    asset: Option<String>,
    title: String,
    days: Option<i64>,
    no_download: bool,
) -> Res<()> {
    if album.is_none() && asset.is_none() {
        return Err("pass --album or --asset".into());
    }
    let mut v = c
        .post(
            "/share-links",
            compact(json!({
                "title": title, "album_id": album, "asset_id": asset,
                "allow_download": !no_download, "expires_in_days": days,
            })),
        )
        .await?;
    if let Some(t) = v["token"].as_str() {
        v["url"] = json!(format!("{}/share/{t}", c.base));
    }
    c.print(&v, &[]);
    Ok(())
}

pub async fn search(c: &Client, a: SearchArgs) -> Res<()> {
    let mut q: Vec<(String, String)> = vec![
        ("q".into(), a.query.join(" ")),
        ("limit".into(), a.limit.to_string()),
    ];
    for (k, v) in [
        ("trip_folder", a.trip),
        ("camera", a.camera),
        ("entity", a.entity),
        ("tag", a.tag),
        ("year", a.year),
        ("vault_id", a.vault),
    ] {
        if let Some(v) = v {
            q.push((k.into(), v));
        }
    }
    if a.favorite {
        q.push(("favorite".into(), "true".into()));
    }
    let hits = c.get_q("/search", &q).await?;
    if c.json {
        c.print(&hits, &[]);
    } else {
        let rows: Vec<Value> = hits
            .as_array()
            .into_iter()
            .flatten()
            .map(|h| json!({ "id": h["asset"]["id"], "score": h["score"], "path": h["asset"]["rel_path"], "why": h["match_reasons"] }))
            .collect();
        c.print(&json!(rows), &["id", "score", "path", "why"]);
    }
    Ok(())
}

async fn follow(c: &Client, path: &str, pick: Option<&str>, label: &str) -> Res<Value> {
    use std::io::Write;
    loop {
        let all = c.get(path).await?;
        let s = match pick {
            Some(k) => all[k].clone(),
            None => all.clone(),
        };
        eprint!("\r\x1b[2K{}", progress_line(label, &s));
        let _ = std::io::stderr().flush();
        if s["running"] != json!(true) {
            eprintln!();
            return Ok(s);
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

pub async fn vision(c: &Client, action: VisionAction) -> Res<()> {
    let vcols: &[&str] = &[];
    match action {
        VisionAction::Index {
            concurrency,
            force,
            wait,
        } => {
            let s = c
                .post(
                    "/vision/index",
                    compact(json!({ "force": force, "concurrency": concurrency })),
                )
                .await?;
            let s = if wait {
                follow(c, "/vision/status", None, "vision").await?
            } else {
                s
            };
            c.print(&s, vcols)
        }
        VisionAction::Status => c.print(&c.get("/vision/status").await?, vcols),
        VisionAction::Pause => c.print(&c.post_empty("/vision/pause").await?, vcols),
        VisionAction::Resume => c.print(&c.post_empty("/vision/resume").await?, vcols),
        VisionAction::Prioritize {
            trip,
            album,
            assets,
        } => c.print(
            &c.post(
                "/vision/prioritize",
                compact(
                    json!({ "trip_folder": trip, "album_id": album, "asset_ids": csv(&assets) }),
                ),
            )
            .await?,
            &[],
        ),
        VisionAction::Entities { kind } => {
            let q: Vec<(String, String)> =
                kind.map(|k| ("kind".to_string(), k)).into_iter().collect();
            c.print(
                &c.get_q("/entities", &q).await?,
                &["id", "kind", "name", "asset_count", "hidden"],
            )
        }
        VisionAction::Rename {
            entity_id,
            name,
            hide,
            unhide,
        } => {
            let hidden = if hide {
                Some(true)
            } else if unhide {
                Some(false)
            } else {
                None
            };
            c.print(
                &c.call(
                    Method::PATCH,
                    &format!("/entities/{entity_id}"),
                    Some(compact(json!({ "name": name, "hidden": hidden }))),
                )
                .await?,
                &[],
            )
        }
        VisionAction::Merge {
            source_id,
            target_id,
        } => c.print(
            &c.post_empty(&format!("/entities/{source_id}/merge/{target_id}"))
                .await?,
            &[],
        ),
        VisionAction::Recluster { kind, threshold } => c.print(
            &c.post(
                "/entities/recluster",
                compact(json!({ "kind": kind, "threshold": threshold })),
            )
            .await?,
            &["id", "kind", "name", "asset_count"],
        ),
    }
    Ok(())
}

pub async fn prewarm(c: &Client, action: PrewarmAction) -> Res<()> {
    match action {
        PrewarmAction::Thumbs {
            vault,
            size,
            concurrency,
            force,
            wait,
        } => {
            let s = c
                .post(
                    "/prewarm/thumbs",
                    compact(json!({ "vault_id": vault, "size": size, "concurrency": concurrency, "force": force })),
                )
                .await?;
            let s = if wait {
                follow(c, "/prewarm/status", Some("thumbs"), "thumbs").await?
            } else {
                s
            };
            c.print(&s, &[])
        }
        PrewarmAction::Videos {
            vault,
            concurrency,
            force,
            wait,
        } => {
            let s = c
                .post(
                    "/prewarm/videos",
                    compact(
                        json!({ "vault_id": vault, "concurrency": concurrency, "force": force }),
                    ),
                )
                .await?;
            let s = if wait {
                follow(c, "/prewarm/status", Some("videos"), "videos").await?
            } else {
                s
            };
            c.print(&s, &[])
        }
        PrewarmAction::Status => c.print(&c.get("/prewarm/status").await?, &[]),
        PrewarmAction::Pause => c.print(&c.post_empty("/prewarm/pause").await?, &[]),
        PrewarmAction::Resume => c.print(&c.post_empty("/prewarm/resume").await?, &[]),
        PrewarmAction::Cancel => c.print(&c.post_empty("/prewarm/cancel").await?, &[]),
    }
    Ok(())
}

pub async fn darkroom(c: &Client, action: DarkroomAction) -> Res<()> {
    match action {
        DarkroomAction::Stocks => {
            let m = c.get("/darkroom/manifest").await?;
            c.print(&m["darkroom"]["film_stocks"], &["id", "name"])
        }
        DarkroomAction::Papers => {
            let m = c.get("/darkroom/manifest").await?;
            c.print(&m["darkroom"]["print_papers"], &["id", "name"])
        }
        DarkroomAction::Luts => {
            let v = c.get("/luts").await?;
            c.print(v.get("luts").unwrap_or(&v), &["id", "name", "size"])
        }
        DarkroomAction::UploadLut { file } => {
            let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            let name = file
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "lut.cube".into());
            let form = reqwest::multipart::Form::new().part(
                "file",
                reqwest::multipart::Part::bytes(bytes).file_name(name),
            );
            c.print(&c.multipart("/luts", form).await?, &[])
        }
        DarkroomAction::DeleteLut { name } => {
            c.print(&c.delete(&format!("/luts/{name}")).await?, &[])
        }
        DarkroomAction::Render {
            asset_id,
            stages,
            max_dim,
            output,
        } => {
            let body = compact(
                json!({ "asset_id": asset_id, "stages": opt_json(&stages)?, "mode": "preview", "max_dim": max_dim }),
            );
            let (bytes, ct) = c
                .bytes(Method::POST, "/darkroom/pipeline", &[], Some(body))
                .await?;
            save(output, &format!("{asset_id}-preview"), &bytes, &ct, c)?
        }
        DarkroomAction::Export {
            asset_id,
            stages,
            format,
            output,
        } => {
            let body = compact(
                json!({ "asset_id": asset_id, "stages": opt_json(&stages)?, "mode": "export", "format": format }),
            );
            let (bytes, ct) = c
                .bytes(Method::POST, "/darkroom/pipeline", &[], Some(body))
                .await?;
            save(output, &format!("{asset_id}-export"), &bytes, &ct, c)?
        }
        DarkroomAction::BakeLut {
            stages,
            size,
            output,
        } => {
            let body = json!({ "stages": json_arg(&stages)?, "format": "cube", "size": size });
            let (bytes, _) = c
                .bytes(Method::POST, "/darkroom/bake-lut", &[], Some(body))
                .await?;
            save(
                Some(output.unwrap_or_else(|| "mora.cube".into())),
                "",
                &bytes,
                "text/plain",
                c,
            )?
        }
        DarkroomAction::ContactSheet {
            mode,
            asset,
            assets,
            album,
            trip,
            vault,
            stocks,
            stages,
            title,
            output,
        } => {
            let body = compact(json!({
                "mode": mode, "asset_id": asset, "asset_ids": csv(&assets), "album_id": album,
                "trip_folder": trip, "vault_id": vault, "stocks": csv(&stocks),
                "stages": opt_json(&stages)?, "title": title,
            }));
            let (bytes, ct) = c
                .bytes(Method::POST, "/darkroom/contact-sheet", &[], Some(body))
                .await?;
            save(output, "contact-sheet", &bytes, &ct, c)?
        }
    }
    Ok(())
}

fn curate_body(s: CurateScope) -> Value {
    compact(json!({
        "vault_id": s.vault, "trip_folder": s.trip, "album_id": s.album,
        "asset_ids": csv(&s.assets), "instruction": s.instruction, "limit": s.limit,
    }))
}

pub async fn ai(c: &Client, action: AiAction) -> Res<()> {
    match action {
        AiAction::Config => c.print(&c.get("/ai/config").await?, &[]),
        AiAction::SetConfig { provider, model, base_url, api_key } => c.print(
            &c.call(
                Method::PUT,
                "/ai/config",
                Some(compact(json!({ "provider": provider, "model": model, "base_url": base_url, "api_key": api_key }))),
            )
            .await?,
            &[],
        ),
        AiAction::Estimate(s) => c.print(&c.post("/ai/curate/estimate", curate_body(s)).await?, &[]),
        AiAction::Curate(s) => c.print(&c.post("/ai/curate", curate_body(s)).await?, &[]),
        AiAction::Ask { message, vault, trip, assets } => {
            let body = compact(json!({
                "message": message.join(" "), "vault_id": vault, "trip_folder": trip,
                "selected_asset_ids": csv(&assets),
            }));
            ask(c, body).await?
        }
        AiAction::Tools { call: Some(name), args } => {
            let args = opt_json(&args)?.unwrap_or_else(|| json!({}));
            c.print(&c.post(&format!("/ai/tools/{name}"), json!({ "args": args })).await?, &[])
        }
        AiAction::Tools { call: None, .. } => c.print(&c.get("/ai/tools").await?, &["name", "description"]),
        AiAction::Reviews { status } => {
            let q: Vec<(String, String)> = status.map(|s| ("status".to_string(), s)).into_iter().collect();
            c.print(&c.get_q("/reviews", &q).await?, &["id", "kind", "status", "confidence", "rationale"])
        }
        AiAction::Approve { proposal_id } => c.print(
            &c.post(&format!("/reviews/{proposal_id}/resolve"), json!({ "approve": true })).await?,
            &[],
        ),
        AiAction::Reject { proposal_id } => c.print(
            &c.post(&format!("/reviews/{proposal_id}/resolve"), json!({ "approve": false })).await?,
            &[],
        ),
    }
    Ok(())
}

/// Stream `POST /ai/assistant` (SSE): text to stdout, tool activity to stderr.
async fn ask(c: &Client, body: Value) -> Res<()> {
    use std::io::Write;
    let mut resp = c
        .send(Method::POST, "/ai/assistant", &[], Some(&body))
        .await?;
    let mut buf = String::new();
    let mut events = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        buf.push_str(&String::from_utf8_lossy(&chunk));
        while let Some(i) = buf.find("\n\n") {
            let frame: String = buf.drain(..i + 2).collect();
            let data: String = frame
                .lines()
                .filter_map(|l| l.strip_prefix("data:"))
                .map(str::trim_start)
                .collect::<Vec<_>>()
                .join("\n");
            let Ok(ev) = serde_json::from_str::<Value>(&data) else {
                continue;
            };
            if c.json {
                events.push(ev.clone());
            } else {
                match ev["type"].as_str() {
                    Some("text") => {
                        print!("{}", ev["content"].as_str().unwrap_or(""));
                        let _ = std::io::stdout().flush();
                    }
                    Some("tool_start") => eprintln!("· {} …", ev["tool"].as_str().unwrap_or("")),
                    Some("tool_done") => eprintln!("· {}", ev["summary"].as_str().unwrap_or("")),
                    _ => {}
                }
            }
            if ev["type"] == "done" {
                if c.json {
                    c.print(&json!(events), &[]);
                } else {
                    println!();
                }
                return Ok(());
            }
        }
    }
    if c.json {
        c.print(&json!(events), &[]);
    }
    Ok(())
}

pub async fn share(c: &Client, action: ShareAction) -> Res<()> {
    match action {
        ShareAction::List => {
            let mut v = c.get("/share-links").await?;
            for l in v.as_array_mut().into_iter().flatten() {
                if let Some(t) = l["token"].as_str() {
                    l["url"] = json!(format!("{}/share/{t}", c.base));
                }
            }
            c.print(
                &v,
                &["id", "title", "album_id", "asset_id", "expires_at", "url"],
            )
        }
        ShareAction::Create {
            album,
            asset,
            title,
            days,
            no_download,
        } => share_create(c, album, asset, title, days, no_download).await?,
        ShareAction::Revoke { id } => c.print(&c.delete(&format!("/share-links/{id}")).await?, &[]),
    }
    Ok(())
}

pub async fn backup(c: &Client, action: BackupAction) -> Res<()> {
    match action {
        BackupAction::Status => c.print(&c.get("/vault-backup/status").await?, &[]),
        BackupAction::Config {
            endpoint: None,
            bucket: None,
            ..
        } => c.print(&c.get("/vault-backup/config").await?, &[]),
        BackupAction::Config {
            endpoint,
            bucket,
            region,
            access_key_id,
            secret_access_key,
            prefix,
            storage_class,
        } => {
            let (Some(endpoint), Some(bucket), Some(key)) = (endpoint, bucket, access_key_id)
            else {
                return Err(
                    "setting the target needs --endpoint, --bucket and --access-key-id".into(),
                );
            };
            c.print(
                &c.call(
                    Method::PUT,
                    "/vault-backup/config",
                    Some(compact(json!({
                        "endpoint_url": endpoint, "bucket": bucket, "region": region,
                        "access_key_id": key, "secret_access_key": secret_access_key,
                        "prefix": prefix, "storage_class": storage_class,
                    }))),
                )
                .await?,
                &[],
            )
        }
        BackupAction::InitKey { import_key } => c.print(
            &c.post(
                "/vault-backup/init-key",
                compact(json!({ "import_key": import_key })),
            )
            .await?,
            &[],
        ),
        BackupAction::Sync => c.print(&c.post_empty("/vault-backup/sync").await?, &[]),
        BackupAction::Drill => c.print(&c.post_empty("/vault-backup/drill").await?, &[]),
    }
    Ok(())
}

pub async fn link(c: &Client, action: LinkAction) -> Res<()> {
    match action {
        LinkAction::Status => c.print(&c.get("/cloud/link/status").await?, &[]),
        LinkAction::Connect {
            slug,
            relay_url,
            api_key,
        } => c.print(
            &c.post(
                "/cloud/link/connect",
                compact(json!({ "slug": slug, "relay_url": relay_url, "api_key": api_key })),
            )
            .await?,
            &[],
        ),
        LinkAction::Disconnect => c.print(&c.post_empty("/cloud/link/disconnect").await?, &[]),
    }
    Ok(())
}

fn print_plugins_local(db: &Path) -> Res<()> {
    let store = MoraDb::open(db)?;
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
    Ok(())
}

pub async fn plugin(g: &GlobalArgs, action: PluginAction) -> Res<()> {
    if let PluginAction::List { db: Some(db) } = &action {
        return print_plugins_local(db);
    }
    let c = Client::new(g)?;
    let cols = &[
        "manifest.id",
        "manifest.version",
        "enabled",
        "manifest.capabilities",
        "last_seen_at",
    ];
    match action {
        PluginAction::List { .. } => c.print(&c.get("/plugins").await?, cols),
        PluginAction::Get { plugin_id } => {
            c.print(&c.get(&format!("/plugins/{plugin_id}")).await?, &[])
        }
        PluginAction::Enable { plugin_id } => c.print(
            &c.call(
                Method::PATCH,
                &format!("/plugins/{plugin_id}"),
                Some(json!({ "enabled": true })),
            )
            .await?,
            &[],
        ),
        PluginAction::Disable { plugin_id } => c.print(
            &c.call(
                Method::PATCH,
                &format!("/plugins/{plugin_id}"),
                Some(json!({ "enabled": false })),
            )
            .await?,
            &[],
        ),
        PluginAction::Config { plugin_id, config } => c.print(
            &c.call(
                Method::PATCH,
                &format!("/plugins/{plugin_id}"),
                Some(json!({ "config_json": json_arg(&config)? })),
            )
            .await?,
            &[],
        ),
    }
    Ok(())
}

pub async fn nodes(c: &Client, action: NodesAction) -> Res<()> {
    match action {
        NodesAction::List => c.print(
            &c.get("/compute/nodes").await?,
            &[
                "id",
                "name",
                "endpoint_url",
                "priority",
                "enabled",
                "online",
                "latency_ms",
            ],
        ),
        NodesAction::Add {
            name,
            endpoint_url,
            priority,
        } => c.print(
            &c.post(
                "/compute/nodes",
                json!({ "name": name, "endpoint_url": endpoint_url, "priority": priority }),
            )
            .await?,
            &[],
        ),
        NodesAction::Remove { node_id } => {
            c.print(&c.delete(&format!("/compute/nodes/{node_id}")).await?, &[])
        }
    }
    Ok(())
}

/// `mora api METHOD PATH [--data JSON] [--query K=V]… [-o FILE]`
pub async fn api(
    c: &Client,
    method: String,
    path: String,
    data: Option<String>,
    query: Vec<String>,
    output: Option<PathBuf>,
) -> Res<()> {
    let method = Method::from_bytes(method.to_uppercase().as_bytes())
        .map_err(|_| format!("invalid HTTP method {method}"))?;
    let query: Vec<(String, String)> = query
        .iter()
        .map(|kv| {
            kv.split_once('=')
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .ok_or_else(|| format!("--query expects K=V, got {kv}"))
        })
        .collect::<Result<_, _>>()?;
    let body = data.as_deref().map(json_arg).transpose()?;
    let (bytes, ct) = c.bytes(method, &path, &query, body).await?;
    if let Some(out) = output {
        return save(Some(out), "", &bytes, &ct, c);
    }
    if ct.starts_with("application/json") {
        let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if c.json {
            c.print(&v, &[]);
        } else {
            println!("{}", serde_json::to_string_pretty(&v)?);
        }
    } else if ct.starts_with("text/") {
        print!("{}", String::from_utf8_lossy(&bytes));
    } else {
        return Err(format!(
            "binary response ({ct}, {} bytes): pass -o FILE to save it",
            bytes.len()
        )
        .into());
    }
    Ok(())
}
