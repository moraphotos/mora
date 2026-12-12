//! In-process tool registry shared by `mora mcp` and the Web ⌘K assistant.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use mora_core::{Asset, MoraDb, MoraError, Result, SearchHit, stack};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::media::{self, ContactSheetRequest, Gpu};

/// Who is acting and what they are looking at.
#[derive(Clone)]
pub struct ToolContext {
    pub gpu: Gpu,
    pub actor_user_id: String,
    pub vault_id: Option<String>,
    pub selected_asset_ids: Vec<String>,
    pub trip_folder: Option<String>,
}

impl ToolContext {
    fn db(&self) -> &MoraDb {
        &self.gpu.db
    }
}

pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: Value,
}

fn def(name: &'static str, description: &'static str, properties: Value) -> ToolDef {
    ToolDef {
        name,
        description,
        schema: json!({ "type": "object", "properties": properties }),
    }
}

pub fn definitions() -> Vec<ToolDef> {
    let ids = json!({ "type": "array", "items": { "type": "string" } });
    vec![
        def(
            "search_photos",
            "Find photos (stack covers) by meaning, text, EXIF and filters. Empty query + filters lists matches.",
            json!({
                "query": { "type": "string", "description": "Natural language or keywords, any language" },
                "trip_folder": { "type": "string", "description": "Trip folder such as 2024NZ" },
                "camera": { "type": "string" },
                "favorites_only": { "type": "boolean" },
                "orientation": { "type": "string", "enum": ["portrait", "landscape"] },
                "limit": { "type": "integer", "description": "Default 24, max 200" }
            }),
        ),
        def(
            "list_trips_and_albums",
            "List trip folders (with photo counts and date range) and albums",
            json!({}),
        ),
        def(
            "create_album",
            "Create an album from photo ids (defaults to the current selection)",
            json!({
                "title": { "type": "string" },
                "asset_ids": ids,
                "description": { "type": "string" }
            }),
        ),
        def(
            "apply_film_recipe",
            "Develop photos with a SpektraFilm stock or multi-stage recipe. Targets: asset_ids, album_id, trip_folder, else the selection.",
            json!({
                "stock": { "type": "string", "description": "e.g. kodak_portra_400" },
                "stages": { "type": "array", "description": "Full multi-stage pipeline (overrides stock)" },
                "asset_ids": ids,
                "trip_folder": { "type": "string" },
                "album_id": { "type": "string" },
                "create_virtual_copy": { "type": "boolean", "description": "Add a virtual copy per stack instead of replacing the active recipe (default true)" },
                "name": { "type": "string" }
            }),
        ),
        def(
            "render_contact_sheet",
            "Render a 35mm contact sheet: `roll` = many photos × one stock, `stock_compare` = one photo × several stocks. Returns an image URL.",
            json!({
                "mode": { "type": "string", "enum": ["roll", "stock_compare"] },
                "asset_ids": ids,
                "trip_folder": { "type": "string" },
                "album_id": { "type": "string" },
                "stock": { "type": "string", "description": "roll: the film stock" },
                "stocks": { "type": "array", "items": { "type": "string" }, "description": "stock_compare: stocks to compare" },
                "title": { "type": "string" }
            }),
        ),
        def(
            "create_share_link",
            "Share an album or one photo by public link. Call WITHOUT confirm first: it returns a preview the user confirms.",
            json!({
                "album_id": { "type": "string" },
                "asset_id": { "type": "string" },
                "expires_days": { "type": "integer", "description": "Default 7" },
                "confirm": { "type": "boolean" }
            }),
        ),
        def(
            "get_library_stats",
            "Library totals, vaults, indexing and review-inbox counts",
            json!({}),
        ),
    ]
}

/// OpenAI-style function list for the assistant.
pub fn definitions_json() -> Vec<(String, String, Value)> {
    definitions()
        .into_iter()
        .map(|d| (d.name.to_string(), d.description.to_string(), d.schema))
        .collect()
}

