#!/usr/bin/env python3
"""
Mora GPU Compute Node (CUDA thumbnails + Vision AI + SpektraFilm optical darkroom), Mora Plugin Protocol v1.

  GET    /v1/health                        GPU/VRAM telemetry, engines, caches, latency
  GET    /v1/manifest                      plugin manifest + live darkroom catalog (stocks, papers, stages, LUTs)
  POST   /v1/media/thumbnail               WebP thumbnail/proxy (NAS source_path or upload; RAW thumb, HEIC, video)
  POST   /v1/vision/analyze                SigLIP2 + faces + pets + OCR + quality
  POST   /v1/vision/embed-text             multilingual text embedding
  POST   /v1/darkroom/pipeline             ordered stages; mode preview | export | crop100 | test_strip
  POST   /v1/darkroom/preview              legacy single-stage spektrafilm preview
  POST   /v1/darkroom/contact-sheet        stock_compare | roll
  POST   /v1/darkroom/bake-lut             spektrafilm -> 33^3 .cube or WebGL PNG strip
  GET    /v1/darkroom/preset-luts/{stock}  disk-cached per-stock WebGL LUT strips
  POST   /v1/darkroom/extract-xmp          recover a Mora recipe from an exported JPEG
  GET/POST /v1/luts, DELETE /v1/luts/{id}  .cube LUT library
"""

from __future__ import annotations

import argparse
import hmac
import json
import os
import re
import socket
import threading
import time
import traceback
import urllib.request
from pathlib import Path
from typing import Any

import uvicorn
from fastapi import FastAPI, HTTPException, Request
from fastapi.middleware.cors import CORSMiddleware
from fastapi.responses import JSONResponse, Response
from pydantic import BaseModel
from starlette.concurrency import run_in_threadpool
from starlette.datastructures import UploadFile
from starlette.middleware.base import BaseHTTPMiddleware

import darkroom
import media
import spektra
from filters import cube_lut, custom_errors
from vision import MoraVisionEngine

try:
    import torch
except Exception:
    torch = None

VERSION = "0.4.0"
MANIFEST_PATH = Path(__file__).resolve().parent / "plugin.json"
NODE_NAME = os.environ.get("MORA_GPU_NODE_NAME", socket.gethostname())
PUBLIC_URL = os.environ.get("MORA_GPU_PUBLIC_URL", "")
TOKEN = os.environ.get("MORA_GPU_TOKEN", "")

_vision_engine = MoraVisionEngine()
_stats_lock = threading.Lock()
_stats: dict[str, float] = {"started_at": time.time()}


def _record(kind: str, ms: float) -> None:
    with _stats_lock:
        _stats[f"{kind}_n"] = _stats.get(f"{kind}_n", 0) + 1
        _stats[f"{kind}_ms"] = _stats.get(f"{kind}_ms", 0.0) + ms


def gpu_info() -> dict[str, Any]:
    if torch is not None and torch.cuda.is_available():
        idx = torch.cuda.current_device()
        free_b, total_b = torch.cuda.mem_get_info(idx)
        return {
            "backend": "cuda",
            "device_name": torch.cuda.get_device_name(idx),
            "cuda_version": torch.version.cuda,
            "vram_total_mib": round(total_b / 2**20),
            "vram_used_mib": round((total_b - free_b) / 2**20),
            "vram_free_mib": round(free_b / 2**20),
        }
    return {"backend": "cpu", "device_name": f"CPU ({os.cpu_count() or 1} cores)", "cuda_version": None,
            "vram_total_mib": 0, "vram_used_mib": 0, "vram_free_mib": 0}


DEVICE_LABEL = gpu_info()["device_name"]


# ----------------------------------------------------------------------------- app + auth


