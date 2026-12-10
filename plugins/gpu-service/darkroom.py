"""Mora optical darkroom: ordered multi-stage pipeline (geometry -> raw_develop -> spektrafilm -> cube_lut -> film_frame ->
custom filters) with zero-copy in-process handoff, prefix-hash stage caching, and the darkroom modes
(preview / export+XMP / crop100 / test_strip / contact sheets / LUT bakes)."""

from __future__ import annotations

import html
import io
import json
import math
import os
import re
import struct
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageOps

import media
import spektra
from cache import ArrayCache, hkey
from filters import custom_filters, with_defaults
from filters import cube_lut as cube_lut_mod
from filters import film_frame as ff
from filters import geometry
from filters import raw_develop
from mora_plugin_sdk import slider, toggle

CACHE_DIR = Path(os.environ.get("MORA_GPU_CACHE_DIR", Path(__file__).resolve().parent / "cache"))
WORKING = ArrayCache(ram_bytes=2 * 2**30, disk_dir=str(CACHE_DIR / "raw_linear"), disk_bytes=8 * 2**30)
STAGES = ArrayCache(ram_bytes=1 * 2**30)
PRESET_DIR = CACHE_DIR / "preset_luts" / str(spektra.VERSION)
TOP_STOCKS = ["kodak_portra_400", "kodak_portra_160", "kodak_gold_200", "kodak_ektar_100", "kodak_ultramax_400",
              "fujifilm_pro_400h", "fujifilm_xtra_400", "kodak_vision3_500t", "fujifilm_velvia_100"]
MODES = ("preview", "export", "crop100", "test_strip")

try:
    import colour

    PROPHOTO_TO_SRGB = colour.matrix_RGB_to_RGB(colour.RGB_COLOURSPACES["ProPhoto RGB"], colour.RGB_COLOURSPACES["sRGB"],
                                                chromatic_adaptation_transform="Bradford").astype(np.float32)
except Exception:
    PROPHOTO_TO_SRGB = np.array([[2.0341926, -0.7274198, -0.3067728], [-0.2288242, 1.2317402, -0.0029160],
                                 [-0.0085588, -0.1532900, 1.1618488]], np.float32)

SPEKTRA_SPEC = {
    "id": "spektrafilm",
    "name": "SpektraFilm Optical Print",
    "kind": "builtin",
    "description": "Spectral film exposure, development, enlarger printing and scanning (andreavolpato/spektrafilm).",
    "controls": [
        {"key": "film_stock", "type": "select", "label": "Film Stock", "default": "kodak_portra_400", "options": []},
        {"key": "print_paper", "type": "select", "label": "Print Paper", "default": "auto", "options": []},
        {"key": "quality", "type": "select", "label": "Quality", "default": "fast",
         "options": [{"value": "fast", "label": "Fast (LUT enlarger/scanner)"}, {"value": "full", "label": "Full spectral"}]},
        slider("exposure_ev", "Camera Exposure (EV)", -3.0, 3.0, 0.0, 0.1),
        toggle("auto_exposure", "Auto Exposure", True),
        slider("wb_temp_shift", "Temperature Shift", -100, 100, 0, 1),
        slider("wb_tint_shift", "Tint Shift", -100, 100, 0, 1),
        slider("halation", "Halation", 0.0, 2.0, 1.0, 0.05),
        slider("grain", "Grain", 0.0, 2.0, 1.0, 0.05),
        slider("grain_seed", "Grain Seed", 0, 9999, 0, 1),
        slider("pro_mist", "Black Pro-Mist", 0.0, 1.5, 0.0, 0.125),
        slider("dir_couplers", "DIR Couplers", 0.0, 2.0, 1.0, 0.05),
        slider("enlarger_y", "Enlarger Yellow (CC)", -30, 30, 0, 1),
        slider("enlarger_m", "Enlarger Magenta (CC)", -30, 30, 0, 1),
        slider("print_exposure", "Print Exposure (stops, + = denser)", -2.0, 2.0, 0.0, 0.05),
        slider("preflash", "Pre-flash", 0.0, 1.0, 0.0, 0.01),
        slider("developer_exhaustion", "Developer Exhaustion", 0.0, 1.0, 0.0, 0.01),
    ],
}
BUILTIN_SRGB = {"cube_lut": cube_lut_mod.cube_lut, "film_frame": ff.film_frame}


class PipelineError(ValueError):
    pass


@dataclass
class Frame:
    data: np.ndarray
    space: str  # 'linear_prophoto' | 'linear_srgb' | 'srgb'


