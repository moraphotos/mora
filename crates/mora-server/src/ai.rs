//! BYOK AI: provider config, 2×2 A–D contact-grid VLM curator, ⌘K assistant (SSE).

use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::io::Cursor;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::{Stream, StreamExt};
use image::{DynamicImage, Rgb, RgbImage, imageops};
use mora_core::{AiConfigRecord, Asset, CurationRun, MoraDb, MoraError, NewReviewProposal, Result};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::auth::Actor;
use crate::crypto::{self, b64};
use crate::media;
use crate::tools::{self, ToolContext};
use crate::{ApiResult, AppState};

/// SpektraFilm stock ids the curator may recommend.
pub const FILM_STOCKS: [&str; 20] = [
    "kodak_portra_160",
    "kodak_portra_400",
    "kodak_portra_800",
    "kodak_portra_800_push1",
    "kodak_portra_800_push2",
    "kodak_gold_200",
    "kodak_ultramax_400",
    "kodak_verita_200d",
    "kodak_ektar_100",
    "kodak_ektachrome_100",
    "kodak_kodachrome_64",
    "kodak_vision3_50d",
    "kodak_vision3_250d",
    "kodak_vision3_200t",
    "kodak_vision3_500t",
    "fujifilm_pro_400h",
    "fujifilm_xtra_400",
    "fujifilm_c200",
    "fujifilm_velvia_100",
    "fujifilm_provia_100f",
];
const USD_PER_GRID: f64 = 0.002;
const DEFAULT_CURATE_LIMIT: usize = 80;
const ASSISTANT_STEPS: usize = 6;
const CURATOR_ID: &str = "org.moraphotos.vlm-curator";

// ---------------------------------------------------------------------------
// Provider config
// ---------------------------------------------------------------------------

fn default_base_url(provider: &str) -> &'static str {
    match provider {
        "anthropic" => "https://api.anthropic.com",
        "gemini" => "https://generativelanguage.googleapis.com/v1beta/openai",
        "ollama" => "http://127.0.0.1:11434/v1",
        "openrouter" => "https://openrouter.ai/api/v1",
        _ => "https://api.openai.com/v1",
    }
}

fn config_view(cfg: Option<&AiConfigRecord>) -> Value {
    match cfg {
        Some(c) => json!({
            "configured": !c.model.is_empty(),
            "provider": c.provider,
            "base_url": c.base_url,
            "model": c.model,
            "has_key": c.api_key_enc.is_some(),
            "key_hint": c.key_hint,
            "updated_at": c.updated_at,
        }),
        None => json!({ "configured": false, "has_key": false }),
    }
}

pub async fn get_config(State(state): State<AppState>) -> ApiResult<Value> {
    Ok(Json(config_view(state.db.get_ai_config()?.as_ref())))
}

#[derive(Deserialize)]
pub struct PutConfigBody {
    provider: String,
    #[serde(default)]
    base_url: Option<String>,
    /// Omitted: keep the stored key. Empty string: remove it.
    #[serde(default)]
    api_key: Option<String>,
    model: String,
}

pub async fn put_config(
    State(state): State<AppState>,
    Json(body): Json<PutConfigBody>,
) -> ApiResult<Value> {
    let provider = body.provider.trim().to_lowercase();
    let old = state.db.get_ai_config()?;
    let (api_key_enc, key_hint) = match body.api_key.as_deref().map(str::trim) {
        Some("") => (None, None),
        Some(k) => (Some(state.gpu.secrets.seal(k)?), Some(crypto::key_hint(k))),
        None => old
            .map(|o| (o.api_key_enc, o.key_hint))
            .unwrap_or((None, None)),
    };
    let cfg = AiConfigRecord {
        base_url: body
            .base_url
            .map(|u| u.trim().trim_end_matches('/').to_string())
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| default_base_url(&provider).to_string()),
        provider,
        model: body.model.trim().to_string(),
        api_key_enc,
        key_hint,
        updated_at: chrono::Utc::now(),
    };
    state.db.put_ai_config(&cfg)?;
    Ok(Json(config_view(Some(&cfg))))
}

// ---------------------------------------------------------------------------
// LLM client: OpenAI-compatible Chat Completions + native Anthropic Messages
// ---------------------------------------------------------------------------

pub enum Part {
    Text(String),
    Jpeg(Vec<u8>),
}

#[derive(Clone, Debug)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub args: Value,
}

pub enum Turn {
    User(Vec<Part>),
    Assistant { text: String, calls: Vec<ToolCall> },
    ToolResults(Vec<(String, String)>),
}

#[derive(Default)]
pub struct Reply {
    pub text: String,
    pub calls: Vec<ToolCall>,
}

#[derive(Clone)]
pub struct Llm {
    pub provider: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub http: reqwest::Client,
}

pub fn load_llm(state: &AppState) -> Result<Option<Llm>> {
    let Some(cfg) = state.db.get_ai_config()? else {
        return Ok(None);
    };
    if cfg.model.is_empty() {
        return Ok(None);
    }
    let api_key = match &cfg.api_key_enc {
        Some(sealed) => Some(state.gpu.secrets.open(sealed)?),
        None => None,
    };
    Ok(Some(Llm {
        provider: cfg.provider,
        base_url: cfg.base_url,
        api_key,
        model: cfg.model,
        http: state.http.clone(),
    }))
}

impl Llm {
    fn anthropic(&self) -> bool {
        self.provider == "anthropic" || self.base_url.contains("anthropic.com")
    }

