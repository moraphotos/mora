//! Mora Cloud connection: device-code pairing, API key at rest, Vault
//! provisioning and metered Cloud Compute fallback for darkroom renders.

use std::time::Duration;

use axum::Json;
use axum::extract::State;
use mora_core::{MoraDb, MoraError, Result};
use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::crypto;
use crate::media::{Gpu, GpuReply, Source};
use crate::vault_backup::{self, PutConfigBody};
use crate::{ApiResult, AppState};

const SETTING: &str = "cloud";
pub const DEFAULT_CLOUD: &str = "https://cloud.moraphotos.com";

#[derive(Serialize, Deserialize, Clone, Default)]
struct CloudConfig {
    cloud_url: String,
    api_key_enc: String,
    key_hint: String,
    #[serde(default)]
    account_email: Option<String>,
    #[serde(default)]
    plan: Option<String>,
    #[serde(default)]
    balance_cents: Option<i64>,
    #[serde(default)]
    compute_fallback_enabled: bool,
}

fn load(db: &MoraDb) -> Result<Option<CloudConfig>> {
    Ok(db
        .get_setting(SETTING)?
        .and_then(|v| serde_json::from_value(v).ok()))
}

fn save(db: &MoraDb, cfg: &CloudConfig) -> Result<()> {
    db.put_setting(SETTING, &serde_json::to_value(cfg)?)
}

/// The saved Mora Cloud API key (Mora Link reuses it).
pub fn api_key(state: &AppState) -> Result<Option<String>> {
    load(&state.db)?
        .map(|c| state.gpu.secrets.open(&c.api_key_enc))
        .transpose()
}

fn base(url: &str) -> String {
    let u = url.trim().trim_end_matches('/');
    if u.is_empty() {
        DEFAULT_CLOUD.into()
    } else {
        u.into()
    }
}

async fn cloud_json(
    http: &reqwest::Client,
    method: reqwest::Method,
    url: String,
    key: Option<&str>,
    body: Option<Value>,
) -> Result<Value> {
    let mut req = http.request(method, &url).timeout(Duration::from_secs(20));
    if let Some(k) = key {
        req = req.bearer_auth(k);
    }
    if let Some(b) = body {
        req = req.json(&b);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| MoraError::BadRequest(format!("Mora Cloud unreachable: {e}")))?;
    let status = resp.status();
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        let msg = v["error"].as_str().unwrap_or("request failed").to_string();
        return Err(match status.as_u16() {
            401 => MoraError::Unauthorized(format!("Mora Cloud: {msg}")),
            404 => MoraError::NotFound(format!("Mora Cloud: {msg}")),
            _ => MoraError::BadRequest(format!("Mora Cloud HTTP {status}: {msg}")),
        });
    }
    Ok(v)
}

/// Validate a key against `/v1/me` and store it sealed.
async fn connect_with_key(state: &AppState, cloud_url: &str, key: &str) -> Result<CloudConfig> {
    let me = cloud_json(
        &state.http,
        reqwest::Method::GET,
        format!("{cloud_url}/v1/me"),
        Some(key),
        None,
    )
    .await?;
    let old = load(&state.db)?.unwrap_or_default();
    let cfg = CloudConfig {
        cloud_url: cloud_url.into(),
        api_key_enc: state.gpu.secrets.seal(key)?,
        key_hint: crypto::key_hint(key),
        account_email: me["email"].as_str().map(String::from),
        plan: me["plan"].as_str().map(String::from),
        balance_cents: me["balance_cents"].as_i64(),
        compute_fallback_enabled: old.compute_fallback_enabled,
    };
    save(&state.db, &cfg)?;
    Ok(cfg)
}

async fn compute_status(state: &AppState, cfg: Option<&CloudConfig>) -> &'static str {
    for node in state.gpu.nodes().unwrap_or_default() {
        let url = format!("{}/v1/health", node.endpoint_url);
        if let Ok(r) = state
            .gpu
            .authed(state.http.get(&url))
            .timeout(Duration::from_millis(1500))
            .send()
            .await
            && r.status().is_success()
        {
            return "local_gpu";
        }
    }
    match cfg {
        Some(c) if c.compute_fallback_enabled => "cloud_fallback",
        _ => "unavailable",
    }
}