# ----------------------------------------------------------------------------- color helpers


def as_srgb(f: Frame) -> np.ndarray:
    if f.space == "srgb":
        return f.data
    x = f.data @ PROPHOTO_TO_SRGB.T if f.space == "linear_prophoto" else f.data
    x = np.clip(x, 0.0, 1.0)
    return np.where(x <= 0.0031308, x * 12.92, 1.055 * np.power(x, 1 / 2.4) - 0.055).astype(np.float32)


def _wb_shift(img: np.ndarray, space: str, sp: dict) -> tuple[np.ndarray, str]:
    t, m = sp["wb_temp_shift"] / 100.0, sp["wb_tint_shift"] / 100.0
    if not t and not m:
        return img, space
    img, space = raw_develop.linearize(img, space)
    return img * np.exp2(np.array([0.25 * t, -0.2 * m, -0.25 * t], np.float32)), space


# ----------------------------------------------------------------------------- sources + working buffers


def _decode_wb(stages: list[dict]) -> str:
    for st in stages:
        if st["plugin"] == "raw_develop":
            wb = (st["params"] or {}).get("white_balance") or "camera"
            if wb not in media.WB_MODES:
                raise PipelineError(f"unknown white_balance '{wb}'")
            return wb if wb in ("daylight", "cloudy", "tungsten") else "camera"
    return "camera"


def load_working(src: media.Source, max_dim: int, wb: str, base: Frame | None = None, f32: bool = True) -> Frame:
    """Linear RAW demosaic / decoded image at <= max_dim (0 = native), RAM + SSD LRU cached as float16.
    Smaller sizes are derived from `base` or a cached native decode instead of re-demosaicing."""
    wb = wb if src.kind == "raw" else "camera"
    space = "linear_prophoto" if src.kind == "raw" else "srgb"
    key = hkey(src.key, wb, max_dim)
    arr = WORKING.get(key)
    if arr is None:
        if max_dim:
            big = base.data if base is not None else WORKING.get(hkey(src.key, wb, 0))
            if big is not None and max(big.shape[:2]) >= max_dim:
                arr = media.resize_array(big.astype(np.float32), max_dim).astype(np.float16)
        if arr is None:
            data, space = media.decode_linear(src, max_dim, wb)
            arr = data.astype(np.float16)
        WORKING.put(key, arr, disk=src.kind == "raw")
    return Frame(arr.astype(np.float32) if f32 else arr, space)


_EXIF: dict[str, dict] = {}


def _exif(src: media.Source) -> dict:
    if src.key not in _EXIF:
        if len(_EXIF) > 4096:
            _EXIF.clear()
        _EXIF[src.key] = media.read_exif(src)
    return _EXIF[src.key]


# ----------------------------------------------------------------------------- stage runner


def normalize_stages(stages, mode: str = "preview") -> list[dict]:
    if not isinstance(stages, list) or not stages:
        raise PipelineError("stages must be a non-empty list of {plugin, enabled, params}")
    customs = custom_filters()
    out = []
    for st in stages:
        if not isinstance(st, dict) or not st.get("plugin"):
            raise PipelineError("each stage needs a 'plugin'")
        if st.get("enabled", True) is False:
            continue
        pid = str(st["plugin"])
        if pid not in ("geometry", "raw_develop", "spektrafilm", *BUILTIN_SRGB, *customs):
            raise PipelineError(f"unknown stage plugin '{pid}'")
        params = dict(st.get("params") or {})
        if pid == "geometry":
            try:
                params = geometry.normalize(params)
            except (TypeError, ValueError) as exc:
                raise PipelineError(f"geometry: {exc}") from None
            if geometry.is_identity(params):
                continue
        out.append({"plugin": pid, "params": params})
    # Geometry always runs first: it commutes with the per-pixel develop and must precede the film
    # (halation, grain, frames and auto exposure all see the cropped/rotated frame).
    return sorted(out, key=lambda s: s["plugin"] != "geometry")


def _identity(st: dict, quality: str) -> str:
    extra = ""
    if st["plugin"] == "spektrafilm":
        extra = st["params"].get("quality") or quality
    elif st["plugin"] not in ("geometry", "raw_develop", *BUILTIN_SRGB):
        extra = custom_filters()[st["plugin"]][1]  # mtime: edits to a custom filter invalidate its cache
    return json.dumps([st["plugin"], st["params"], extra], sort_keys=True, default=str)


def _out_space(plugin: str, in_space: str) -> str:
    if plugin == "raw_develop":
        return "linear_srgb" if in_space == "srgb" else in_space
    return "srgb"


