#!/usr/bin/env python3
"""
Mora GPU Compute Node Service (CUDA Thumbnails + SpektraFilm Darkroom + Vision AI)

Exposes LAN / Cloud GPU endpoints speaking Mora Plugin Protocol v1:
  - GET  /v1/health            Live GPU/VRAM telemetry, vision status & engine stats
  - GET  /v1/manifest          Plugin manifest + declarative ui_schema
  - POST /v1/media/thumbnail   GPU-accelerated RAW/HEIC/JPEG thumbnail & proxy generator
  - POST /v1/darkroom/preview  Real 81-wavelength spectral optical film emulation (spektrafilm)
  - POST /v1/vision/analyze    Unified GPU Vision pass (SigLIP2 + Faces + Pets + OCR + Quality)
  - POST /v1/vision/embed-text Multilingual text query embedding for instant semantic search
"""

from __future__ import annotations

import argparse
import io
import json
import os
import socket
import threading
import time
import urllib.request
from functools import lru_cache
from pathlib import Path
from typing import Any

import numpy as np
import uvicorn
from fastapi import FastAPI, File, Form, HTTPException, Query, UploadFile
from fastapi.middleware.cors import CORSMiddleware
from fastapi.responses import JSONResponse, Response
from PIL import Image, ImageOps
from pydantic import BaseModel

from vision import MoraVisionEngine

try:
    import pillow_heif

    pillow_heif.register_heif_opener()
except Exception:
    pass

try:
    import rawpy
except Exception:
    rawpy = None

try:
    import torch
    import torch.nn.functional as F
except Exception:
    torch = None
    F = None

try:
    import spektrafilm
    from spektrafilm import digest_params, init_params, simulate

    SPEKTRA_AVAILABLE = True
    SPEKTRA_VERSION = getattr(spektrafilm, "__version__", "0.3.4")
except Exception:
    SPEKTRA_AVAILABLE = False
    SPEKTRA_VERSION = None

MANIFEST_PATH = Path(__file__).resolve().parent / "plugin.json"
RAW_EXTENSIONS = {".arw", ".dng", ".cr2", ".cr3", ".nef", ".raf", ".orf", ".rw2", ".pef"}

NODE_NAME = os.environ.get("MORA_GPU_NODE_NAME", socket.gethostname())
PUBLIC_URL = os.environ.get("MORA_GPU_PUBLIC_URL", "")

_vision_engine = MoraVisionEngine()

_stats_lock = threading.Lock()
_stats = {
    "started_at": time.time(),
    "thumbnails_rendered": 0,
    "darkroom_rendered": 0,
    "vision_analyzed": 0,
    "thumb_total_ms": 0.0,
    "darkroom_total_ms": 0.0,
    "vision_total_ms": 0.0,
}

_darkroom_sem = threading.Semaphore(2)


def gpu_info() -> dict[str, Any]:
    if torch is not None and torch.cuda.is_available():
        idx = torch.cuda.current_device()
        name = torch.cuda.get_device_name(idx)
        free_b, total_b = torch.cuda.mem_get_info(idx)
        used_b = total_b - free_b
        return {
            "backend": "cuda",
            "device_name": name,
            "cuda_version": torch.version.cuda,
            "vram_total_mib": round(total_b / (1024 * 1024)),
            "vram_used_mib": round(used_b / (1024 * 1024)),
            "vram_free_mib": round(free_b / (1024 * 1024)),
        }
    return {
        "backend": "cpu",
        "device_name": f"CPU ({os.cpu_count() or 1} cores)",
        "cuda_version": None,
        "vram_total_mib": 0,
        "vram_used_mib": 0,
        "vram_free_mib": 0,
    }


def decode_image_rgb(raw_bytes: bytes, filename: str) -> Image.Image:
    ext = Path(filename or "").suffix.lower()
    if ext in RAW_EXTENSIONS and rawpy is not None:
        with rawpy.imread(io.BytesIO(raw_bytes)) as raw:
            rgb = raw.postprocess(use_camera_wb=True, output_bps=8, no_auto_bright=False)
        return Image.fromarray(rgb, mode="RGB")

    img = Image.open(io.BytesIO(raw_bytes))
    img = ImageOps.exif_transpose(img)
    if img.mode != "RGB":
        img = img.convert("RGB")
    return img