pub async fn status(State(state): State<AppState>) -> ApiResult<Value> {
    let mut cfg = load(&state.db)?;
    // Refresh balance / plan; keep the cached values when offline.
    if let Some(c) = cfg.as_mut()
        && let Ok(key) = state.gpu.secrets.open(&c.api_key_enc)
        && let Ok(me) = cloud_json(
            &state.http,
            reqwest::Method::GET,
            format!("{}/v1/me", c.cloud_url),
            Some(&key),
            None,
        )
        .await
    {
        c.account_email = me["email"]
            .as_str()
            .map(String::from)
            .or(c.account_email.take());
        c.plan = me["plan"].as_str().map(String::from).or(c.plan.take());
        c.balance_cents = me["balance_cents"].as_i64().or(c.balance_cents);
        let _ = save(&state.db, c);
    }
    let compute = compute_status(&state, cfg.as_ref()).await;
    Ok(Json(json!({
        "connected": cfg.is_some(),
        "cloud_url": cfg.as_ref().map(|c| c.cloud_url.clone()),
        "account_email": cfg.as_ref().and_then(|c| c.account_email.clone()),
        "balance_cents": cfg.as_ref().and_then(|c| c.balance_cents),
        "plan": cfg.as_ref().and_then(|c| c.plan.clone()),
        "key_hint": cfg.as_ref().map(|c| c.key_hint.clone()),
        "link_slug": crate::link::slug(&state),
        "compute_fallback_enabled": cfg.as_ref().is_some_and(|c| c.compute_fallback_enabled),
        "compute_status": compute,
    })))
}

#[derive(Deserialize)]
pub struct DeviceStartBody {
    #[serde(default)]
    cloud_url: String,
}

pub async fn device_start(
    State(state): State<AppState>,
    Json(body): Json<DeviceStartBody>,
) -> ApiResult<Value> {
    let url = base(&body.cloud_url);
    let v = cloud_json(
        &state.http,
        reqwest::Method::POST,
        format!("{url}/v1/device/start"),
        None,
        Some(json!({})),
    )
    .await?;
    Ok(Json(json!({
        "device_code": v["device_code"],
        "user_code": v["user_code"],
        "verify_url": v["verify_url"],
        "expires_in": v["expires_in"],
        "cloud_url": url,
    })))
}

#[derive(Deserialize)]
pub struct DevicePollBody {
    #[serde(default)]
    cloud_url: String,
    device_code: String,
}

pub async fn device_poll(
    State(state): State<AppState>,
    Json(body): Json<DevicePollBody>,
) -> ApiResult<Value> {
    let url = base(&body.cloud_url);
    let v = cloud_json(
        &state.http,
        reqwest::Method::POST,
        format!("{url}/v1/device/poll"),
        None,
        Some(json!({ "device_code": body.device_code })),
    )
    .await?;
    match (v["status"].as_str(), v["api_key"].as_str()) {
        (Some("approved"), Some(key)) => {
            let cfg = connect_with_key(&state, &url, key).await?;
            Ok(Json(json!({
                "status": "approved",
                "connected": true,
                "account_email": cfg.account_email,
                "key_hint": cfg.key_hint,
            })))
        }
        (s, _) => Ok(Json(
            json!({ "status": s.unwrap_or("pending"), "connected": false }),
        )),
    }
}

#[derive(Deserialize)]
pub struct ConnectKeyBody {
    #[serde(default)]
    cloud_url: String,
    api_key: String,
}

pub async fn connect_key(
    State(state): State<AppState>,
    Json(body): Json<ConnectKeyBody>,
) -> ApiResult<Value> {
    let cfg = connect_with_key(&state, &base(&body.cloud_url), body.api_key.trim()).await?;
    Ok(Json(json!({
        "connected": true,
        "account_email": cfg.account_email,
        "key_hint": cfg.key_hint,
    })))
}

pub async fn disconnect(State(state): State<AppState>) -> ApiResult<Value> {
    state.db.delete_setting(SETTING)?;
    Ok(Json(json!({ "connected": false })))
}