class TokenAuth(BaseHTTPMiddleware):
    async def dispatch(self, request: Request, call_next):
        path = request.url.path
        if TOKEN and path.startswith("/v1/") and path != "/v1/health" and request.method != "OPTIONS":
            auth = request.headers.get("authorization", "")
            got = auth[7:].strip() if auth.lower().startswith("bearer ") else request.headers.get("x-mora-gpu-token", "")
            if not hmac.compare_digest(got.encode(), TOKEN.encode()):
                return JSONResponse({"detail": "missing or invalid GPU node token"}, status_code=401)
        return await call_next(request)


app = FastAPI(title="Mora GPU Compute Service", version=VERSION)
app.add_middleware(TokenAuth)
app.add_middleware(CORSMiddleware, allow_origins=["*"], allow_methods=["*"], allow_headers=["*"],
                   expose_headers=["*"])


@app.exception_handler(media.SourceError)
async def _source_error(_: Request, exc: media.SourceError):
    return JSONResponse({"detail": exc.detail}, status_code=exc.status)


@app.exception_handler(darkroom.PipelineError)
async def _pipeline_error(_: Request, exc: darkroom.PipelineError):
    return JSONResponse({"detail": str(exc)}, status_code=400)


_JSON_FIELDS = ("recipe", "params", "stages", "options", "source_paths", "stocks", "exif")


async def read_request(request: Request) -> tuple[dict, list[tuple[str, bytes]]]:
    """Merge query params, JSON body or multipart form fields (JSON-decoding structured fields); collect files."""
    fields: dict[str, Any] = dict(request.query_params)
    uploads: list[tuple[str, bytes]] = []
    ctype = request.headers.get("content-type", "")
    if "application/json" in ctype:
        body = await request.json()
        if not isinstance(body, dict):
            raise HTTPException(400, "JSON body must be an object")
        fields.update(body)
    elif "multipart/form-data" in ctype or "x-www-form-urlencoded" in ctype:
        form = await request.form()
        for key, val in form.multi_items():
            if isinstance(val, UploadFile):
                uploads.append((val.filename or key, await val.read()))
            elif key == "source_paths" and not val.lstrip().startswith("["):
                fields[key] = [*(fields[key] if isinstance(fields.get(key), list) else []), val]
            else:
                fields[key] = val
    for k in _JSON_FIELDS:
        v = fields.get(k)
        if isinstance(v, str) and v.strip()[:1] in ("{", "["):
            try:
                fields[k] = json.loads(v)
            except json.JSONDecodeError as exc:
                raise HTTPException(400, f"invalid JSON in '{k}': {exc}") from exc
    for k in ("options", "recipe"):
        if isinstance(fields.get(k), dict):
            fields = {**fields[k], **{kk: vv for kk, vv in fields.items() if kk != k}}
    return fields, uploads


def one_source(fields: dict, uploads: list[tuple[str, bytes]]) -> media.Source:
    up = uploads[0] if uploads else (None, None)
    return media.resolve_source(fields.get("source_path"), up[1], up[0])


def _headers(extra: dict | None = None, elapsed_ms: float | None = None) -> dict[str, str]:
    h = {"X-Mora-Compute-Node": NODE_NAME, "X-Mora-Compute-Device": DEVICE_LABEL}
    if elapsed_ms is not None:
        h["X-Mora-Elapsed-Ms"] = str(elapsed_ms)
    for k, v in (extra or {}).items():
        if v is not None:
            h[k] = v if isinstance(v, str) else json.dumps(v, separators=(",", ":"))
    return h


# ----------------------------------------------------------------------------- health + manifest