def gpu_resize_rgb(img: Image.Image, max_edge: int) -> tuple[Image.Image, str]:
    w, h = img.size
    longest = max(w, h)
    if longest <= max_edge:
        return img, gpu_info()["device_name"]

    scale = max_edge / float(longest)
    new_w = max(1, int(round(w * scale)))
    new_h = max(1, int(round(h * scale)))

    if torch is not None and torch.cuda.is_available():
        arr = np.asarray(img, dtype=np.uint8)
        with torch.no_grad():
            tensor = (
                torch.from_numpy(arr)
                .to(device="cuda", dtype=torch.float32, non_blocking=True)
                .permute(2, 0, 1)
                .unsqueeze(0)
            )
            resized = F.interpolate(
                tensor,
                size=(new_h, new_w),
                mode="bicubic",
                align_corners=False,
                antialias=True,
            )
            out = (
                resized.squeeze(0)
                .clamp_(0.0, 255.0)
                .to(torch.uint8)
                .permute(1, 2, 0)
                .cpu()
                .numpy()
            )
            del tensor, resized
        return Image.fromarray(out, mode="RGB"), f"{torch.cuda.get_device_name(0)} (CUDA)"

    return img.resize((new_w, new_h), Image.Resampling.LANCZOS), "CPU (Lanczos)"


@lru_cache(maxsize=64)
def _build_digested_spektra_params(
    film_stock: str,
    print_paper: str,
    exposure_ev: float,
    halation_amount: float,
    grain_amount: float,
    diffusion_strength: float,
    enlarger_y: float,
    enlarger_m: float,
    max_edge: int,
):
    direct_scan = print_paper == "direct_scan"
    paper_id = "kodak_endura_premier" if direct_scan else print_paper
    params = init_params(film_profile=film_stock, print_profile=paper_id)

    params.io.input_color_space = "sRGB"
    params.io.input_cctf_decoding = True
    params.io.output_color_space = "sRGB"
    params.io.output_cctf_encoding = True
    params.io.scan_film = direct_scan

    params.settings.use_enlarger_lut = True
    params.settings.use_scanner_lut = True
    params.settings.preview_max_size = max_edge

    params.camera.exposure_compensation_ev = float(exposure_ev)
    params.camera.auto_exposure = False
    params.camera.diffusion_filter.active = diffusion_strength > 0.01
    if params.camera.diffusion_filter.active:
        params.camera.diffusion_filter.filter_family = "black_pro_mist"
        params.camera.diffusion_filter.strength = float(diffusion_strength)

    params.film_render.halation.active = halation_amount > 0.01
    params.film_render.halation.halation_amount = float(halation_amount)
    params.film_render.halation.scatter_amount = float(min(halation_amount, 1.5))

    params.film_render.grain.active = grain_amount > 0.01
    if params.film_render.grain.active:
        params.film_render.grain.particle_area_um2 = round(0.2 * float(grain_amount), 4)

    params.enlarger.y_filter_shift = float(enlarger_y)
    params.enlarger.m_filter_shift = float(enlarger_m)

    return digest_params(params)


app = FastAPI(title="Mora GPU Compute Service", version="0.3.0")
app.add_middleware(
    CORSMiddleware,
    allow_origins=["*"],
    allow_methods=["*"],
    allow_headers=["*"],
)