pub async fn call(ctx: &ToolContext, name: &str, args: &Value) -> Result<Value> {
    match name {
        "search_photos" => search_photos(ctx, args).await,
        "list_trips_and_albums" => list_trips_and_albums(ctx),
        "create_album" => create_album(ctx, args),
        "apply_film_recipe" => apply_film_recipe(ctx, args),
        "render_contact_sheet" => render_contact_sheet(ctx, args).await,
        "create_share_link" => create_share_link(ctx, args),
        "get_library_stats" => library_stats(ctx),
        other => Err(MoraError::BadRequest(format!("unknown tool: {other}"))),
    }
}

/// One-line, human-readable result for the assistant's tool chips.
pub fn summarize(name: &str, r: &Value) -> String {
    let n = |k: &str| r.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
    let s = |k: &str| r.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    match name {
        "search_photos" => format!("Found {} photos", n("count")),
        "list_trips_and_albums" => format!(
            "{} trips · {} albums",
            r["trips"].as_array().map_or(0, |a| a.len()),
            r["albums"].as_array().map_or(0, |a| a.len())
        ),
        "create_album" => format!("Created album “{}” ({} photos)", s("title"), n("count")),
        "apply_film_recipe" => format!("Developed {} photos with {}", n("applied"), s("stock")),
        "render_contact_sheet" => format!("Contact sheet ready ({} frames)", n("frames")),
        "create_share_link" if r.get("preview").is_some() => {
            format!("Confirm sharing: {}", s("scope_summary"))
        }
        "create_share_link" => "Share link created".into(),
        "get_library_stats" => format!("{} photos in library", r["stats"]["active_assets"]),
        _ => "Done".into(),
    }
}

fn arg_str<'a>(args: &'a Value, k: &str) -> Option<&'a str> {
    args.get(k)
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
}