/// Ask Mora Cloud for a private bucket and point Mora Vault at it.
pub async fn vault_provision(State(state): State<AppState>) -> ApiResult<Value> {
    let cfg =
        load(&state.db)?.ok_or_else(|| MoraError::BadRequest("connect Mora Cloud first".into()))?;
    let key = state.gpu.secrets.open(&cfg.api_key_enc)?;
    let v = cloud_json(
        &state.http,
        reqwest::Method::POST,
        format!("{}/v1/vault/provision", cfg.cloud_url),
        Some(&key),
        Some(json!({})),
    )
    .await?;
    let field = |k: &str| {
        v[k].as_str()
            .map(String::from)
            .ok_or_else(|| MoraError::BadRequest(format!("provision response has no {k}")))
    };
    let target = vault_backup::apply_target(
        &state,
        PutConfigBody {
            endpoint_url: field("endpoint_url")?,
            region: v["region"].as_str().map(String::from),
            bucket: field("bucket")?,
            access_key_id: field("access_key_id")?,
            secret_access_key: Some(field("secret_access_key")?),
            storage_class: v["storage_class"].as_str().map(String::from),
            prefix: v["prefix"].as_str().map(String::from),
        },
        "mora_cloud",
    )?;
    Ok(Json(json!({
        "provisioned": true,
        "endpoint_url": target.endpoint_url,
        "bucket": target.bucket,
        "region": target.region,
    })))
}

#[derive(Deserialize)]
pub struct SettingsBody {
    compute_fallback_enabled: bool,
}

pub async fn patch_settings(
    State(state): State<AppState>,
    Json(body): Json<SettingsBody>,
) -> ApiResult<Value> {
    let mut cfg =
        load(&state.db)?.ok_or_else(|| MoraError::BadRequest("connect Mora Cloud first".into()))?;
    cfg.compute_fallback_enabled = body.compute_fallback_enabled;
    save(&state.db, &cfg)?;
    Ok(Json(
        json!({ "compute_fallback_enabled": cfg.compute_fallback_enabled }),
    ))
}

/// Darkroom fallback when no local GPU answered: send the GPU node's exact
/// multipart body to `{cloud_url}/v1/compute/render`. `None` = fallback off.
pub async fn cloud_render(
    gpu: &Gpu,
    fields: &[(&str, String)],
    source: &Source,
) -> Option<Result<GpuReply>> {
    let cfg = load(&gpu.db).ok().flatten()?;
    if !cfg.compute_fallback_enabled {
        return None;
    }
    Some(
        async {
            let key = gpu.secrets.open(&cfg.api_key_enc)?;
            let bytes = source.load().await?;
            let form = fields
                .iter()
                .fold(Form::new(), |f, (k, v)| f.text(k.to_string(), v.clone()))
                .part(
                    "file",
                    Part::bytes(bytes).file_name(source.filename.clone()),
                );
            let resp = gpu
                .http
                .post(format!("{}/v1/compute/render", cfg.cloud_url))
                .bearer_auth(key)
                .multipart(form)
                .send()
                .await
                .map_err(|e| {
                    MoraError::BadRequest(format!("Mora Cloud compute unreachable: {e}"))
                })?;
            let status = resp.status();
            let header = |n: &str| {
                resp.headers()
                    .get(n)
                    .and_then(|v| v.to_str().ok())
                    .map(String::from)
            };
            let content_type = header("content-type").unwrap_or_else(|| "image/jpeg".into());
            let device = header("x-mora-compute-device").unwrap_or_else(|| "Mora Cloud GPU".into());
            let elapsed = header("x-mora-elapsed-ms").unwrap_or_else(|| "0".into());
            let bytes = resp
                .bytes()
                .await
                .map_err(|e| MoraError::BadRequest(e.to_string()))?
                .to_vec();
            if !status.is_success() {
                return Err(MoraError::BadRequest(format!(
                    "Mora Cloud compute HTTP {status}: {}",
                    String::from_utf8_lossy(&bytes[..bytes.len().min(300)])
                )));
            }
            Ok(GpuReply {
                status: status.as_u16(),
                bytes,
                content_type,
                compute_node: "mora-cloud".into(),
                compute_device: device,
                elapsed_ms: elapsed,
            })
        }
        .await,
    )
}