    pub async fn chat(
        &self,
        system: &str,
        turns: &[Turn],
        tools: &[(String, String, Value)],
    ) -> Result<Reply> {
        let (url, body) = if self.anthropic() {
            (
                format!(
                    "{}/v1/messages",
                    self.base_url.trim_end_matches('/').trim_end_matches("/v1")
                ),
                anthropic_body(&self.model, system, turns, tools),
            )
        } else {
            (
                format!("{}/chat/completions", self.base_url.trim_end_matches('/')),
                openai_body(&self.model, system, turns, tools),
            )
        };
        let mut req = self.http.post(&url).json(&body);
        if self.anthropic() {
            req = req.header("anthropic-version", "2023-06-01");
            if let Some(k) = &self.api_key {
                req = req.header("x-api-key", k);
            }
        } else if let Some(k) = &self.api_key {
            req = req.bearer_auth(k);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| MoraError::BadRequest(format!("AI provider unreachable: {e}")))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            let snippet: String = text.chars().take(400).collect();
            return Err(MoraError::BadRequest(format!(
                "AI provider HTTP {status}: {snippet}"
            )));
        }
        let v: Value = serde_json::from_str(&text)
            .map_err(|e| MoraError::BadRequest(format!("AI provider sent invalid JSON: {e}")))?;
        Ok(if self.anthropic() {
            parse_anthropic(&v)
        } else {
            parse_openai(&v)
        })
    }
}

fn openai_body(
    model: &str,
    system: &str,
    turns: &[Turn],
    tools: &[(String, String, Value)],
) -> Value {
    let mut messages = vec![json!({ "role": "system", "content": system })];
    for t in turns {
        match t {
            Turn::User(parts) => {
                let content: Vec<Value> = parts
                    .iter()
                    .map(|p| match p {
                        Part::Text(s) => json!({ "type": "text", "text": s }),
                        Part::Jpeg(b) => json!({
                            "type": "image_url",
                            "image_url": { "url": format!("data:image/jpeg;base64,{}", b64(b)) }
                        }),
                    })
                    .collect();
                messages.push(json!({ "role": "user", "content": content }));
            }
            Turn::Assistant { text, calls } => {
                let mut m = json!({ "role": "assistant", "content": text });
                if !calls.is_empty() {
                    m["tool_calls"] = calls
                        .iter()
                        .map(|c| {
                            json!({
                                "id": c.id,
                                "type": "function",
                                "function": { "name": c.name, "arguments": c.args.to_string() }
                            })
                        })
                        .collect();
                }
                messages.push(m);
            }
            Turn::ToolResults(results) => {
                for (id, content) in results {
                    messages
                        .push(json!({ "role": "tool", "tool_call_id": id, "content": content }));
                }
            }
        }
    }
    let mut body = json!({ "model": model, "messages": messages });
    if !tools.is_empty() {
        body["tools"] = tools
            .iter()
            .map(|(name, desc, schema)| {
                json!({ "type": "function", "function": { "name": name, "description": desc, "parameters": schema } })
            })
            .collect();
    }
    body
}

fn anthropic_body(
    model: &str,
    system: &str,
    turns: &[Turn],
    tools: &[(String, String, Value)],
) -> Value {
    let mut messages = Vec::new();
    for t in turns {
        match t {
            Turn::User(parts) => {
                let content: Vec<Value> = parts
                    .iter()
                    .map(|p| match p {
                        Part::Text(s) => json!({ "type": "text", "text": s }),
                        Part::Jpeg(b) => json!({
                            "type": "image",
                            "source": { "type": "base64", "media_type": "image/jpeg", "data": b64(b) }
                        }),
                    })
                    .collect();
                messages.push(json!({ "role": "user", "content": content }));
            }
            Turn::Assistant { text, calls } => {
                let mut content = Vec::new();
                if !text.is_empty() {
                    content.push(json!({ "type": "text", "text": text }));
                }
                for c in calls {
                    content.push(
                        json!({ "type": "tool_use", "id": c.id, "name": c.name, "input": c.args }),
                    );
                }
                messages.push(json!({ "role": "assistant", "content": content }));
            }
            Turn::ToolResults(results) => {
                let content: Vec<Value> = results
                    .iter()
                    .map(
                        |(id, c)| json!({ "type": "tool_result", "tool_use_id": id, "content": c }),
                    )
                    .collect();
                messages.push(json!({ "role": "user", "content": content }));
            }
        }
    }
    let mut body =
        json!({ "model": model, "system": system, "messages": messages, "max_tokens": 4096 });
    if !tools.is_empty() {
        body["tools"] = tools
            .iter()
            .map(|(name, desc, schema)| json!({ "name": name, "description": desc, "input_schema": schema }))
            .collect();
    }
    body
}

fn parse_openai(v: &Value) -> Reply {
    let msg = &v["choices"][0]["message"];
    let text = match &msg["content"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    };
    let calls = msg["tool_calls"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, c)| ToolCall {
            id: c["id"]
                .as_str()
                .map(String::from)
                .unwrap_or_else(|| format!("call_{i}")),
            name: c["function"]["name"].as_str().unwrap_or("").to_string(),
            args: match &c["function"]["arguments"] {
                Value::String(s) => serde_json::from_str(s).unwrap_or_else(|_| json!({})),
                Value::Object(_) => c["function"]["arguments"].clone(),
                _ => json!({}),
            },
        })
        .collect();
    Reply { text, calls }
}

fn parse_anthropic(v: &Value) -> Reply {
    let mut reply = Reply::default();
    for block in v["content"].as_array().into_iter().flatten() {
        match block["type"].as_str() {
            Some("text") => reply.text.push_str(block["text"].as_str().unwrap_or("")),
            Some("tool_use") => reply.calls.push(ToolCall {
                id: block["id"].as_str().unwrap_or("").to_string(),
                name: block["name"].as_str().unwrap_or("").to_string(),
                args: block["input"].clone(),
            }),
            _ => {}
        }
    }
    reply
}

/// The first `{ … }` object in a model reply (tolerates code fences and chatter).
fn extract_json(text: &str) -> Option<Value> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    (end > start)
        .then(|| serde_json::from_str(&text[start..=end]).ok())
        .flatten()
}

// ---------------------------------------------------------------------------
// 2×2 A–D contact grid
// ---------------------------------------------------------------------------