@app.get("/v1/health")
def health() -> JSONResponse:
    info = gpu_info()
    with _stats_lock:
        s = dict(_stats)
    avg = {k: round(s.get(f"{k}_ms", 0) / s[f"{k}_n"], 1) if s.get(f"{k}_n") else 0.0
           for k in ("thumbnail", "vision", "darkroom")}
    cat = spektra.catalog()
    return JSONResponse({
        "status": "ok",
        "version": VERSION,
        "node_name": NODE_NAME,
        "gpu": info,
        "auth_required": bool(TOKEN),
        "nas_mount_root": media.NAS_ROOT or None,
        "capabilities": ["media.thumbnail", "media.video_poster", "vision.analyzer"]
        + (["darkroom.pipeline", "darkroom.lut_bake"] if spektra.AVAILABLE else []),
        "engines": {
            "thumbnail": f"torch-{info['backend']}",
            "spektrafilm": {"available": spektra.AVAILABLE, "version": spektra.VERSION,
                            "film_stocks": len(cat["films"]), "print_papers": len(cat["papers"]),
                            "grain": "cuda" if spektra.CUDA else "cpu"},
            "vision": _vision_engine.status_summary(),
            "rawpy": media.rawpy is not None,
            "heif": media.pillow_heif is not None,
            "ffmpeg": os.path.exists(media.FFMPEG),
        },
        "caches": {"working": darkroom.WORKING.stats(), "stages": darkroom.STAGES.stats(),
                   "film_taps": spektra.FILM_TAPS.stats()},
        "metrics": {
            "thumbnails_rendered": int(s.get("thumbnail_n", 0)),
            "vision_analyzed": int(s.get("vision_n", 0)),
            "darkroom_rendered": int(s.get("darkroom_n", 0)),
            "avg_thumbnail_ms": avg["thumbnail"],
            "avg_vision_ms": avg["vision"],
            "avg_darkroom_ms": avg["darkroom"],
            "uptime_seconds": round(time.time() - s["started_at"]),
        },
    })


def build_manifest() -> dict:
    data = json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))
    if PUBLIC_URL:
        data["endpoint_url"] = PUBLIC_URL
    if spektra.AVAILABLE:
        dk = darkroom.catalog_manifest()
        data["darkroom"] = dk
        data["darkroom"]["custom_filter_errors"] = custom_errors()
        spec = next(s for s in dk["stages"] if s["id"] == "spektrafilm")
        data["ui_schema"]["controls"] = spec["controls"]
    return data


@app.get("/v1/manifest")
def manifest() -> JSONResponse:
    return JSONResponse(build_manifest())


# ----------------------------------------------------------------------------- media + vision


@app.post("/v1/media/thumbnail")
async def render_thumbnail(request: Request) -> Response:
    fields, uploads = await read_request(request)
    src = one_source(fields, uploads)
    max_edge = int(fields.get("max_edge") or 480)
    quality = int(fields.get("quality") or 82)
    if not 64 <= max_edge <= 4096 or not 30 <= quality <= 98:
        raise HTTPException(400, "max_edge must be 64..4096 and quality 30..98")

    def work():
        t0 = time.perf_counter()
        img, how = media.decode_display(src, max_edge)
        data, mt = darkroom.encode(darkroom.ff.from_pil(img), "webp", quality)
        return data, mt, img.size, how, round((time.perf_counter() - t0) * 1000, 1)

    try:
        data, mt, (w, h), how, ms = await run_in_threadpool(work)
    except media.SourceError:
        raise
    except Exception as exc:
        raise HTTPException(422, f"thumbnail decode/render failed: {exc}") from exc
    _record("thumbnail", ms)
    return Response(data, media_type=mt, headers=_headers({
        "X-Mora-Decoder": how, "X-Mora-Output-Width": str(w), "X-Mora-Output-Height": str(h),
        "X-Mora-Source-Kind": src.kind}, ms))


@app.post("/v1/media/video-proxy")
async def render_video_proxy(request: Request) -> Response:
    fields, uploads = await read_request(request)
    src = one_source(fields, uploads)
    max_height = int(fields.get("max_height") or 1080)
    if not 360 <= max_height <= 2160:
        raise HTTPException(400, "max_height must be 360..2160")

    def work():
        t0 = time.perf_counter()
        data = media.transcode_video_proxy(src, max_height)
        return data, round((time.perf_counter() - t0) * 1000, 1)

    try:
        data, ms = await run_in_threadpool(work)
    except media.SourceError:
        raise
    except Exception as exc:
        raise HTTPException(422, f"video proxy transcode failed: {exc}") from exc
    return Response(data, media_type="video/mp4", headers=_headers({"X-Mora-Decoder": "ffmpeg-h264-faststart"}, ms))