fn arg_ids(args: &Value, k: &str) -> Vec<String> {
    args.get(k)
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// Compact asset view (keeps LLM context small).
pub fn brief(a: &Asset) -> Value {
    json!({
        "id": a.id,
        "trip": a.trip_folder,
        "file": stack::file_name(&a.rel_path),
        "taken_at": a.taken_at,
        "camera": a.camera_model,
        "caption": a.caption,
        "width": a.width,
        "height": a.height,
        "favorite": a.is_favorite,
        "aesthetic_score": a.aesthetic_score,
        "thumb_url": format!("/api/v1/assets/{}/thumb", a.id),
    })
}

/// Explicit ids > album > trip > single id > the user's selection > the trip in view.
fn targets(ctx: &ToolContext, args: &Value) -> Result<Vec<String>> {
    let ids = arg_ids(args, "asset_ids");
    if !ids.is_empty() {
        return Ok(ids);
    }
    if let Some(album) = arg_str(args, "album_id") {
        return Ok(ctx
            .db()
            .list_album_assets(album)?
            .into_iter()
            .map(|a| a.id)
            .collect());
    }
    let vault = arg_str(args, "vault_id").or(ctx.vault_id.as_deref());
    if let Some(trip) = arg_str(args, "trip_folder") {
        return ctx.db().trip_cover_ids(trip, vault);
    }
    if let Some(id) = arg_str(args, "asset_id") {
        return Ok(vec![id.to_string()]);
    }
    if !ctx.selected_asset_ids.is_empty() {
        return Ok(ctx.selected_asset_ids.clone());
    }
    if let Some(trip) = &ctx.trip_folder {
        return ctx.db().trip_cover_ids(trip, vault);
    }
    Err(MoraError::BadRequest(
        "no photos to act on: give asset_ids, album_id or trip_folder, or select photos".into(),
    ))
}

// ---------------------------------------------------------------------------
// Hybrid search (also backs `GET /api/v1/search`)
// ---------------------------------------------------------------------------

#[derive(Deserialize, Default, Clone)]
pub struct SearchParams {
    #[serde(default, alias = "query")]
    pub q: String,
    pub camera: Option<String>,
    pub tag: Option<String>,
    pub vault_id: Option<String>,
    pub year: Option<String>,
    #[serde(default, alias = "favorites_only")]
    pub favorite: bool,
    #[serde(default)]
    pub has_recipe: bool,
    pub trip_folder: Option<String>,
    /// `portrait` | `landscape`
    pub orientation: Option<String>,
    /// Person / pet: entity id or (case-insensitive) name.
    pub entity: Option<String>,
    #[serde(default = "default_search_limit")]
    pub limit: usize,
    /// Readable vaults (set by the server for the caller); `None` = all.
    #[serde(skip)]
    pub vault_ids: Option<HashSet<String>>,
}

fn default_search_limit() -> usize {
    60
}

/// Semantic (SigLIP) + lexical (tags, OCR, captions, paths, names) + EXIF filters, on stack covers.
pub async fn search_hits(gpu: &Gpu, q: &SearchParams) -> Result<Vec<SearchHit>> {
    let db = &gpu.db;
    let start = Instant::now();
    let all_assets = db.search_covers()?;
    let assets_us = start.elapsed().as_micros();
    let query_str = q.q.trim();
    let mut lexical_hits = HashSet::new();
    let mut semantic_scores = HashMap::new();
    let (mut stack_us, mut lexical_us, mut embed_us, mut score_us) = (0, 0, 0, 0);
    if !query_str.is_empty() {
        // Scores are stored per layer; fold them onto stacks so covers match.
        let start = Instant::now();
        let stack_of = db.search_stack_map()?;
        stack_us = start.elapsed().as_micros();

        let start = Instant::now();
        lexical_hits.extend(
            db.search_lexical_ids(query_str)?
                .into_iter()
                .filter_map(|id| stack_of.get(&id).cloned()),
        );
        lexical_us = start.elapsed().as_micros();

        let start = Instant::now();
        let embedding = media::embed_text_with_gpu(gpu, query_str).await;
        embed_us = start.elapsed().as_micros();
        if let Some(vec) = embedding {
            let start = Instant::now();
            let scores = db.score_semantic_embeddings(&vec)?;
            score_us = start.elapsed().as_micros();
            semantic_scores.reserve(scores.len());
            for (id, score) in scores {
                if let Some(sid) = stack_of.get(&id) {
                    let e = semantic_scores.entry(sid.clone()).or_insert(score);
                    *e = e.max(score);
                }
            }
        }
    }
    tracing::debug!(
        assets_us,
        stack_us,
        lexical_us,
        embed_us,
        score_us,
        "hybrid search"
    );
    let max_sem = semantic_scores.values().copied().fold(0.0f32, f32::max);
    let some = |o: &Option<String>| o.clone().filter(|s| !s.trim().is_empty());
    let (camera, tag, year, trip, orientation) = (
        some(&q.camera).map(|c| c.to_lowercase()),
        some(&q.tag),
        some(&q.year),
        some(&q.trip_folder),
        some(&q.orientation),
    );
    let q_lower = query_str.to_lowercase();
    let entity_stacks: Option<HashSet<String>> = match some(&q.entity) {
        Some(e) => {
            let ids: Vec<String> = db
                .list_entities(None)?
                .into_iter()
                .filter(|c| {
                    c.id == e
                        || c.name
                            .as_deref()
                            .is_some_and(|n| n.eq_ignore_ascii_case(&e))
                })
                .map(|c| c.id)
                .collect();
            let mut stacks = HashSet::new();
            for id in ids {
                stacks.extend(db.list_entity_assets(&id)?.into_iter().map(|a| a.stack_id));
            }
            Some(stacks)
        }
        None => None,
    };

    let limit = q.limit.clamp(1, 200);
    let mut candidates = Vec::new();
    for (index, asset) in all_assets.iter().enumerate() {
        if (q.favorite && !asset.is_favorite) || (!q.favorite && asset.is_archived) {
            continue;
        }
        if q.vault_id.as_ref().is_some_and(|v| v != &asset.vault_id) {
            continue;
        }
        if q.vault_ids
            .as_ref()
            .is_some_and(|v| !v.contains(&asset.vault_id))
        {
            continue;
        }
        if entity_stacks
            .as_ref()
            .is_some_and(|s| !s.contains(&asset.stack_id))
        {
            continue;
        }
        if let Some(cam) = &camera {
            let model = asset.camera_model.as_deref().unwrap_or("").to_lowercase();
            let make = asset.camera_make.as_deref().unwrap_or("").to_lowercase();
            if !model.contains(cam.as_str()) && !make.contains(cam.as_str()) {
                continue;
            }
        }
        if let Some(tag) = &tag
            && !asset.tags.iter().any(|t| t.eq_ignore_ascii_case(tag))
        {
            continue;
        }
        if let Some(yr) = &year
            && !asset
                .taken_at
                .unwrap_or(asset.created_at)
                .to_rfc3339()
                .starts_with(yr.as_str())
        {
            continue;
        }
        if let Some(trip) = &trip
            && !asset.trip_folder.eq_ignore_ascii_case(trip)
        {
            continue;
        }
        if let Some(o) = &orientation {
            let (w, h) = (asset.width.unwrap_or(0), asset.height.unwrap_or(0));
            let ok = match o.as_str() {
                "portrait" => h > w,
                "landscape" => w > h,
                _ => true,
            };
            if !ok {
                continue;
            }
        }
        if q.has_recipe && !asset.has_recipe {
            continue;
        }
        if query_str.is_empty() {
            candidates.push((index, 1.0, 0.0));
            if candidates.len() == limit {
                break;
            }
            continue;
        }
        let is_lex = lexical_hits.contains(&asset.stack_id);
        let sem = semantic_scores.get(&asset.stack_id).copied().unwrap_or(0.0);
        if is_lex || sem >= (max_sem - 0.05).max(0.065) {
            let combined = (sem as f64) + if is_lex { 0.35 } else { 0.0 };
            candidates.push((index, (combined * 1000.0).round() / 1000.0, sem));
        }
    }

    // Break rounded-score ties by timeline position, as the stable sort did.
    if !query_str.is_empty() {
        let rank = |a: &(usize, f64, f32), b: &(usize, f64, f32)| {
            b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0))
        };
        if candidates.len() > limit {
            candidates.select_nth_unstable_by(limit, rank);
            candidates.truncate(limit);
        }
        candidates.sort_unstable_by(rank);
    }

    let mut hits = Vec::with_capacity(candidates.len());
    for (index, score, sem) in candidates {
        let asset = all_assets[index].clone();
        if query_str.is_empty() {
            hits.push(SearchHit {
                asset,
                score,
                match_reasons: vec!["filter".into()],
            });
            continue;
        }
        let mut reasons = Vec::new();
        if !asset.ocr_text.is_empty() && asset.ocr_text.to_lowercase().contains(&q_lower) {
            reasons.push("ocr".into());
        }
        if asset.tags.iter().any(|t| t.contains(&q_lower)) {
            reasons.push("tag".into());
        }
        if asset.rel_path.to_lowercase().contains(&q_lower)
            || asset.caption.to_lowercase().contains(&q_lower)
        {
            reasons.push("metadata".into());
        }
        if sem >= (max_sem - 0.045).max(0.06) && sem > 0.05 {
            reasons.push(format!("semantic {:.0}%", (sem * 100.0).clamp(0.0, 99.0)));
        }
        hits.push(SearchHit {
            asset,
            score,
            match_reasons: reasons,
        });
    }
    Ok(hits)
}