pub const SLOTS: [&str; 4] = ["A", "B", "C", "D"];
const CELL: u32 = 384;

/// 5×7 bitmap glyphs for the slot labels.
const GLYPHS: [[u8; 7]; 4] = [
    [
        0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
    ], // A
    [
        0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
    ], // B
    [
        0b01111, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b01111,
    ], // C
    [
        0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110,
    ], // D
];

fn burn_label(canvas: &mut RgbImage, x0: u32, y0: u32, slot: usize) {
    const SCALE: u32 = 5;
    const PAD: u32 = 8;
    let (w, h) = (5 * SCALE + 2 * PAD, 7 * SCALE + 2 * PAD);
    for y in 0..h {
        for x in 0..w {
            canvas.put_pixel(x0 + x, y0 + y, Rgb([255, 255, 255]));
        }
    }
    for (row, bits) in GLYPHS[slot].iter().enumerate() {
        for col in 0..5u32 {
            if bits & (1 << (4 - col)) != 0 {
                for dy in 0..SCALE {
                    for dx in 0..SCALE {
                        canvas.put_pixel(
                            x0 + PAD + col * SCALE + dx,
                            y0 + PAD + row as u32 * SCALE + dy,
                            Rgb([0, 0, 0]),
                        );
                    }
                }
            }
        }
    }
}

/// Letterbox up to 4 images into 384² cells of a 768² JPEG with A–D labels burned in.
pub fn stitch_grid(images: &[DynamicImage]) -> Result<Vec<u8>> {
    let mut canvas = RgbImage::from_pixel(CELL * 2, CELL * 2, Rgb([17, 17, 17]));
    for (i, img) in images.iter().take(4).enumerate() {
        let (cx, cy) = ((i as u32 % 2) * CELL, (i as u32 / 2) * CELL);
        let fit = img.thumbnail(CELL, CELL).to_rgb8();
        let (w, h) = fit.dimensions();
        imageops::overlay(
            &mut canvas,
            &fit,
            (cx + (CELL - w) / 2) as i64,
            (cy + (CELL - h) / 2) as i64,
        );
        burn_label(&mut canvas, cx + 6, cy + 6, i);
    }
    encode_jpeg(&DynamicImage::ImageRgb8(canvas))
}

fn encode_jpeg(img: &DynamicImage) -> Result<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85)
        .encode_image(&img.to_rgb8())
        .map_err(|e| MoraError::BadRequest(format!("jpeg encode: {e}")))?;
    Ok(out.into_inner())
}

// ---------------------------------------------------------------------------
// Curator output parsing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub struct SlotOut {
    #[serde(default)]
    pub caption: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub aesthetic_score: f64,
    #[serde(default)]
    pub is_blurry_or_weak: bool,
    #[serde(default)]
    pub recommended_stock: String,
    #[serde(default)]
    pub film_rationale: String,
}

impl SlotOut {
    fn clean(mut self) -> Option<Self> {
        if !self.aesthetic_score.is_finite() {
            return None;
        }
        self.aesthetic_score = self.aesthetic_score.clamp(0.0, 10.0);
        self.caption = self.caption.trim().to_string();
        self.tags.truncate(12);
        if !FILM_STOCKS.contains(&self.recommended_stock.as_str()) {
            self.recommended_stock.clear();
        }
        Some(self)
    }
}

/// Near-duplicate frames within one grid, as slot indexes.
#[derive(Debug, Clone, PartialEq)]
pub struct Burst {
    pub slots: Vec<usize>,
    pub keep: usize,
    pub rationale: String,
}

/// Strictly validate a grid reply: exactly the slots `A..` for `n` images.
/// `None` means the slot mapping is unreliable and the caller falls back to single-image calls.
pub fn parse_grid(text: &str, n: usize) -> Option<(Vec<SlotOut>, Vec<Burst>)> {
    let v = extract_json(text)?;
    let slots = v.get("slots")?.as_object()?;
    let expected: HashSet<&str> = SLOTS[..n].iter().copied().collect();
    let got: HashSet<&str> = slots.keys().map(|k| k.as_str()).collect();
    if got != expected {
        return None;
    }
    let mut out = Vec::with_capacity(n);
    for s in &SLOTS[..n] {
        let slot: SlotOut = serde_json::from_value(slots[*s].clone()).ok()?;
        out.push(slot.clean()?);
    }
    let idx = |s: &Value| {
        s.as_str()
            .and_then(|s| SLOTS[..n].iter().position(|x| *x == s.trim()))
    };
    let bursts = v
        .get("burst_groups")
        .and_then(|b| b.as_array())
        .into_iter()
        .flatten()
        .filter_map(|g| {
            let mut slots: Vec<usize> =
                g.get("slots")?.as_array()?.iter().filter_map(idx).collect();
            slots.sort();
            slots.dedup();
            let keep = idx(g.get("keep")?)?;
            (slots.len() >= 2 && slots.contains(&keep)).then(|| Burst {
                slots,
                keep,
                rationale: g["rationale"].as_str().unwrap_or("").to_string(),
            })
        })
        .collect();
    Some((out, bursts))
}

pub fn parse_single(text: &str) -> Option<SlotOut> {
    serde_json::from_value::<SlotOut>(extract_json(text)?)
        .ok()?
        .clean()
}

fn slot_schema() -> String {
    format!(
        r#"{{"caption": "one vivid sentence", "tags": ["3-8 lowercase tags"], "aesthetic_score": 0-10, "is_blurry_or_weak": false, "recommended_stock": "one of: {}", "film_rationale": "why this stock suits it"}}"#,
        FILM_STOCKS.join(", ")
    )
}

