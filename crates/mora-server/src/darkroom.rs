//! Multi-stage darkroom + LUT/plugin proxy routes to the GPU node.

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use mora_core::{MoraError, PluginRecord};
use serde::Deserialize;
use serde_json::Value;

use crate::media::{self, ContactSheetRequest, GpuReply, PipelineRequest};
use crate::{ApiError, ApiResult, AppState, render_outcome_to_response};

fn reply_to_response(reply: GpuReply) -> Response {
    let status = StatusCode::from_u16(reply.status).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut headers = HeaderMap::new();
    if let Ok(v) = HeaderValue::from_str(&reply.content_type) {
        headers.insert(header::CONTENT_TYPE, v);
    }
    if let Ok(v) = HeaderValue::from_str(&reply.compute_node) {
        headers.insert("x-mora-compute-node", v);
    }
    (status, headers, Body::from(reply.bytes)).into_response()
}

fn content_type(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
}

pub async fn pipeline(
    State(state): State<AppState>,
    Json(req): Json<PipelineRequest>,
) -> Result<Response, ApiError> {
    let _interactive = state.interactive_guard();
    Ok(render_outcome_to_response(
        media::render_pipeline(&state.gpu, &req).await?,
    ))
}

pub async fn contact_sheet(
    State(state): State<AppState>,
    Json(req): Json<ContactSheetRequest>,
) -> Result<Response, ApiError> {
    let reply = media::render_contact_sheet(&state.gpu, &req).await?;
    Ok(reply_to_response(reply))
}

pub async fn bake_lut(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let reply = state
        .gpu
        .forward(
            reqwest::Method::POST,
            "/v1/darkroom/bake-lut",
            content_type(&headers),
            body.to_vec(),
        )
        .await?;
    Ok(reply_to_response(reply))
}

pub async fn extract_xmp(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let reply = state
        .gpu
        .forward(
            reqwest::Method::POST,
            "/v1/darkroom/extract-xmp",
            content_type(&headers),
            body.to_vec(),
        )
        .await?;
    Ok(reply_to_response(reply))
}

pub async fn preset_lut(
    State(state): State<AppState>,
    Path(stock): Path<String>,
    RawQuery(q): RawQuery,
) -> Result<Response, ApiError> {
    let mut resp = render_outcome_to_response(
        media::preset_lut(&state.gpu, &stock, q.as_deref().unwrap_or("")).await?,
    );
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=604800, immutable"),
    );
    Ok(resp)
}

pub async fn manifest(State(state): State<AppState>) -> Result<Response, ApiError> {
    Ok(reply_to_response(
        state
            .gpu
            .forward(reqwest::Method::GET, "/v1/manifest", None, vec![])
            .await?,
    ))
}

pub async fn list_luts(State(state): State<AppState>) -> Result<Response, ApiError> {
    Ok(reply_to_response(
        state
            .gpu
            .forward(reqwest::Method::GET, "/v1/luts", None, vec![])
            .await?,
    ))
}

pub async fn upload_lut(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let reply = state
        .gpu
        .forward(
            reqwest::Method::POST,
            "/v1/luts",
            content_type(&headers),
            body.to_vec(),
        )
        .await?;
    Ok(reply_to_response(reply))
}

pub async fn get_lut(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<Response, ApiError> {
    let reply = state
        .gpu
        .forward(
            reqwest::Method::GET,
            &format!("/v1/luts/{name}"),
            None,
            vec![],
        )
        .await?;
    Ok(reply_to_response(reply))
}

pub async fn delete_lut(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<Response, ApiError> {
    let reply = state
        .gpu
        .forward(
            reqwest::Method::DELETE,
            &format!("/v1/luts/{name}"),
            None,
            vec![],
        )
        .await?;
    Ok(reply_to_response(reply))
}

#[derive(Deserialize)]
pub struct PluginPatch {
    #[serde(default)]
    enabled: Option<bool>,
    /// Object, or a JSON string.
    #[serde(default, alias = "config")]
    config_json: Option<Value>,
}

pub async fn patch_plugin(
    State(state): State<AppState>,
    Path(plugin_id): Path<String>,
    Json(body): Json<PluginPatch>,
) -> ApiResult<PluginRecord> {
    let config = match body.config_json {
        Some(Value::String(s)) => Some(
            serde_json::from_str(&s)
                .map_err(|e| MoraError::BadRequest(format!("config_json: {e}")))?,
        ),
        other => other,
    };
    Ok(Json(state.db.update_plugin(
        &plugin_id,
        body.enabled,
        config,
    )?))
}