// ---------------------------------------------------------------------------
// Tools
// ---------------------------------------------------------------------------

async fn search_photos(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let mut params: SearchParams = serde_json::from_value(args.clone())?;
    if args.get("limit").is_none() {
        params.limit = 24;
    }
    if params.vault_id.is_none() {
        params.vault_id = ctx.vault_id.clone();
    }
    let hits = search_hits(&ctx.gpu, &params).await?;
    let results: Vec<Value> = hits
        .iter()
        .map(|h| {
            let mut b = brief(&h.asset);
            b["score"] = json!(h.score);
            b["match"] = json!(h.match_reasons);
            b
        })
        .collect();
    Ok(json!({
        "count": results.len(),
        "asset_ids": hits.iter().map(|h| h.asset.id.clone()).collect::<Vec<_>>(),
        "results": results,
    }))
}

/// Trip folders by most recent photo, with counts and date range.
pub fn trip_summaries(db: &MoraDb, vault_id: Option<&str>) -> Result<Vec<Value>> {
    let mut trips: HashMap<String, (i64, String, String)> = HashMap::new();
    for a in db.list_timeline_assets(vault_id, false, false, false, false, true)? {
        if a.trip_folder.is_empty() {
            continue;
        }
        let ts = a.taken_at.unwrap_or(a.created_at).to_rfc3339();
        let e = trips
            .entry(a.trip_folder.clone())
            .or_insert((0, ts.clone(), ts.clone()));
        e.0 += 1;
        if ts < e.1 {
            e.1 = ts.clone();
        }
        if ts > e.2 {
            e.2 = ts;
        }
    }
    let mut out: Vec<(String, (i64, String, String))> = trips.into_iter().collect();
    out.sort_by(|a, b| b.1.2.cmp(&a.1.2));
    Ok(out
        .into_iter()
        .map(|(trip, (count, first, last))| {
            json!({ "trip_folder": trip, "count": count, "first": &first[..10], "last": &last[..10] })
        })
        .collect())
}