@app.post("/v1/vision/analyze")
async def vision_analyze(request: Request) -> JSONResponse:
    fields, uploads = await read_request(request)
    src = one_source(fields, uploads)

    def work():
        t0 = time.perf_counter()
        img, how = media.decode_display(src, 1024)
        decode_ms = round((time.perf_counter() - t0) * 1000, 1)
        res = _vision_engine.analyze_image(img)
        res["decoder"], res["decode_ms"] = how, decode_ms
        return res

    try:
        result = await run_in_threadpool(work)
    except media.SourceError:
        raise
    except Exception as exc:
        raise HTTPException(500, f"vision analyze failed: {exc}") from exc
    _record("vision", float(result.get("elapsed_ms", 0.0)) + result["decode_ms"])
    return JSONResponse(result)


class EmbedTextBody(BaseModel):
    query: str


@app.post("/v1/vision/embed-text")
def vision_embed_text(body: EmbedTextBody) -> JSONResponse:
    if not body.query.strip():
        raise HTTPException(400, "query must not be empty")
    t0 = time.perf_counter()
    try:
        vec = _vision_engine.embed_text(body.query)
    except Exception as exc:
        raise HTTPException(500, f"embed-text failed: {exc}") from exc
    return JSONResponse({"query": body.query, "embedding": vec, "dim": len(vec),
                         "elapsed_ms": round((time.perf_counter() - t0) * 1000.0, 1)})


# ----------------------------------------------------------------------------- darkroom


def _require_spektra():
    if not spektra.AVAILABLE:
        raise HTTPException(503, "spektrafilm optical engine is not installed on this compute node")


async def _run_render(src: media.Source, stages, opts: dict) -> Response:
    try:
        data, mt, meta = await run_in_threadpool(darkroom.render, src, stages, opts)
    except (media.SourceError, darkroom.PipelineError):
        raise
    except ValueError as exc:
        raise HTTPException(400, str(exc)) from exc
    except Exception as exc:
        traceback.print_exc()
        raise HTTPException(500, f"darkroom render failed: {type(exc).__name__}: {exc}") from exc
    _record("darkroom", meta["elapsed_ms"])
    extra = {
        "X-Mora-Engine": f"spektrafilm-{spektra.VERSION}",
        "X-Mora-Mode": meta["mode"],
        "X-Mora-Quality": meta["quality"],
        "X-Mora-Film-Stock": meta.get("film_stock"),
        "X-Mora-Print-Paper": meta.get("print_paper") or ("direct_scan" if meta.get("film_stock") else None),
        "X-Mora-Edge-Code": meta.get("edge_code"),
        "X-Mora-Crop": meta.get("crop"),
        "X-Mora-Test-Strip": meta.get("test_strip"),
        "X-Mora-Output-Width": str(meta["width"]) if "width" in meta else None,
        "X-Mora-Output-Height": str(meta["height"]) if "height" in meta else None,
    }
    if meta["mode"] == "export":
        stem = re.sub(r"[^A-Za-z0-9._-]+", "_", Path(src.name).stem) or "export"
        extra["Content-Disposition"] = f'attachment; filename="{stem}_mora.jpg"'
    return Response(data, media_type=mt, headers=_headers(extra, meta["elapsed_ms"]))


@app.post("/v1/darkroom/pipeline")
async def darkroom_pipeline(request: Request) -> Response:
    _require_spektra()
    fields, uploads = await read_request(request)
    src = one_source(fields, uploads)
    stages = fields.get("stages") or [{"plugin": "spektrafilm", "params": fields.get("params") or {}}]
    return await _run_render(src, stages, fields)