fn grid_prompt(n: usize, instruction: Option<&str>) -> String {
    let letters = SLOTS[..n].join(", ");
    format!(
        "You are a meticulous photo editor reviewing a family archive. This image is a contact grid of {n} photos; \
         each cell is labelled in its top-left corner: {letters}. Judge each cell on its own.\n\
         Reply with ONLY this JSON, no prose:\n\
         {{\"slots\": {{\"A\": {schema}, ...one entry for each of {letters}}}, \
         \"burst_groups\": [{{\"slots\": [\"A\", \"B\"], \"keep\": \"A\", \"rationale\": \"why A beats B\"}}]}}\n\
         burst_groups lists near-duplicate frames of the same moment (empty list if none). \
         Score like a picture editor: 8+ portfolio, 5 keeper, under 3 weak. \
         Write captions in the photographer's language if the note below has one, else English.{note}",
        schema = slot_schema(),
        note = instruction
            .filter(|s| !s.trim().is_empty())
            .map(|s| format!("\nPhotographer's note: {s}"))
            .unwrap_or_default()
    )
}

// ---------------------------------------------------------------------------
// Curation scope, estimate, run
// ---------------------------------------------------------------------------

#[derive(Deserialize, Default)]
pub struct CurateBody {
    vault_id: String,
    #[serde(default)]
    trip_folder: Option<String>,
    #[serde(default)]
    album_id: Option<String>,
    #[serde(default)]
    asset_ids: Vec<String>,
    #[serde(default)]
    instruction: Option<String>,
    /// Max stacks per run (default 80).
    #[serde(default)]
    limit: Option<usize>,
}