def _film_ctx(ctx: dict, sp: dict) -> None:
    cat = spektra.catalog()
    film = cat["films"][sp["film_stock"]]
    ctx.update(film_stock=sp["film_stock"], film_name=film["name"], edge_code=film["edge_code"], slide=film["slide"],
               print_paper=sp["print_paper"], paper_name=cat["papers"].get(sp["print_paper"] or "", {}).get("name"))


def _ae(stages_before: list[dict], sp: dict, ctx: dict) -> float:
    key = hkey("ae", ctx["proxy_key"], *[_identity(s, ctx["quality"]) for s in stages_before], sp["wb_temp_shift"], sp["wb_tint_shift"])
    if key not in ctx["ae_memo"]:
        f = run_stages(ctx["proxy"], stages_before, dict(ctx, mode="proxy"), None)
        img, space = _wb_shift(f.data, f.space, sp)
        if len(ctx["ae_memo"]) > 4096:
            ctx["ae_memo"].clear()
        ctx["ae_memo"][key] = spektra.measure_ae(img, space)
    return ctx["ae_memo"][key]


_AE_MEMO: dict = {}


def _spektra_stage(f: Frame, params: dict, ctx: dict, stages_before: list[dict], in_key: str | None) -> Frame:
    sp = spektra.normalize(params)
    quality = params.get("quality") or ctx["quality"]
    ae = _ae(stages_before, sp, ctx) if sp["auto_exposure"] else 0.0
    img, space = _wb_shift(f.data, f.space, sp)
    cmy = spektra.film_stage(img, space, sp, quality, ctx["pixel_size_um"], ae, in_key)
    return Frame(spektra.print_stage(cmy, sp, quality, ctx["pixel_size_um"], space, ae), "srgb")


def run_stages(frame: Frame, stages: list[dict], ctx: dict, prefix: str | None) -> Frame:
    h = prefix
    for i, st in enumerate(stages):
        pid, params = st["plugin"], st["params"]
        in_key = h
        h = hkey(h, _identity(st, ctx["quality"])) if h else None
        if pid == "spektrafilm":
            _film_ctx(ctx, spektra.normalize(params))
        if h and (hit := STAGES.get(h)) is not None:
            frame = Frame(hit, _out_space(pid, frame.space))
            continue
        if pid == "raw_develop":
            frame = Frame(*raw_develop.apply(frame.data, frame.space, params, ctx))
        elif pid == "spektrafilm":
            frame = _spektra_stage(frame, params, ctx, stages[:i], in_key)
        else:
            fn = BUILTIN_SRGB.get(pid) or custom_filters()[pid][0]
            out = fn(as_srgb(frame), with_defaults(fn.mora_filter, params), ctx)
            frame = Frame(np.clip(np.asarray(out, dtype=np.float32), 0.0, 1.0), "srgb")
        if h:
            STAGES.put(h, frame.data)
    return frame


def _split_geometry(stages: list[dict]) -> tuple[list[dict], list[dict]]:
    n = sum(s["plugin"] == "geometry" for s in stages)  # normalize_stages put them first
    return stages[:n], stages[n:]


def _geometry(frame: Frame, geo: list[dict], prefix: str | None) -> tuple[Frame, str | None]:
    """Apply the geometry stage(s) to a working buffer (space unchanged), prefix-hash cached like any stage."""
    for st in geo:
        prefix = hkey(prefix, _identity(st, "")) if prefix else None
        hit = STAGES.get(prefix) if prefix else None
        if hit is None:
            hit = geometry.apply(frame.data, st["params"])
            if prefix:
                STAGES.put(prefix, hit)
        frame = Frame(hit, frame.space)
    return frame, prefix


def _ctx(src: media.Source, mode: str, quality: str, stages: list[dict], wb: str, long_edge_full: float, opts: dict,
         base: Frame | None = None, geo: list[dict] = ()) -> dict:
    """`base` is the untransformed working frame (proxy source); `geo` is applied to the proxy so auto WB / AE
    measure the cropped frame."""
    proxy, proxy_key = _geometry(load_working(src, 512, wb, base), geo, hkey(src.key, wb, 512))
    gains: dict[str, np.ndarray] = {}

    def auto_wb(space: str) -> np.ndarray:
        if space not in gains:
            gains[space] = raw_develop.gray_world(proxy.data, proxy.space)
        return gains[space]

    needs_exif = any(s["plugin"] not in ("raw_develop", "spektrafilm", "cube_lut") for s in stages)
    return {
        "mode": mode, "quality": quality, "is_raw": src.kind == "raw", "source_name": src.name,
        "exif": {**(_exif(src) if needs_exif else {}), **(opts.get("exif") or {})},
        "frame_number": opts.get("frame_number"),
        "pixel_size_um": 35000.0 / long_edge_full, "scale": long_edge_full / 1440.0,
        "proxy": proxy, "proxy_key": proxy_key, "ae_memo": _AE_MEMO, "auto_wb": auto_wb,
    }