@app.post("/v1/darkroom/preview")
async def darkroom_preview_legacy(request: Request) -> Response:
    """v0.3 compatibility: `file|source_path` + `params` JSON form field, ?max_edge=&quality=&fmt=."""
    _require_spektra()
    fields, uploads = await read_request(request)
    src = one_source(fields, uploads)
    p = dict(fields.get("params") or {})
    opts = {"mode": "preview", "max_dim": int(fields.get("max_edge") or 1080),
            "format": "jpeg" if str(fields.get("fmt", "webp")).lower() in ("jpeg", "jpg") else "webp",
            "jpeg_quality": int(fields.get("quality") or 88), "quality": p.pop("quality", None)}
    return await _run_render(src, [{"plugin": "spektrafilm", "params": p}], opts)


@app.post("/v1/darkroom/contact-sheet")
async def darkroom_contact_sheet(request: Request) -> Response:
    _require_spektra()
    fields, uploads = await read_request(request)
    paths = fields.get("source_paths") or ([fields["source_path"]] if fields.get("source_path") else [])
    if isinstance(paths, str):
        paths = [paths]
    sources = [media.resolve_source(p) for p in paths] + [media.resolve_source(None, b, n) for n, b in uploads]
    if not sources:
        raise HTTPException(400, "provide source_path(s) or upload file(s)")
    if len(sources) > 72:
        raise HTTPException(400, "at most 72 frames per contact sheet")
    try:
        data, mt, meta = await run_in_threadpool(darkroom.contact_sheet, sources, fields.get("stages"), fields)
    except (media.SourceError, darkroom.PipelineError):
        raise
    except ValueError as exc:
        raise HTTPException(400, str(exc)) from exc
    except Exception as exc:
        traceback.print_exc()
        raise HTTPException(500, f"contact sheet failed: {type(exc).__name__}: {exc}") from exc
    _record("darkroom", meta["elapsed_ms"])
    return Response(data, media_type=mt, headers=_headers({"X-Mora-Contact-Sheet": meta}, meta["elapsed_ms"]))


def _lut_response(strip, sp: dict, fmt: str, t0: float, cache_control: str | None = None) -> Response:
    title = f"Mora SpektraFilm {sp['film_stock']} / {sp['print_paper'] or 'direct scan'}"
    data, mt = darkroom.lut_payload(strip, fmt, title)
    n = strip.shape[0]
    extra = {"X-Mora-Lut-Size": str(n), "X-Mora-Lut-Layout": f"strip {n * n}x{n}: x=b*{n}+r, y=g",
             "X-Mora-Film-Stock": sp["film_stock"], "X-Mora-Print-Paper": sp["print_paper"] or "direct_scan"}
    if fmt == "cube":
        extra["Content-Disposition"] = f'attachment; filename="{sp["film_stock"]}_{n}.cube"'
    if cache_control:
        extra["Cache-Control"] = cache_control
    return Response(data, media_type=mt, headers=_headers(extra, round((time.perf_counter() - t0) * 1000, 1)))


@app.post("/v1/darkroom/bake-lut")
async def darkroom_bake_lut(request: Request) -> Response:
    _require_spektra()
    t0 = time.perf_counter()
    fields, _ = await read_request(request)
    params = fields.get("params")
    if params is None and isinstance(fields.get("stages"), list):
        params = next((s.get("params") or {} for s in fields["stages"] if s.get("plugin") == "spektrafilm"), None)
    size = int(fields.get("size") or 33)
    if not 9 <= size <= 65:
        raise HTTPException(400, "size must be 9..65")
    try:
        strip, sp = await run_in_threadpool(darkroom.bake, params or {}, size)
    except ValueError as exc:
        raise HTTPException(400, str(exc)) from exc
    return _lut_response(strip, sp, str(fields.get("format") or "cube"), t0)