/// One image cover per stack in scope, chronological (so bursts share a grid).
fn scope_covers(db: &MoraDb, b: &CurateBody) -> Result<Vec<Asset>> {
    let given: Vec<Asset> = if !b.asset_ids.is_empty() {
        b.asset_ids
            .iter()
            .map(|id| db.get_asset(id))
            .collect::<Result<_>>()?
    } else if let Some(album) = &b.album_id {
        db.list_album_assets(album)?
    } else if let Some(trip) = &b.trip_folder {
        db.trip_cover_ids(trip, Some(&b.vault_id))?
            .iter()
            .map(|id| db.get_asset(id))
            .collect::<Result<_>>()?
    } else {
        db.list_timeline_assets(Some(&b.vault_id), false, false, false, false, true)?
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for a in given {
        if a.trashed_at.is_some() || !seen.insert(a.stack_id.clone()) {
            continue;
        }
        let a = if a.stack_role == "recipe" {
            db.darkroom_source(&a.stack_id)?
        } else {
            a
        };
        if a.media_type == "image" {
            out.push(a);
        }
    }
    out.sort_by_key(|a| a.taken_at.unwrap_or(a.created_at));
    Ok(out)
}

fn grids_for(n: usize) -> usize {
    n.div_ceil(4)
}

fn usd(grids: usize) -> f64 {
    (grids as f64 * USD_PER_GRID * 10_000.0).round() / 10_000.0
}

pub async fn curate_estimate(
    State(state): State<AppState>,
    Json(body): Json<CurateBody>,
) -> ApiResult<Value> {
    let covers = scope_covers(&state.db, &body)?;
    let reviewed = covers.len().min(body.limit.unwrap_or(DEFAULT_CURATE_LIMIT));
    let cfg = state.db.get_ai_config()?;
    Ok(Json(json!({
        "stack_count": covers.len(),
        "reviewed_count": reviewed,
        "grid_count": grids_for(reviewed),
        "estimated_usd": usd(grids_for(reviewed)),
        "model": cfg.as_ref().map(|c| c.model.clone()),
        "configured": cfg.is_some_and(|c| !c.model.is_empty()),
    })))
}

struct Frame {
    asset: Asset,
    out: SlotOut,
}

async fn load_cell(state: &AppState, asset: &Asset) -> Option<DynamicImage> {
    let thumb = media::get_or_render_thumbnail(&state.gpu, asset, 480, false)
        .await
        .ok()?;
    image::load_from_memory(&thumb.bytes).ok()
}

/// Review one grid; returns `(frames, bursts as asset-index groups)`.
async fn review_grid(
    state: &AppState,
    llm: &Llm,
    assets: Vec<Asset>,
    instruction: Option<&str>,
) -> (Vec<Frame>, Vec<(Vec<String>, String, String)>) {
    let mut cells = Vec::new();
    let mut kept = Vec::new();
    for a in assets {
        if let Some(img) = load_cell(state, &a).await {
            cells.push(img);
            kept.push(a);
        }
    }
    if kept.is_empty() {
        return (vec![], vec![]);
    }
    let n = kept.len();
    let grid = match stitch_grid(&cells) {
        Ok(g) => g,
        Err(_) => return (vec![], vec![]),
    };
    let turns = [Turn::User(vec![
        Part::Text(grid_prompt(n, instruction)),
        Part::Jpeg(grid),
    ])];
    let parsed = llm
        .chat("Reply with strict JSON only.", &turns, &[])
        .await
        .ok()
        .and_then(|r| parse_grid(&r.text, n));
    if let Some((outs, bursts)) = parsed {
        let groups = bursts
            .into_iter()
            .map(|b| {
                let ids = b.slots.iter().map(|&i| kept[i].id.clone()).collect();
                (ids, kept[b.keep].id.clone(), b.rationale)
            })
            .collect();
        let frames = kept
            .into_iter()
            .zip(outs)
            .map(|(asset, out)| Frame { asset, out })
            .collect();
        return (frames, groups);
    }
    // Slot mapping unreliable: ask about each photo on its own.
    let mut frames = Vec::new();
    for (asset, img) in kept.into_iter().zip(cells) {
        let Ok(jpeg) = encode_jpeg(&img) else {
            continue;
        };
        let prompt = format!(
            "You are a meticulous photo editor. Reply with ONLY this JSON for the photo: {}{}",
            slot_schema(),
            instruction
                .map(|s| format!("\nPhotographer's note: {s}"))
                .unwrap_or_default()
        );
        let turns = [Turn::User(vec![Part::Text(prompt), Part::Jpeg(jpeg)])];
        if let Some(out) = llm
            .chat("Reply with strict JSON only.", &turns, &[])
            .await
            .ok()
            .and_then(|r| parse_single(&r.text))
        {
            frames.push(Frame { asset, out });
        }
    }
    (frames, vec![])
}

/// Ask for a story title and picks; fall back to the top-scored frames.
async fn story_pick(
    llm: &Llm,
    pool: &[&Frame],
    trip: Option<&str>,
    instruction: Option<&str>,
) -> (String, String, Vec<usize>, usize) {
    let listing: String = pool
        .iter()
        .enumerate()
        .map(|(i, f)| {
            format!(
                "{i}: {} (score {:.1})\n",
                f.out.caption, f.out.aesthetic_score
            )
        })
        .collect();
    let prompt = format!(
        "These are the strongest frames of a shoot, in shooting order.\n{listing}\n\
         Pick 8 to 24 frames that tell its story as an album. Reply with ONLY JSON: \
         {{\"title\": \"short evocative album title\", \"rationale\": \"one sentence\", \"picks\": [indexes in story order], \"cover\": index}}.\
         Use the photographer's language if this note has one: {}",
        instruction.unwrap_or("")
    );
    let reply = llm
        .chat(
            "Reply with strict JSON only.",
            &[Turn::User(vec![Part::Text(prompt)])],
            &[],
        )
        .await
        .ok()
        .and_then(|r| extract_json(&r.text));
    if let Some(v) = reply {
        let mut picks: Vec<usize> = v["picks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_u64().map(|x| x as usize))
            .filter(|&i| i < pool.len())
            .collect();
        let mut seen = HashSet::new();
        picks.retain(|i| seen.insert(*i));
        let cover = v["cover"]
            .as_u64()
            .map(|c| c as usize)
            .filter(|c| picks.contains(c));
        if picks.len() >= 4
            && let (Some(title), Some(cover)) = (v["title"].as_str(), cover)
        {
            return (
                title.to_string(),
                v["rationale"].as_str().unwrap_or("").to_string(),
                picks,
                cover,
            );
        }
    }
    let mut ranked: Vec<usize> = (0..pool.len()).collect();
    ranked.sort_by(|&a, &b| {
        pool[b]
            .out
            .aesthetic_score
            .total_cmp(&pool[a].out.aesthetic_score)
    });
    ranked.truncate(24);
    let cover = ranked[0];
    ranked.sort();
    (
        trip.map(|t| format!("{t} · Story"))
            .unwrap_or_else(|| "AI Story".into()),
        "The highest-scoring frames, in shooting order.".into(),
        ranked,
        cover,
    )
}

pub async fn curate(
    State(state): State<AppState>,
    actor: Actor,
    Json(body): Json<CurateBody>,
) -> ApiResult<Value> {
    let llm = load_llm(&state)?.ok_or_else(|| {
        MoraError::BadRequest("configure an AI provider first (PUT /api/v1/ai/config)".into())
    })?;
    let mut covers = scope_covers(&state.db, &body)?;
    covers.truncate(body.limit.unwrap_or(DEFAULT_CURATE_LIMIT).max(1));
    let grid_count = grids_for(covers.len());
    let instruction = body.instruction.as_deref();

    let chunks: Vec<Vec<Asset>> = covers.chunks(4).map(|c| c.to_vec()).collect();
    let results: Vec<_> = futures_util::stream::iter(chunks)
        .map(|chunk| review_grid(&state, &llm, chunk, instruction))
        .buffered(4)
        .collect()
        .await;
    let mut frames = Vec::new();
    let mut bursts = Vec::new();
    for (f, b) in results {
        frames.extend(f);
        bursts.extend(b);
    }

    let mut captions_updated = 0;
    for f in &frames {
        if state.db.apply_ai_annotation(
            &f.asset.id,
            &f.out.caption,
            &f.out.tags,
            f.out.aesthetic_score,
        )? {
            captions_updated += 1;
        }
    }

    let vault_id = body.vault_id.clone();
    let proposal =
        |kind: &str, targets: Vec<String>, payload: Value, rationale: String, conf: f64| {
            state.db.create_proposal(NewReviewProposal {
                vault_id: vault_id.clone(),
                kind: kind.into(),
                target_asset_ids: targets,
                payload,
                rationale,
                confidence: Some(conf),
                created_by_plugin_id: CURATOR_ID.into(),
            })
        };
    let mut proposals_created = Vec::new();

    // 1. Red-circle contact sheet: losing burst frames + weak singles.
    let mut groups = Vec::new();
    let mut drop: Vec<String> = Vec::new();
    let mut keep: HashSet<String> = HashSet::new();
    for (ids, keeper, why) in &bursts {
        keep.insert(keeper.clone());
        let losers: Vec<String> = ids.iter().filter(|i| *i != keeper).cloned().collect();
        drop.extend(losers.iter().cloned());
        groups.push(json!({ "keep_ids": [keeper], "drop_ids": losers, "rationale": why }));
    }
    for f in frames.iter().filter(|f| f.out.is_blurry_or_weak) {
        if !keep.contains(&f.asset.id) && !drop.contains(&f.asset.id) {
            drop.push(f.asset.id.clone());
            groups.push(json!({ "keep_ids": [], "drop_ids": [f.asset.id], "rationale": "Blurry or weak frame" }));
        }
    }
    drop.retain(|d| !keep.contains(d));
    if !drop.is_empty() {
        let p = proposal(
            "keep_or_drop",
            drop.clone(),
            json!({ "groups": groups, "drop_ids": drop, "keep_ids": keep }),
            format!(
                "Red-circle contact sheet: {} near-duplicate group(s), {} frame(s) to drop.",
                bursts.len(),
                drop.len()
            ),
            0.8,
        )?;
        proposals_created.push(p.id);
    }

    // 2. Story album from the keepers.
    let dropped: HashSet<&String> = drop.iter().collect();
    let mut pool: Vec<&Frame> = frames
        .iter()
        .filter(|f| !f.out.is_blurry_or_weak && !dropped.contains(&f.asset.id))
        .collect();
    pool.sort_by(|a, b| b.out.aesthetic_score.total_cmp(&a.out.aesthetic_score));
    pool.truncate(40);
    pool.sort_by_key(|f| f.asset.taken_at.unwrap_or(f.asset.created_at));
    let mut story_ids = Vec::new();
    if pool.len() >= 4 {
        let (title, why, picks, cover) =
            story_pick(&llm, &pool, body.trip_folder.as_deref(), instruction).await;
        story_ids = picks.iter().map(|&i| pool[i].asset.id.clone()).collect();
        let p = proposal(
            "story_album",
            story_ids.clone(),
            json!({
                "title": title,
                "cover_asset_id": pool[cover].asset.id,
                "asset_ids": story_ids,
                "rationale": why,
            }),
            why.clone(),
            0.85,
        )?;
        proposals_created.push(p.id);
    }

    // 3. Film stock: the roll most keepers asked for.
    let mut votes: HashMap<&str, usize> = HashMap::new();
    for f in &pool {
        if !f.out.recommended_stock.is_empty() {
            *votes.entry(f.out.recommended_stock.as_str()).or_default() += 1;
        }
    }
    let mut ranked: Vec<(&str, usize)> = votes.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    if let Some(&(stock, n)) = ranked.first() {
        let mut alternatives: Vec<&str> = ranked[1..].iter().map(|(s, _)| *s).collect();
        for s in [
            "kodak_portra_400",
            "kodak_ektar_100",
            "fujifilm_pro_400h",
            "kodak_gold_200",
        ] {
            if alternatives.len() < 3 && s != stock && !alternatives.contains(&s) {
                alternatives.push(s);
            }
        }
        alternatives.truncate(3);
        let voters: Vec<&&Frame> = pool
            .iter()
            .filter(|f| f.out.recommended_stock == stock)
            .collect();
        let sample = voters
            .iter()
            .max_by(|a, b| a.out.aesthetic_score.total_cmp(&b.out.aesthetic_score))
            .expect("winner has voters");
        let targets: Vec<String> = voters.iter().map(|f| f.asset.id.clone()).collect();
        let why = format!(
            "{n} of {} keepers suit {stock}. {}",
            pool.len(),
            sample.out.film_rationale
        );
        let p = proposal(
            "film_recommendation",
            targets.clone(),
            json!({
                "stock": stock,
                "alternatives": alternatives,
                "sample_asset_id": sample.asset.id,
                "target_asset_ids": targets,
                "rationale": why,
            }),
            why.clone(),
            0.75,
        )?;
        proposals_created.push(p.id);
    }

    let run = CurationRun {
        id: format!("cur_{}", uuid::Uuid::now_v7().simple()),
        vault_id: body.vault_id.clone(),
        scope: json!({
            "trip_folder": body.trip_folder,
            "album_id": body.album_id,
            "asset_ids": body.asset_ids.len(),
            "instruction": body.instruction,
        }),
        model: llm.model.clone(),
        reviewed_count: frames.len() as i64,
        grid_count: grid_count as i64,
        estimated_usd: usd(grid_count),
        proposals_created: proposals_created.len() as i64,
        captions_updated,
        created_by_user_id: actor.user_id,
        created_at: chrono::Utc::now(),
    };
    state.db.record_curation_run(&run)?;
    Ok(Json(json!({
        "run_id": run.id,
        "reviewed_count": run.reviewed_count,
        "grid_count": run.grid_count,
        "estimated_usd": run.estimated_usd,
        "proposals_created": run.proposals_created,
        "proposal_ids": proposals_created,
        "captions_updated": captions_updated,
        "story_asset_count": story_ids.len(),
    })))
}

// ---------------------------------------------------------------------------
// ⌘K assistant (SSE)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct HistoryItem {
    role: String,
    content: String,
}

#[derive(Deserialize)]
pub struct AssistantBody {
    message: String,
    #[serde(default)]
    vault_id: Option<String>,
    #[serde(default)]
    selected_asset_ids: Vec<String>,
    #[serde(default)]
    trip_folder: Option<String>,
    #[serde(default)]
    history: Vec<HistoryItem>,
}

type Tx = tokio::sync::mpsc::Sender<Value>;

async fn run_tool(tx: &Tx, ctx: &ToolContext, name: &str, args: Value) -> String {
    let _ = tx
        .send(json!({ "type": "tool_start", "tool": name, "args": args }))
        .await;
    let (event, for_model) = match tools::call(ctx, name, &args).await {
        Ok(result) => {
            let summary = tools::summarize(name, &result);
            let for_model = result.to_string();
            (
                json!({ "type": "tool_done", "tool": name, "summary": summary, "result": result }),
                for_model,
            )
        }
        Err(e) => (
            json!({ "type": "tool_done", "tool": name, "summary": format!("Failed: {e}"), "error": e.to_string() }),
            json!({ "error": e.to_string() }).to_string(),
        ),
    };
    let _ = tx.send(event).await;
    // Keep the model's context bounded.
    for_model.chars().take(12_000).collect()
}

/// Slash commands that work with or without a BYOK provider.
fn quick_command(msg: &str) -> Option<(&'static str, Value)> {
    let msg = msg.trim();
    let (cmd, rest) = msg.split_once(char::is_whitespace).unwrap_or((msg, ""));
    let rest = rest.trim();
    Some(match cmd {
        "/stats" => ("get_library_stats", json!({})),
        "/trips" | "/albums" => ("list_trips_and_albums", json!({})),
        "/search" | "/find" => ("search_photos", json!({ "query": rest })),
        "/film" => (
            "apply_film_recipe",
            json!({ "stock": if rest.is_empty() { "kodak_portra_400" } else { rest } }),
        ),
        "/sheet" if rest.is_empty() => ("render_contact_sheet", json!({ "mode": "roll" })),
        "/sheet" => (
            "render_contact_sheet",
            json!({ "mode": "roll", "stock": rest }),
        ),
        "/album" if !rest.is_empty() => ("create_album", json!({ "title": rest })),
        _ => return None,
    })
}

const QUICK_HELP: &str = "Quick commands: /search <words>, /trips, /stats, /film <stock>, /sheet [stock], /album <title>.";

fn system_prompt(ctx: &ToolContext) -> String {
    let selected = match ctx.selected_asset_ids.len() {
        0 => "none".to_string(),
        n => format!(
            "{n} photo(s): {}",
            ctx.selected_asset_ids
                .iter()
                .take(60)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    format!(
        "You are Mora, the assistant inside a family photo library with an optical film darkroom. \
         Today is {today}. Vault: {vault}. Trip in view: {trip}. Selected: {selected}.\n\
         Use tools to act; chain them (e.g. search → create_album → render_contact_sheet). \
         Selected photos are the default target when the user says \"these\". \
         Film stocks: {stocks}. \
         create_share_link: call it without confirm; the user confirms the preview in the UI. \
         Reply briefly in the user's language; never invent photo ids.",
        today = chrono::Utc::now().format("%Y-%m-%d"),
        vault = ctx.vault_id.as_deref().unwrap_or("all"),
        trip = ctx.trip_folder.as_deref().unwrap_or("none"),
        stocks = FILM_STOCKS.join(", "),
    )
}

async fn assistant_loop(state: AppState, ctx: ToolContext, body: AssistantBody, tx: Tx) {
    let text = |s: String| json!({ "type": "text", "content": s });
    if let Some((tool, args)) = quick_command(&body.message) {
        let _ = run_tool(&tx, &ctx, tool, args).await;
        let _ = tx.send(json!({ "type": "done" })).await;
        return;
    }
    let llm = match load_llm(&state) {
        Ok(Some(llm)) => llm,
        Ok(None) => {
            let _ = tx
                .send(text(format!(
                    "No AI provider is set up yet. Add one under Settings → AI (OpenAI, Gemini, Anthropic, Ollama, OpenRouter…). {QUICK_HELP}"
                )))
                .await;
            let _ = tx.send(json!({ "type": "done" })).await;
            return;
        }
        Err(e) => {
            let _ = tx.send(text(format!("AI config error: {e}"))).await;
            let _ = tx.send(json!({ "type": "done" })).await;
            return;
        }
    };

    let system = system_prompt(&ctx);
    let defs = tools::definitions_json();
    let mut turns: Vec<Turn> = body
        .history
        .into_iter()
        .filter(|h| !h.content.trim().is_empty())
        .map(|h| match h.role.as_str() {
            "assistant" => Turn::Assistant {
                text: h.content,
                calls: vec![],
            },
            _ => Turn::User(vec![Part::Text(h.content)]),
        })
        .collect();
    turns.push(Turn::User(vec![Part::Text(body.message)]));

    for step in 0..ASSISTANT_STEPS {
        let reply = match llm.chat(&system, &turns, &defs).await {
            Ok(r) => r,
            Err(e) => {
                let _ = tx.send(text(format!("AI provider error: {e}"))).await;
                break;
            }
        };
        if !reply.text.trim().is_empty() {
            let _ = tx.send(text(reply.text.clone())).await;
        }
        if reply.calls.is_empty() {
            break;
        }
        let mut results = Vec::new();
        for c in &reply.calls {
            results.push((
                c.id.clone(),
                run_tool(&tx, &ctx, &c.name, c.args.clone()).await,
            ));
        }
        turns.push(Turn::Assistant {
            text: reply.text,
            calls: reply.calls,
        });
        turns.push(Turn::ToolResults(results));
        if step + 1 == ASSISTANT_STEPS {
            let _ = tx
                .send(text("Stopped after 6 steps — ask me to continue.".into()))
                .await;
        }
    }
    let _ = tx.send(json!({ "type": "done" })).await;
}

fn tool_context(
    state: &AppState,
    actor: &Actor,
    vault_id: Option<String>,
    selected_asset_ids: Vec<String>,
    trip_folder: Option<String>,
) -> ToolContext {
    ToolContext {
        gpu: state.gpu.clone(),
        actor_user_id: actor.user_id.clone(),
        vault_id: vault_id.filter(|v| !v.is_empty()),
        selected_asset_ids,
        trip_folder: trip_folder.filter(|t| !t.is_empty()),
    }
}

pub async fn assistant(
    State(state): State<AppState>,
    actor: Actor,
    Json(body): Json<AssistantBody>,
) -> Sse<impl Stream<Item = std::result::Result<Event, Infallible>>> {
    let ctx = tool_context(
        &state,
        &actor,
        body.vault_id.clone(),
        body.selected_asset_ids.clone(),
        body.trip_folder.clone(),
    );
    let (tx, rx) = tokio::sync::mpsc::channel::<Value>(32);
    tokio::spawn(assistant_loop(state, ctx, body, tx));
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|v| (Ok(Event::default().data(v.to_string())), rx))
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

#[derive(Deserialize)]
pub struct ToolCallBody {
    #[serde(default)]
    args: Value,
    #[serde(default)]
    vault_id: Option<String>,
    #[serde(default)]
    selected_asset_ids: Vec<String>,
    #[serde(default)]
    trip_folder: Option<String>,
}

/// Run one tool directly (1-click confirm of a share preview, toolbar actions).
pub async fn call_tool(
    State(state): State<AppState>,
    actor: Actor,
    Path(name): Path<String>,
    Json(body): Json<ToolCallBody>,
) -> ApiResult<Value> {
    let ctx = tool_context(
        &state,
        &actor,
        body.vault_id,
        body.selected_asset_ids,
        body.trip_folder,
    );
    let args = if body.args.is_null() {
        json!({})
    } else {
        body.args
    };
    let result = tools::call(&ctx, &name, &args).await?;
    Ok(Json(json!({
        "tool": name,
        "summary": tools::summarize(&name, &result),
        "result": result,
    })))
}

pub async fn list_tools() -> Json<Value> {
    Json(json!(
        tools::definitions()
            .into_iter()
            .map(|d| json!({ "name": d.name, "description": d.description, "input_schema": d.schema }))
            .collect::<Vec<_>>()
    ))
}

#[derive(Deserialize)]
pub struct PromptsQuery {
    vault_id: Option<String>,
    #[serde(default)]
    lang: Option<String>,
}

/// Three starter prompts grounded in the library's most recent trips.
pub async fn prompts(
    State(state): State<AppState>,
    Query(q): Query<PromptsQuery>,
) -> ApiResult<Value> {
    let trips: Vec<String> = tools::trip_summaries(&state.db, q.vault_id.as_deref())?
        .into_iter()
        .filter_map(|t| t["trip_folder"].as_str().map(String::from))
        .take(3)
        .collect();
    let en = q.lang.as_deref().is_some_and(|l| l.starts_with("en"));
    let pick = |i: usize| trips.get(i).or(trips.first()).cloned();
    let prompts: Vec<String> = match (pick(0), en) {
        (None, false) => vec![
            "找出所有雪山的照片".into(),
            "列出我的旅行和相册".into(),
            "看看图库统计".into(),
        ],
        (None, true) => vec![
            "Find every photo of snowy mountains".into(),
            "List my trips and albums".into(),
            "Show library stats".into(),
        ],
        (Some(t0), false) => vec![
            format!("挑 12 张 {t0} 竖图装一卷 Portra 400 出印样"),
            format!(
                "把 {} 最好的照片做成一本故事相册",
                pick(1).unwrap_or_default()
            ),
            format!(
                "用 Portra 400、Ektar 100、Velvia 100 给 {} 最好的一张出对比印样",
                pick(2).unwrap_or_default()
            ),
        ],
        (Some(t0), true) => vec![
            format!(
                "Pick 12 portrait shots from {t0}, load a roll of Portra 400 and print a contact sheet"
            ),
            format!(
                "Turn the best of {} into a story album",
                pick(1).unwrap_or_default()
            ),
            format!(
                "Compare Portra 400, Ektar 100 and Velvia 100 on the best frame from {}",
                pick(2).unwrap_or_default()
            ),
        ],
    };
    Ok(Json(json!({ "prompts": prompts, "trips": trips })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView;

    fn slot(score: f64, stock: &str) -> Value {
        json!({ "caption": "c", "tags": ["t"], "aesthetic_score": score,
                "is_blurry_or_weak": false, "recommended_stock": stock, "film_rationale": "r" })
    }

    #[test]
    fn grid_reply_parses_with_fences_and_validates_slots() {
        let reply = format!(
            "```json\n{}\n```",
            json!({
                "slots": { "A": slot(7.5, "kodak_portra_400"), "B": slot(12.0, "not_a_stock"), "C": slot(3.0, "fujifilm_velvia_100") },
                "burst_groups": [
                    { "slots": ["A", "B"], "keep": "A", "rationale": "sharper" },
                    { "slots": ["C", "D"], "keep": "D" },
                    { "slots": ["C"], "keep": "C" }
                ]
            })
        );
        let (slots, bursts) = parse_grid(&reply, 3).expect("valid grid");
        assert_eq!(slots.len(), 3);
        assert_eq!(slots[1].aesthetic_score, 10.0);
        assert_eq!(slots[1].recommended_stock, "");
        assert_eq!(slots[2].recommended_stock, "fujifilm_velvia_100");
        // D is not a slot in a 3-image grid and singletons are not bursts.
        assert_eq!(
            bursts,
            vec![Burst {
                slots: vec![0, 1],
                keep: 0,
                rationale: "sharper".into()
            }]
        );
    }

    #[test]
    fn malformed_slot_mapping_falls_back() {
        let missing = json!({ "slots": { "A": slot(5.0, ""), "B": slot(5.0, "") } }).to_string();
        assert!(parse_grid(&missing, 3).is_none());
        let extra =
            json!({ "slots": { "A": slot(5.0, ""), "B": slot(5.0, ""), "E": slot(5.0, "") } })
                .to_string();
        assert!(parse_grid(&extra, 2).is_none());
        let lower = json!({ "slots": { "a": slot(5.0, "") } }).to_string();
        assert!(parse_grid(&lower, 1).is_none());
        assert!(parse_grid("I cannot see the images", 4).is_none());
        assert!(parse_single(&slot(6.0, "kodak_gold_200").to_string()).is_some());
    }

    #[test]
    fn grid_is_768_square_with_burned_labels() {
        let img = DynamicImage::ImageRgb8(RgbImage::from_pixel(600, 300, Rgb([200, 30, 30])));
        let jpeg = stitch_grid(&[img.clone(), img.clone(), img]).unwrap();
        let out = image::load_from_memory(&jpeg).unwrap();
        assert_eq!(out.dimensions(), (768, 768));
        // Label box is white, empty 4th cell stays dark.
        let p = out.get_pixel(8, 8);
        assert!(p[0] > 200 && p[1] > 200 && p[2] > 200);
        let q = out.get_pixel(384 + 300, 384 + 300);
        assert!(q[0] < 40);
    }

    #[test]
    fn quick_commands_parse() {
        assert_eq!(
            quick_command("/film").unwrap().1["stock"],
            "kodak_portra_400"
        );
        assert_eq!(
            quick_command("/search 雪山 日落").unwrap().1["query"],
            "雪山 日落"
        );
        assert!(quick_command("make me an album").is_none());
        assert!(quick_command("/album").is_none());
    }
}