@app.get("/v1/health")
def health() -> JSONResponse:
    info = gpu_info()
    with _stats_lock:
        t_cnt = _stats["thumbnails_rendered"]
        d_cnt = _stats["darkroom_rendered"]
        v_cnt = _stats["vision_analyzed"]
        avg_t = round(_stats["thumb_total_ms"] / t_cnt, 1) if t_cnt else 0.0
        avg_d = round(_stats["darkroom_total_ms"] / d_cnt, 1) if d_cnt else 0.0
        avg_v = round(_stats["vision_total_ms"] / v_cnt, 1) if v_cnt else 0.0

    return JSONResponse(
        {
            "status": "ok",
            "node_name": NODE_NAME,
            "gpu": info,
            "capabilities": ["media.thumbnail", "vision.analyzer"]
            + (["darkroom.pipeline"] if SPEKTRA_AVAILABLE else []),
            "engines": {
                "thumbnail": f"torch-{info['backend']}",
                "spektrafilm": {
                    "available": SPEKTRA_AVAILABLE,
                    "version": SPEKTRA_VERSION,
                },
                "vision": _vision_engine.status_summary(),
                "rawpy": rawpy is not None,
            },
            "metrics": {
                "thumbnails_rendered": t_cnt,
                "darkroom_rendered": d_cnt,
                "vision_analyzed": v_cnt,
                "avg_thumbnail_ms": avg_t,
                "avg_darkroom_ms": avg_d,
                "avg_vision_ms": avg_v,
                "uptime_seconds": round(time.time() - _stats["started_at"]),
            },
        }
    )


@app.get("/v1/manifest")
def manifest() -> JSONResponse:
    data = json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))
    if PUBLIC_URL:
        data["endpoint_url"] = PUBLIC_URL
    return JSONResponse(data)


@app.post("/v1/media/thumbnail")
async def render_thumbnail(
    file: UploadFile = File(...),
    max_edge: int = Query(480, ge=64, le=4096),
    quality: int = Query(82, ge=30, le=98),
) -> Response:
    t0 = time.perf_counter()
    raw_bytes = await file.read()
    if not raw_bytes:
        raise HTTPException(status_code=400, detail="empty upload")

    try:
        img = decode_image_rgb(raw_bytes, file.filename or "image.jpg")
        orig_w, orig_h = img.size
        resized, device_label = gpu_resize_rgb(img, max_edge=max_edge)
        out_w, out_h = resized.size

        buf = io.BytesIO()
        resized.save(buf, format="WEBP", quality=quality, method=4)
        webp_bytes = buf.getvalue()
    except Exception as exc:
        raise HTTPException(status_code=422, detail=f"thumbnail decode/render failed: {exc}") from exc

    elapsed_ms = round((time.perf_counter() - t0) * 1000.0, 1)
    with _stats_lock:
        _stats["thumbnails_rendered"] += 1
        _stats["thumb_total_ms"] += elapsed_ms

    return Response(
        content=webp_bytes,
        media_type="image/webp",
        headers={
            "X-Mora-Compute-Node": NODE_NAME,
            "X-Mora-Compute-Device": device_label,
            "X-Mora-Elapsed-Ms": str(elapsed_ms),
            "X-Mora-Original-Width": str(orig_w),
            "X-Mora-Original-Height": str(orig_h),
            "X-Mora-Output-Width": str(out_w),
            "X-Mora-Output-Height": str(out_h),
        },
    )