@app.get("/v1/darkroom/preset-luts/{stock}")
async def darkroom_preset_lut(stock: str, format: str = "webgl_png", print_paper: str = "auto", size: int = 33) -> Response:
    _require_spektra()
    t0 = time.perf_counter()
    if not 9 <= size <= 65:
        raise HTTPException(400, "size must be 9..65")
    try:
        strip, sp = await run_in_threadpool(darkroom.preset_lut, stock, print_paper, size)
    except ValueError as exc:
        raise HTTPException(404, str(exc)) from exc
    return _lut_response(strip, sp, format, t0, "public, max-age=86400")


@app.post("/v1/darkroom/extract-xmp")
async def darkroom_extract_xmp(request: Request) -> JSONResponse:
    fields, uploads = await read_request(request)
    src = one_source(fields, uploads)
    data = src.data if src.data is not None else Path(src.path).read_bytes()
    try:
        recipe = darkroom.extract_xmp(data)
    except (ValueError, UnicodeDecodeError) as exc:
        raise HTTPException(422, f"MoraRecipe XMP is corrupt: {exc}") from exc
    if recipe is None:
        raise HTTPException(404, "no Mora recipe (xmp:MoraRecipe) found in this file")
    return JSONResponse({"recipe": recipe, "source_name": src.name})


@app.get("/v1/luts")
def luts_list() -> JSONResponse:
    return JSONResponse({"luts": cube_lut.list_luts()})


@app.post("/v1/luts")
async def luts_upload(request: Request) -> JSONResponse:
    fields, uploads = await read_request(request)
    if not uploads:
        raise HTTPException(400, "upload a .cube file as multipart 'file'")
    name, data = uploads[0]
    if len(data) > 64 * 2**20:
        raise HTTPException(413, ".cube file too large (64 MiB max)")
    try:
        meta = cube_lut.add_lut(name, data.decode("utf-8", errors="replace"), fields.get("name"))
    except ValueError as exc:
        raise HTTPException(422, f"invalid .cube: {exc}") from exc
    return JSONResponse(meta, status_code=201)


@app.delete("/v1/luts/{lut_id}")
def luts_delete(lut_id: str) -> JSONResponse:
    if not cube_lut.delete_lut(lut_id):
        raise HTTPException(404, f"unknown lut_id '{lut_id}'")
    return JSONResponse({"deleted": lut_id})


# ----------------------------------------------------------------------------- main


def register_with_core(mora_server: str, endpoint_url: str) -> None:
    data = build_manifest()
    data["endpoint_url"] = endpoint_url.rstrip("/")
    req = urllib.request.Request(f"{mora_server.rstrip('/')}/api/v1/plugins/register", data=json.dumps(data).encode(),
                                 method="POST", headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=10) as resp:
            print(f"[mora-gpu] registered with Mora Core ({resp.status}) at {mora_server}")
    except Exception as exc:
        print(f"[mora-gpu] core registration skipped ({exc})")


def main() -> None:
    global PUBLIC_URL
    parser = argparse.ArgumentParser(description="Mora GPU Compute Node Service")
    parser.add_argument("--host", default="0.0.0.0")
    parser.add_argument("--port", type=int, default=8120)
    parser.add_argument("--public-url", default=PUBLIC_URL)
    parser.add_argument("--mora-server", default=os.environ.get("MORA_SERVER_URL", ""))
    args = parser.parse_args()
    if args.public_url:
        PUBLIC_URL = args.public_url
    if args.mora_server and PUBLIC_URL:
        register_with_core(args.mora_server, PUBLIC_URL)
    if spektra.AVAILABLE:
        threading.Thread(target=darkroom.warm_presets, daemon=True).start()
    uvicorn.run(app, host=args.host, port=args.port, log_level="info")


if __name__ == "__main__":
    main()