# ----------------------------------------------------------------------------- encoding + XMP


def encode(img: np.ndarray | Image.Image, fmt: str, quality: int, recipe: dict | None = None, exif: bytes | None = None) -> tuple[bytes, str]:
    im = img if isinstance(img, Image.Image) else ff.to_pil(img)
    buf = io.BytesIO()
    if fmt in ("jpeg", "jpg"):
        kw = {"exif": exif} if exif else {}
        im.save(buf, format="JPEG", quality=quality, subsampling=0, optimize=True, **kw)
        data = buf.getvalue()
        return (embed_xmp(data, recipe) if recipe else data), "image/jpeg"
    if fmt == "png":
        im.save(buf, format="PNG")
        return buf.getvalue(), "image/png"
    im.save(buf, format="WEBP", quality=quality, method=4)
    return buf.getvalue(), "image/webp"


def embed_xmp(jpeg: bytes, recipe: dict) -> bytes:
    payload = html.escape(json.dumps(recipe, separators=(",", ":")), quote=True)
    xmp = ('<?xpacket begin="﻿" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/">'
           '<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" '
           'xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:CreatorTool="Mora Photos Darkroom" '
           f'xmp:MoraRecipe="{payload}"/></rdf:RDF></x:xmpmeta><?xpacket end="w"?>')
    seg = b"http://ns.adobe.com/xap/1.0/\x00" + xmp.encode("utf-8")
    if len(seg) + 2 > 0xFFFF:
        raise PipelineError("recipe too large for a JPEG XMP segment")
    pos = 2  # after SOI, behind JFIF/EXIF APPn segments
    while jpeg[pos] == 0xFF and 0xE0 <= jpeg[pos + 1] <= 0xEF:
        pos += 2 + struct.unpack(">H", jpeg[pos + 2:pos + 4])[0]
    return jpeg[:pos] + b"\xff\xe1" + struct.pack(">H", len(seg) + 2) + seg + jpeg[pos:]


def extract_xmp(data: bytes) -> dict | None:
    m = re.search(rb'MoraRecipe(?:="([^"]*)"|>([^<]*)<)', data)
    if not m:
        return None
    return json.loads(html.unescape((m.group(1) or m.group(2)).decode("utf-8")))


def _exif_bytes(src: media.Source) -> bytes | None:
    try:
        if src.kind == "raw":
            with media.rawpy.imread(src.stream()) as raw:
                th = raw.extract_thumb()
            ex = Image.open(io.BytesIO(th.data)).getexif()
        elif src.kind == "image":
            ex = Image.open(src.stream()).getexif()
        else:
            return None
        ex[0x0112] = 1  # pixels are already upright
        ex.pop(0x0201, None)
        ex.pop(0x0202, None)
        return ex.tobytes()
    except Exception:
        return None


# ----------------------------------------------------------------------------- modes


def _spektra_index(stages: list[dict]) -> int | None:
    return next((i for i, s in enumerate(stages) if s["plugin"] == "spektrafilm"), None)