fn list_trips_and_albums(ctx: &ToolContext) -> Result<Value> {
    let albums: Vec<Value> = ctx
        .db()
        .list_albums()?
        .into_iter()
        .filter(|a| ctx.vault_id.is_none() || a.vault_id == ctx.vault_id)
        .map(|a| json!({ "id": a.id, "title": a.title, "count": a.asset_count, "cover_asset_id": a.cover_asset_id }))
        .collect();
    Ok(json!({
        "trips": trip_summaries(ctx.db(), ctx.vault_id.as_deref())?,
        "albums": albums,
    }))
}

fn create_album(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let title =
        arg_str(args, "title").ok_or_else(|| MoraError::BadRequest("title is required".into()))?;
    let mut ids = arg_ids(args, "asset_ids");
    if ids.is_empty() {
        ids = ctx.selected_asset_ids.clone();
    }
    let album = ctx.db().create_album(
        title,
        arg_str(args, "description").unwrap_or(""),
        ctx.vault_id.clone(),
        &ctx.actor_user_id,
        &ids,
    )?;
    Ok(json!({ "album_id": album.id, "title": album.title, "count": album.asset_count }))
}

fn stock_stages(stock: &str) -> Value {
    json!([{ "plugin": "spektrafilm", "params": { "film_stock": stock } }])
}

fn apply_film_recipe(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let db = ctx.db();
    let stock = arg_str(args, "stock").unwrap_or("kodak_portra_400");
    let stages = args
        .get("stages")
        .filter(|v| v.is_array())
        .cloned()
        .unwrap_or_else(|| stock_stages(stock));
    let name = arg_str(args, "name")
        .map(String::from)
        .unwrap_or_else(|| format!("Film · {stock}"));
    let seed = args
        .get("grain_seed")
        .and_then(|v| v.as_i64())
        .unwrap_or(42);
    let as_copy = args
        .get("create_virtual_copy")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let targets = targets(ctx, args)?;
    let mut applied = 0;
    let mut copies = Vec::new();
    let mut errors = Vec::new();
    for id in &targets {
        let res = if as_copy {
            db.get_asset(id)
                .and_then(|a| db.darkroom_source(&a.stack_id))
                .and_then(|src| {
                    db.create_virtual_copy(&src.id, &name, stages.clone(), seed, &ctx.actor_user_id)
                })
                .map(|a| copies.push(a.id))
        } else {
            db.save_recipe_full(
                id,
                &name,
                vec![],
                stages.clone(),
                seed,
                &ctx.actor_user_id,
                true,
            )
            .map(|_| ())
        };
        match res {
            Ok(()) => applied += 1,
            Err(e) => errors.push(json!({ "asset_id": id, "error": e.to_string() })),
        }
    }
    Ok(json!({
        "stock": stock,
        "targets": targets.len(),
        "applied": applied,
        "virtual_copies": copies,
        "errors": errors,
    }))
}