@app.post("/v1/darkroom/preview")
async def render_darkroom_preview(
    file: UploadFile = File(...),
    params: str = Form("{}"),
    max_edge: int = Query(1080, ge=256, le=4096),
    quality: int = Query(88, ge=40, le=98),
    fmt: str = Query("webp"),
) -> Response:
    if not SPEKTRA_AVAILABLE:
        raise HTTPException(
            status_code=503,
            detail="spektrafilm optical engine is not installed on this compute node",
        )

    t0 = time.perf_counter()
    raw_bytes = await file.read()
    if not raw_bytes:
        raise HTTPException(status_code=400, detail="empty upload")

    try:
        p = json.loads(params) if params else {}
    except json.JSONDecodeError as exc:
        raise HTTPException(status_code=400, detail=f"invalid params JSON: {exc}") from exc

    film_stock = str(p.get("film_stock", "kodak_portra_400"))
    print_paper = str(p.get("print_paper", "kodak_endura_premier"))
    exposure_ev = round(float(p.get("exposure_ev", 0.0)), 2)
    halation_amount = round(float(p.get("halation_amount", 1.0)), 2)
    grain_amount = round(float(p.get("grain_amount", 1.0)), 2)
    diffusion_strength = round(float(p.get("diffusion_strength", 0.0)), 3)
    enlarger_y = round(float(p.get("enlarger_y", 0.0)), 1)
    enlarger_m = round(float(p.get("enlarger_m", 0.0)), 1)

    try:
        img = decode_image_rgb(raw_bytes, file.filename or "image.jpg")
        resized, device_label = gpu_resize_rgb(img, max_edge=max_edge)
        img_np = np.asarray(resized, dtype=np.float32) / 255.0

        with _darkroom_sem:
            digested = _build_digested_spektra_params(
                film_stock=film_stock,
                print_paper=print_paper,
                exposure_ev=exposure_ev,
                halation_amount=halation_amount,
                grain_amount=grain_amount,
                diffusion_strength=diffusion_strength,
                enlarger_y=enlarger_y,
                enlarger_m=enlarger_m,
                max_edge=max_edge,
            )
            rendered = simulate(img_np, digested, digest_params_first=False)

        out_u8 = np.clip(rendered * 255.0, 0.0, 255.0).astype(np.uint8)
        out_img = Image.fromarray(out_u8, mode="RGB")
        buf = io.BytesIO()
        if fmt.lower() == "jpeg" or fmt.lower() == "jpg":
            out_img.save(buf, format="JPEG", quality=min(96, quality), subsampling=0)
            media_type = "image/jpeg"
        else:
            out_img.save(buf, format="WEBP", quality=quality, method=4)
            media_type = "image/webp"
        out_bytes = buf.getvalue()
    except Exception as exc:
        raise HTTPException(status_code=500, detail=f"spektrafilm render failed: {exc}") from exc

    elapsed_ms = round((time.perf_counter() - t0) * 1000.0, 1)
    with _stats_lock:
        _stats["darkroom_rendered"] += 1
        _stats["darkroom_total_ms"] += elapsed_ms

    return Response(
        content=out_bytes,
        media_type=media_type,
        headers={
            "X-Mora-Compute-Node": NODE_NAME,
            "X-Mora-Compute-Device": f"{device_label} + SpektraFilm",
            "X-Mora-Elapsed-Ms": str(elapsed_ms),
            "X-Mora-Engine": f"spektrafilm-{SPEKTRA_VERSION}",
            "X-Mora-Film-Stock": film_stock,
            "X-Mora-Print-Paper": print_paper,
        },
    )


@app.post("/v1/vision/analyze")
async def vision_analyze(file: UploadFile = File(...)) -> JSONResponse:
    raw_bytes = await file.read()
    if not raw_bytes:
        raise HTTPException(status_code=400, detail="empty upload")
    try:
        img = decode_image_rgb(raw_bytes, file.filename or "image.jpg")
        result = _vision_engine.analyze_image(img)
    except Exception as exc:
        raise HTTPException(status_code=500, detail=f"vision analyze failed: {exc}") from exc

    with _stats_lock:
        _stats["vision_analyzed"] += 1
        _stats["vision_total_ms"] += float(result.get("elapsed_ms", 0.0))

    return JSONResponse(result)


class EmbedTextBody(BaseModel):
    query: str


@app.post("/v1/vision/embed-text")
def vision_embed_text(body: EmbedTextBody) -> JSONResponse:
    if not body.query.strip():
        raise HTTPException(status_code=400, detail="query must not be empty")
    t0 = time.perf_counter()
    try:
        vec = _vision_engine.embed_text(body.query)
    except Exception as exc:
        raise HTTPException(status_code=500, detail=f"embed-text failed: {exc}") from exc
    return JSONResponse(
        {
            "query": body.query,
            "embedding": vec,
            "dim": len(vec),
            "elapsed_ms": round((time.perf_counter() - t0) * 1000.0, 1),
        }
    )


def register_with_core(mora_server: str, endpoint_url: str) -> None:
    data = json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))
    data["endpoint_url"] = endpoint_url.rstrip("/")
    req = urllib.request.Request(
        f"{mora_server.rstrip('/')}/api/v1/plugins/register",
        data=json.dumps(data).encode("utf-8"),
        method="POST",
        headers={"Content-Type": "application/json"},
    )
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

    uvicorn.run(app, host=args.host, port=args.port, log_level="info")


if __name__ == "__main__":
    main()