def render(src: media.Source, stages_in, opts: dict) -> tuple[bytes, str, dict]:
    mode = opts.get("mode") or "preview"
    if mode not in MODES:
        raise PipelineError(f"unknown mode '{mode}' (use {', '.join(MODES)})")
    all_stages = normalize_stages(stages_in, mode)
    geo, stages = _split_geometry(all_stages)
    # "full" = no enlarger/scanner LUTs + cam16ucs gamut mapping: ~5x slower; worth it for small 100 % loupes
    quality = opts.get("quality") or ("full" if mode == "crop100" else "fast")
    wb = _decode_wb(stages)
    t0 = time.perf_counter()
    meta: dict = {"mode": mode, "quality": quality}

    if mode == "crop100":
        stages = [s for s in stages if s["plugin"] != "film_frame"]
        native = load_working(src, 0, wb, f32=False)
        full, crop_key = _geometry(native, geo, hkey(src.key, "w", wb, 0))
        H, W = full.data.shape[:2]
        cs = int(np.clip(int(float(opts.get("crop_size") or 512)), 64, 2048))
        cs_w, cs_h = min(cs, W), min(cs, H)
        x0 = int(np.clip(round(float(opts.get("crop_x", 0.5)) * W - cs_w / 2), 0, W - cs_w))
        y0 = int(np.clip(round(float(opts.get("crop_y", 0.5)) * H - cs_h / 2), 0, H - cs_h))
        pad = 96
        px0, py0, px1, py1 = max(0, x0 - pad), max(0, y0 - pad), min(W, x0 + cs_w + pad), min(H, y0 + cs_h + pad)
        tile = Frame(full.data[py0:py1, px0:px1].astype(np.float32), full.space)
        ctx = _ctx(src, mode, quality, stages, wb, max(W, H), opts, native, geo)
        out = run_stages(tile, stages, ctx, hkey(crop_key, "crop", wb, x0, y0, cs_w, cs_h))
        img = as_srgb(out)[y0 - py0:y0 - py0 + cs_h, x0 - px0:x0 - px0 + cs_w]
        meta.update(crop={"x": x0, "y": y0, "w": cs_w, "h": cs_h, "source_w": W, "source_h": H})
        data, mt = encode(img, opts.get("format") or "webp", int(opts.get("jpeg_quality") or 92))
    else:
        max_dim = int(opts.get("max_dim") or (4096 if mode == "export" else 1440))
        max_dim = int(np.clip(max_dim, 128, 4096 if mode == "export" else 2560))
        base = load_working(src, max_dim, wb)
        prefix = hkey(src.key, "w", wb, max_dim) if mode != "export" else None
        frame, prefix = _geometry(base, geo, prefix)
        long_edge = max(frame.data.shape[:2])
        ctx = _ctx(src, mode, quality, stages, wb, long_edge, opts, base, geo)
        if mode == "test_strip":
            img, strip = _test_strip(frame, stages, ctx, prefix)
            meta["test_strip"] = strip
        else:
            img = as_srgb(run_stages(frame, stages, ctx, prefix))
        meta.update(width=img.shape[1], height=img.shape[0])
        if mode == "export":
            recipe = {"mora_recipe": 1, "engine": f"spektrafilm-{spektra.VERSION}", "stages": all_stages,
                      "source_name": src.name, "exported_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())}
            data, mt = encode(img, "jpeg", int(opts.get("jpeg_quality") or 95), recipe, _exif_bytes(src))
        else:
            data, mt = encode(img, opts.get("format") or "webp", int(opts.get("jpeg_quality") or 88))
    if "film_stock" in ctx:
        meta.update(film_stock=ctx["film_stock"], print_paper=ctx.get("print_paper"), edge_code=ctx["edge_code"])
    meta["elapsed_ms"] = round((time.perf_counter() - t0) * 1000, 1)
    return data, mt, meta


def _test_strip(frame: Frame, stages: list[dict], ctx: dict, prefix: str) -> tuple[np.ndarray, dict]:
    """Five vertical bands at -1..+1 stop, like an enlarger test strip. Negative films vary the enlarger
    (print_exposure, + = denser); slides (no print) vary camera exposure."""
    offsets = [-1.0, -0.5, 0.0, 0.5, 1.0]
    stages = [s for s in stages if s["plugin"] != "film_frame"]
    si = _spektra_index(stages)
    pre, post = (stages, []) if si is None else (stages[:si], stages[si + 1:])
    h = prefix
    for s in pre:
        h = hkey(h, _identity(s, ctx["quality"]))
    base = run_stages(frame, pre, ctx, prefix)
    H, W = base.data.shape[:2]
    edges = np.linspace(0, W, 6).round().astype(int)
    out = np.empty((H, W, 3), np.float32)
    pad = 96
    if si is None:
        lin, space = raw_develop.linearize(base.data, base.space)
        param, base_val = "exposure_ev", 0.0
        for k, ev in enumerate(offsets):
            x0, x1 = edges[k], edges[k + 1]
            out[:, x0:x1] = as_srgb(Frame(lin[:, x0:x1] * np.float32(2 ** ev), space))
    else:
        params = stages[si]["params"]
        sp = spektra.normalize(params)
        _film_ctx(ctx, sp)
        quality = params.get("quality") or ctx["quality"]
        ae = _ae(pre, sp, ctx) if sp["auto_exposure"] else 0.0
        img, space = _wb_shift(base.data, base.space, sp)
        param = "exposure_ev" if sp["scan_film"] else "print_exposure"
        base_val = sp[param]
        cmy = None if sp["scan_film"] else spektra.film_stage(img, space, sp, quality, ctx["pixel_size_um"], ae, h)
        for k, ev in enumerate(offsets):
            x0, x1 = edges[k], edges[k + 1]
            px0, px1 = max(0, x0 - pad), min(W, x1 + pad)
            spk = spektra.normalize({**params, param: base_val + ev})
            if sp["scan_film"]:
                c = spektra.film_stage(np.ascontiguousarray(img[:, px0:px1]), space, spk, quality, ctx["pixel_size_um"], ae)
            else:
                c = cmy[:, px0:px1]
            band = spektra.print_stage(c, spk, quality, ctx["pixel_size_um"], space, ae)
            out[:, x0:x1] = band[:, x0 - px0:x1 - px0]
    res = run_stages(Frame(out, "srgb"), post, ctx, None) if post else Frame(out, "srgb")
    im = ff.to_pil(as_srgb(res))
    d = ImageDraw.Draw(im)
    u = max(W, H) / 100.0
    f = ff.font("mono", 1.9 * u)
    for k, ev in enumerate(offsets):
        x0, x1 = edges[k], edges[k + 1]
        if k:
            d.line([x0, 0, x0, H], fill=(10, 10, 10), width=max(2, int(0.25 * u)))
        label = f"{ev:+.1f} EV".replace("+0.0", "±0.0").replace("-", "−")
        tw = ff.text_w(d, label, f)
        bx, by = (x0 + x1) / 2 - tw / 2, H - 4.2 * u
        d.rounded_rectangle([bx - 0.9 * u, by - 0.6 * u, bx + tw + 0.9 * u, by + 2.6 * u], radius=0.6 * u, fill=(12, 12, 12))
        d.text((bx, by), label, font=f, fill=(245, 242, 235))
    values = [round(base_val + ev, 3) for ev in offsets]
    return ff.from_pil(im), {"param": param, "offsets": offsets, "values": values}


# ----------------------------------------------------------------------------- contact sheets


def _render_cell(src: media.Source, stages: list[dict], cell: int, opts: dict, frame_number=None) -> tuple[np.ndarray, dict]:
    geo, stages = _split_geometry(stages)
    wb = _decode_wb(stages)
    base = load_working(src, cell, wb)
    frame, prefix = _geometry(base, geo, hkey(src.key, "w", wb, cell))
    ctx = _ctx(src, "contact_sheet", opts.get("quality") or "fast", stages, wb, max(frame.data.shape[:2]),
               dict(opts, frame_number=frame_number), base, geo)
    return as_srgb(run_stages(frame, stages, ctx, prefix)), ctx


def contact_sheet(sources: list[media.Source], stages_in, opts: dict) -> tuple[bytes, str, dict]:
    t0 = time.perf_counter()
    kind = opts.get("type") or ("roll" if len(sources) > 1 else "stock_compare")
    stages = [s for s in normalize_stages(stages_in or [{"plugin": "spektrafilm", "params": {}}]) if s["plugin"] != "film_frame"]
    si = _spektra_index(stages)
    if si is None:
        stages.append({"plugin": "spektrafilm", "params": {}})
        si = len(stages) - 1
    workers = int(os.environ.get("MORA_DARKROOM_WORKERS", "4"))
    if kind == "stock_compare":
        films = spektra.catalog()["films"]
        req = opts.get("stocks")
        stocks = list(films) if req == "all" else (req or TOP_STOCKS)
        bad = [s for s in stocks if s not in films]
        if bad:
            raise PipelineError(f"unknown film stocks: {bad}")
        cell = int(np.clip(int(opts.get("cell") or 520), 160, 1024))
        base = stages[si]["params"]

        def one(stock):
            st = [dict(s) for s in stages]
            st[si] = {"plugin": "spektrafilm", "params": {**base, "film_stock": stock,
                                                         "print_paper": base.get("print_paper") if opts.get("keep_paper") else "auto"}}
            return _render_cell(sources[0], st, cell, opts)

        with ThreadPoolExecutor(workers) as ex:
            cells = list(ex.map(one, stocks))
        im = _grid_sheet(cells, sources[0].name)
        meta = {"type": kind, "stocks": stocks}
    elif kind == "roll":
        cell = int(np.clip(int(opts.get("cell") or 600), 240, 1200))
        with ThreadPoolExecutor(workers) as ex:
            cells = list(ex.map(lambda a: _render_cell(a[1], stages, cell, opts, a[0] + 1), enumerate(sources)))
        im = _roll_sheet([c for c, _ in cells], cells[0][1], int(opts.get("per_strip") or 6))
        meta = {"type": kind, "frames": len(sources), "film_stock": cells[0][1]["film_stock"]}
    else:
        raise PipelineError("contact sheet type must be 'stock_compare' or 'roll'")
    data, mt = encode(im, opts.get("format") or "webp", int(opts.get("jpeg_quality") or 90))
    meta.update(width=im.width, height=im.height, elapsed_ms=round((time.perf_counter() - t0) * 1000, 1))
    return data, mt, meta


def _grid_sheet(cells: list[tuple[np.ndarray, dict]], source_name: str) -> Image.Image:
    n = len(cells)
    cols = 3 if n <= 9 else (4 if n <= 16 else 5)
    rows = math.ceil(n / cols)
    cw = max(c.shape[1] for c, _ in cells)
    ch = max(c.shape[0] for c, _ in cells)
    u = cw / 40.0
    gap, label_h, margin, head = round(1.6 * u), round(3.6 * u), round(2.6 * u), round(5 * u)
    W = margin * 2 + cols * cw + (cols - 1) * gap
    H = margin * 2 + head + rows * (ch + label_h) + (rows - 1) * gap
    sheet = Image.new("RGB", (W, H), (17, 15, 14))
    d = ImageDraw.Draw(sheet)
    d.text((margin, margin), "MORA DARKROOM  ·  STOCK COMPARE", font=ff.font("mono", 1.5 * u), fill=(232, 170, 70))
    d.text((margin, margin + 2.2 * u), source_name, font=ff.font("sans", 1.25 * u), fill=(150, 144, 136))
    for i, (img, ctx) in enumerate(cells):
        r, c = divmod(i, cols)
        x = margin + c * (cw + gap)
        y = margin + head + r * (ch + label_h + gap)
        tile = ff.to_pil(img)
        sheet.paste(tile, (x + (cw - tile.width) // 2, y + (ch - tile.height) // 2))
        d.text((x, y + ch + 0.6 * u), ctx["film_name"], font=ff.font("sans_bold", 1.35 * u), fill=(238, 234, 226))
        paper = ctx.get("paper_name") or "Slide · direct scan"
        d.text((x, y + ch + 2.2 * u), paper, font=ff.font("sans", 1.0 * u), fill=(130, 124, 116))
    return sheet


def _roll_sheet(frames: list[np.ndarray], ctx: dict, per_strip: int) -> Image.Image:
    fh = 400
    s = fh / 24.0
    fw = round(36 * s)
    pitch = round(38 * s)
    strip_h = round(35 * s)
    margin, sgap, head = round(10 * s), round(4 * s), round(9 * s)
    n = len(frames)
    nstrips = math.ceil(n / per_strip)
    strip_w = per_strip * pitch + round(4 * s)
    W, H = strip_w + 2 * margin, margin * 2 + head + nstrips * strip_h + (nstrips - 1) * sgap
    sheet = Image.new("RGB", (W, H), (240, 237, 230))
    d = ImageDraw.Draw(sheet)
    paper = ctx.get("paper_name") or "Direct slide scan"
    d.text((margin, margin), f"MORA DARKROOM  ·  ROLL  ·  {ctx['edge_code']}  ·  {n} EXP", font=ff.font("mono", 2.6 * s), fill=(30, 28, 26))
    d.text((margin, margin + 4 * s), f"{ctx['film_name']}  —  {paper}", font=ff.font("sans", 2.2 * s), fill=(110, 106, 100))
    rebate, ink, holes = (24, 22, 20), (226, 206, 160), (6, 6, 6)
    f_edge = ff.font("edge", 1.35 * s)
    for k in range(nstrips):
        y = margin + head + k * (strip_h + sgap)
        x0 = margin
        d.rectangle([x0, y, x0 + strip_w, y + strip_h], fill=rebate)
        ff.perforations(d, x0, x0 + strip_w, y + 2.0 * s, s, holes, phase=x0 + 0.9 * s)
        ff.perforations(d, x0, x0 + strip_w, y + strip_h - 2.0 * s - 2.79 * s, s, holes, phase=x0 + 0.9 * s)
        for j in range(per_strip):
            i = k * per_strip + j
            fx = x0 + round(2 * s) + j * pitch
            if i < n:
                im = ff.to_pil(frames[i])
                if im.height > im.width:
                    im = im.transpose(Image.Transpose.ROTATE_90)
                sheet.paste(ImageOps.fit(im, (fw, fh), Image.Resampling.LANCZOS), (fx, y + round(5.5 * s)))
            if j % 2 == 0:
                d.text((fx + 3 * s, y + 0.35 * s), ctx["edge_code"], font=f_edge, fill=ink)
            num = str(i + 1)
            by = y + strip_h - 1.75 * s
            d.text((fx + fw / 2 - ff.text_w(d, num, f_edge) / 2, by), num, font=f_edge, fill=ink)
            ff.arrow(d, fx + fw - 4.6 * s, by + 0.75 * s, 1.1 * s, ink)
            d.text((fx + fw - 3.4 * s, by), f"{num}A", font=f_edge, fill=ink)
    return sheet


# ----------------------------------------------------------------------------- LUT bakes


def _strip_to_cube(strip: np.ndarray, title: str) -> str:
    n = strip.shape[0]
    bgr = strip.reshape(n, n, n, 3).transpose(1, 0, 2, 3).reshape(-1, 3)  # [g][b][r] -> [b][g][r], r fastest
    buf = io.StringIO()
    buf.write(f'TITLE "{title}"\n# Baked by Mora Photos from spektrafilm {spektra.VERSION}\nLUT_3D_SIZE {n}\n'
              "DOMAIN_MIN 0.0 0.0 0.0\nDOMAIN_MAX 1.0 1.0 1.0\n")
    np.savetxt(buf, bgr, fmt="%.6f")
    return buf.getvalue()


def lut_payload(strip: np.ndarray, fmt: str, title: str) -> tuple[bytes, str]:
    if fmt == "cube":
        return _strip_to_cube(strip, title).encode(), "text/plain; charset=utf-8"
    if fmt in ("webgl_png", "png"):
        return encode(np.ascontiguousarray(strip), "png", 100)[0], "image/png"
    raise PipelineError("format must be 'cube' or 'webgl_png'")


_STRIPS: dict[str, np.ndarray] = {}
_strip_lock = threading.Lock()


def bake(params: dict, size: int = 33) -> tuple[np.ndarray, dict]:
    sp = spektra.normalize(params)
    key = hkey(json.dumps(sp, sort_keys=True), size)
    with _strip_lock:
        hit = _STRIPS.get(key)
    if hit is None:
        hit = spektra.bake_strip(sp, size)
        with _strip_lock:
            if len(_STRIPS) > 256:
                _STRIPS.clear()
            _STRIPS[key] = hit
    return hit, sp


def preset_lut(stock: str, print_paper: str = "auto", size: int = 33) -> tuple[np.ndarray, dict]:
    sp = spektra.normalize({"film_stock": stock, "print_paper": print_paper})
    path = PRESET_DIR / f"{stock}__{sp['print_paper'] or 'slide'}_{size}.npy"
    try:
        return np.load(path), sp
    except (FileNotFoundError, ValueError):
        strip, _ = bake(sp, size)
        PRESET_DIR.mkdir(parents=True, exist_ok=True)
        np.save(path, strip)
        return strip, sp


def warm_presets() -> None:
    t0 = time.perf_counter()
    for stock in spektra.catalog()["films"]:
        try:
            preset_lut(stock)
        except Exception as exc:
            print(f"[mora-gpu] preset LUT {stock} failed: {exc}")
    print(f"[mora-gpu] preset LUTs ready ({time.perf_counter() - t0:.1f}s)")


def catalog_manifest() -> dict:
    cat = spektra.catalog()
    spec = json.loads(json.dumps(SPEKTRA_SPEC))
    spec["controls"][0]["options"] = [{"value": f["id"], "label": f["name"]} for f in cat["films"].values()]
    spec["controls"][1]["options"] = ([{"value": "auto", "label": "Auto (film's target print)"}]
                                      + [{"value": p["id"], "label": p["name"]} for p in cat["papers"].values()]
                                      + [{"value": "direct_scan", "label": "Direct film scan (negatives stay negative)"}])
    luts = cube_lut_mod.list_luts()
    builtins = []
    for fid, fn in BUILTIN_SRGB.items():
        s = json.loads(json.dumps(fn.mora_filter))
        if fid == "cube_lut":
            s["controls"][0]["options"] += [{"value": l["id"], "label": l["name"]} for l in luts]
        builtins.append({**s, "kind": "builtin"})
    customs = [{**fn.mora_filter, "kind": "custom"} for fn, _ in custom_filters().values()]
    return {
        "film_stocks": list(cat["films"].values()),
        "print_papers": list(cat["papers"].values()),
        "stages": [geometry.GEOMETRY_SPEC, raw_develop.SPEC, spec, *builtins, *customs],
        "luts": luts,
        "modes": list(MODES) + ["contact_sheet"],
        "film_frame_styles": list(ff.STYLES),
    }