async fn render_contact_sheet(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let mode = arg_str(args, "mode").unwrap_or("roll").to_string();
    let ids = targets(ctx, args)?;
    let mut req = ContactSheetRequest {
        mode: mode.clone(),
        ..Default::default()
    };
    if mode == "stock_compare" {
        req.asset_id = ids.first().cloned();
        req.stocks = args
            .get("stocks")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
    } else {
        req.asset_ids = ids.clone();
        req.stages = Some(
            args.get("stages")
                .filter(|v| v.is_array())
                .cloned()
                .unwrap_or_else(|| {
                    stock_stages(arg_str(args, "stock").unwrap_or("kodak_portra_400"))
                }),
        );
    }
    for k in ["title", "columns"] {
        if let Some(v) = args.get(k) {
            req.extra.insert(k.into(), v.clone());
        }
    }
    let reply = media::render_contact_sheet(&ctx.gpu, &req).await?;
    let ext = match reply.content_type.as_str() {
        "image/png" => "png",
        "image/webp" => "webp",
        "application/pdf" => "pdf",
        _ => "jpg",
    };
    let file = format!("contact-sheet-{}.{ext}", uuid::Uuid::now_v7().simple());
    let path = ctx.gpu.cache_dir.join("exports").join(&file);
    let write = |p: &std::path::Path| {
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(p, &reply.bytes)
            .map_err(|e| MoraError::BadRequest(format!("cannot write {}: {e}", p.display())))
    };
    write(&path)?;
    let mut out = json!({
        "url": format!("/api/v1/cache/{file}"),
        "path": path.display().to_string(),
        "content_type": reply.content_type,
        "bytes": reply.bytes.len(),
        "frames": if mode == "stock_compare" { 1 } else { ids.len() },
    });
    // MCP callers may ask for a copy somewhere specific.
    if let Some(p) = arg_str(args, "output_path") {
        write(std::path::Path::new(p))?;
        out["path"] = json!(p);
    }
    Ok(out)
}

fn create_share_link(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let db = ctx.db();
    let expires_days = args
        .get("expires_days")
        .and_then(|v| v.as_i64())
        .unwrap_or(7)
        .max(1);
    let (album_id, asset_id, title, count) = if let Some(album) = arg_str(args, "album_id") {
        let a = db.get_album(album)?;
        (Some(a.id), None, a.title, a.asset_count)
    } else {
        let id = arg_str(args, "asset_id").map(String::from).or_else(|| {
            (ctx.selected_asset_ids.len() == 1).then(|| ctx.selected_asset_ids[0].clone())
        });
        let Some(id) = id else {
            return Err(MoraError::BadRequest(
                "share an album_id or one asset_id (create_album first for several photos)".into(),
            ));
        };
        let a = db.get_asset(&id)?;
        (
            None,
            Some(a.id),
            stack::file_name(&a.rel_path).to_string(),
            1,
        )
    };
    let scope_summary = match &album_id {
        Some(_) => format!("Album “{title}” · {count} photos · {expires_days} days"),
        None => format!("Photo {title} · {expires_days} days"),
    };
    if args.get("confirm").and_then(|v| v.as_bool()) != Some(true) {
        return Ok(json!({
            "preview": true,
            "scope_summary": scope_summary,
            "count": count,
            "expires_days": expires_days,
            "album_id": album_id,
            "asset_id": asset_id,
        }));
    }
    let link = db.create_shared_link(
        &title,
        album_id,
        asset_id,
        true,
        Some(expires_days),
        &ctx.actor_user_id,
    )?;
    Ok(json!({
        "url": format!("/share/{}", link.token),
        "token": link.token,
        "expires_at": link.expires_at,
        "scope_summary": scope_summary,
    }))
}

fn library_stats(ctx: &ToolContext) -> Result<Value> {
    let db = ctx.db();
    let vaults: Vec<Value> = db
        .list_vaults()?
        .into_iter()
        .map(|v| json!({ "id": v.id, "name": v.name, "kind": v.kind }))
        .collect();
    Ok(json!({ "stats": db.system_stats()?, "vaults": vaults }))
}
