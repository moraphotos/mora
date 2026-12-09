"""film_frame: print borders that know the upstream film stock and the photo's EXIF.

Styles: 35mm_sprocket (rebate, perforations, DX edge print + frame number), gallery_white (museum matte with
an EXIF stamp), polaroid_classic, minimal_exif_bar. Geometry is in film millimetres, so it scales cleanly
from previews to 4K exports. Drawing helpers are shared with the roll contact sheet.
"""

from __future__ import annotations

import os
import zlib
from functools import lru_cache

import numpy as np
from PIL import Image, ImageDraw, ImageFont, ImageOps

from mora_plugin_sdk import mora_filter, select, slider, toggle

FONT_FILES = {
    "edge": ["NimbusSansNarrow-Bold.otf", "NimbusSans-Bold.otf", "DejaVuSansCondensed-Bold.ttf", "DejaVuSans-Bold.ttf"],
    "mono": ["NimbusMonoPS-Bold.otf", "DejaVuSansMono-Bold.ttf", "Menlo.ttc"],
    "sans": ["NimbusSans-Regular.otf", "DejaVuSans.ttf", "Helvetica.ttc"],
    "sans_bold": ["NimbusSans-Bold.otf", "DejaVuSans-Bold.ttf", "Helvetica.ttc"],
    "serif": ["P052-Roman.otf", "C059-Roman.otf", "DejaVuSerif.ttf", "Times.ttc"],
    "serif_italic": ["P052-Italic.otf", "C059-Italic.otf", "DejaVuSerif-Italic.ttf"],
    "script": ["Z003-MediumItalic.otf", "P052-Italic.otf", "DejaVuSerif-Italic.ttf"],
}
FONT_DIRS = ["/usr/share/fonts", "/usr/local/share/fonts", "/System/Library/Fonts", "/Library/Fonts"]

REBATE = (14, 12, 11)
PERF = (226, 222, 212)
EDGE_INK = (238, 168, 64)


@lru_cache(maxsize=1)
def _font_index() -> dict:
    idx = {}
    for root in FONT_DIRS:
        for d, _, files in os.walk(root):
            for f in files:
                idx.setdefault(f, os.path.join(d, f))
    return idx


@lru_cache(maxsize=256)
def font(role: str, size: int):
    size = max(6, int(size))
    for name in FONT_FILES[role]:
        if path := _font_index().get(name):
            return ImageFont.truetype(path, size)
    return ImageFont.load_default(size)


def to_pil(img: np.ndarray) -> Image.Image:
    return Image.fromarray(np.clip(img * 255.0 + 0.5, 0, 255).astype(np.uint8), "RGB")


def from_pil(im: Image.Image) -> np.ndarray:
    return np.asarray(im.convert("RGB"), dtype=np.float32) / 255.0


def text_w(draw, text, f) -> float:
    return draw.textlength(text, font=f)


# ----------------------------------------------------------------------------- shared 35mm drawing


def perforations(draw, x0: float, x1: float, y_top: float, s: float, color=PERF, phase: float = 0.0):
    """KS perforations (1.98 x 2.79 mm, 4.75 mm pitch) along one rebate starting at y_top (film edge)."""
    w, h, pitch, r = 1.98 * s, 2.79 * s, 4.75 * s, 0.45 * s
    k = int((x0 - phase) // pitch) - 1
    while True:
        x = phase + k * pitch
        if x > x1:
            break
        if x + w >= x0:
            draw.rounded_rectangle([max(x, x0), y_top, min(x + w, x1), y_top + h], radius=r, fill=color)
        k += 1


def arrow(draw, x: float, y_mid: float, size: float, color):
    draw.polygon([(x, y_mid - size / 2), (x + size * 0.8, y_mid), (x, y_mid + size / 2)], fill=color)


def dx_barcode(draw, x: float, y: float, h: float, s: float, seed: str, color):
    bits = zlib.crc32(seed.encode()) | (1 << 31)
    for i in range(22):
        if (bits >> i) & 1 or i % 4 == 0:
            draw.rectangle([x + i * 0.42 * s, y, x + i * 0.42 * s + 0.24 * s, y + h], fill=color)


def edge_label(ctx: dict, params: dict) -> str:
    return (params.get("edge_code") or ctx.get("edge_code") or "MORA FILM").upper()


# ----------------------------------------------------------------------------- styles


def _sprocket(im: Image.Image, p: dict, ctx: dict) -> Image.Image:
    portrait = im.height > im.width
    if portrait:
        im = im.transpose(Image.Transpose.ROTATE_90)
    W, H = im.size
    s = H / 24.0  # px per mm: the image is the 24 mm-high gate
    rebate, gap = round(5.5 * s), round(1.6 * s)
    canvas = Image.new("RGB", (W + 2 * gap, H + 2 * rebate), REBATE)
    canvas.paste(im, (gap, rebate))
    d = ImageDraw.Draw(canvas)
    CW, CH = canvas.size
    perforations(d, 0, CW, 2.0 * s, s, phase=0.9 * s)
    perforations(d, 0, CW, CH - 2.0 * s - 2.79 * s, s, phase=0.9 * s)

    frame = str(p.get("frame_number") or ctx.get("frame_number") or 1)
    code = edge_label(ctx, p)
    f_edge = font("edge", 1.35 * s)
    ty = 0.35 * s
    d.text((gap + 2.5 * s, ty), code, font=f_edge, fill=EDGE_INK)
    tail = f"{frame}A"
    x_tail = CW - gap - 2.5 * s - text_w(d, tail, f_edge)
    d.text((x_tail, ty), tail, font=f_edge, fill=EDGE_INK)
    arrow(d, x_tail - 1.6 * s, ty + 0.75 * s, 1.1 * s, EDGE_INK)
    by = CH - 1.75 * s
    d.text((gap + 2.5 * s, by), frame, font=f_edge, fill=EDGE_INK)
    mid = f"{frame}A"
    xm = CW / 2 - text_w(d, mid, f_edge) / 2
    arrow(d, xm - 1.6 * s, by + 0.75 * s, 1.1 * s, EDGE_INK)
    d.text((xm, by), mid, font=f_edge, fill=EDGE_INK)
    dx_barcode(d, CW - gap - 12.5 * s, by + 0.2 * s, 1.1 * s, s, code, EDGE_INK)
    return canvas.transpose(Image.Transpose.ROTATE_270) if portrait else canvas


def _exif_line(ex: dict) -> str:
    return "   ".join(v for v in (ex.get("focal_length"), ex.get("aperture"), ex.get("shutter"), ex.get("iso")) if v)


def _gallery(im: Image.Image, p: dict, ctx: dict) -> Image.Image:
    W, H = im.size
    u = max(W, H) / 100.0
    side, foot = round(4.5 * u), round(11 * u)
    bg = (248, 246, 241)
    canvas = Image.new("RGB", (W + 2 * side, H + side + foot), bg)
    canvas.paste(im, (side, side))
    d = ImageDraw.Draw(canvas)
    d.rectangle([side - 1, side - 1, side + W, side + H], outline=(222, 219, 211))
    ex = ctx.get("exif") or {}
    y0 = side + H + foot * 0.30
    title = ex.get("camera") or ctx.get("source_name") or "Untitled"
    d.text((side, y0), title, font=font("serif", 2.3 * u), fill=(34, 32, 30))
    sub = "   ·   ".join(v for v in (ex.get("lens"), _exif_line(ex), ex.get("date")) if v)
    d.text((side, y0 + 3.2 * u), sub, font=font("sans", 1.35 * u), fill=(118, 114, 108))
    film = ctx.get("film_name")
    if film:
        f = font("serif_italic", 2.1 * u)
        d.text((side + W - text_w(d, film, f), y0 + 0.15 * u), film, font=f, fill=(34, 32, 30))
        paper = ctx.get("paper_name") or ("Slide film · direct scan" if ctx.get("slide") else "")
        if paper:
            f2 = font("sans", 1.3 * u)
            d.text((side + W - text_w(d, paper, f2), y0 + 3.25 * u), paper, font=f2, fill=(118, 114, 108))
    return canvas


def _polaroid(im: Image.Image, p: dict, ctx: dict) -> Image.Image:
    if p.get("square", True):
        side_len = min(im.size)
        im = ImageOps.fit(im, (side_len, side_len), Image.Resampling.LANCZOS)
    W, H = im.size
    b, foot = round(0.06 * W), round(0.27 * W)
    canvas = Image.new("RGB", (W + 2 * b, H + b + foot), (244, 241, 233))
    canvas.paste(im, (b, b))
    d = ImageDraw.Draw(canvas)
    d.rectangle([b - 1, b - 1, b + W, b + H], outline=(214, 209, 198), width=max(1, W // 500))
    ex = ctx.get("exif") or {}
    caption = p.get("caption") or " · ".join(v for v in (ctx.get("film_name"), ex.get("date")) if v)
    if caption:
        f = font("script", 0.075 * W)
        d.text(((W + 2 * b - text_w(d, caption, f)) / 2, b + H + foot * 0.30), caption, font=f, fill=(42, 44, 70))
    return canvas


def _exif_bar(im: Image.Image, p: dict, ctx: dict) -> Image.Image:
    W, H = im.size
    bar = round(max(W, H) * 0.075)
    dark = p.get("theme") == "dark"
    bg, fg, mute = ((14, 14, 14), (240, 238, 234), (150, 146, 140)) if dark else ((255, 255, 255), (22, 22, 22), (136, 136, 136))
    canvas = Image.new("RGB", (W, H + bar), bg)
    canvas.paste(im, (0, 0))
    d = ImageDraw.Draw(canvas)
    ex = ctx.get("exif") or {}
    pad = bar * 0.42
    d.text((pad, H + bar * 0.22), ex.get("camera") or ctx.get("source_name") or "", font=font("sans_bold", bar * 0.27), fill=fg)
    d.text((pad, H + bar * 0.56), ex.get("lens") or (ex.get("date") or ""), font=font("sans", bar * 0.19), fill=mute)
    right1 = _exif_line(ex) or (ctx.get("film_name") or "")
    right2 = " · ".join(v for v in (ctx.get("film_name") if _exif_line(ex) else None, ex.get("date") if ex.get("lens") else None) if v)
    f1, f2 = font("sans_bold", bar * 0.25), font("sans", bar * 0.19)
    rw = max(text_w(d, right1, f1), text_w(d, right2, f2))
    xr = W - pad - rw
    d.text((xr, H + bar * 0.23), right1, font=f1, fill=fg)
    d.text((xr, H + bar * 0.56), right2, font=f2, fill=mute)
    if right1:
        d.line([xr - pad * 0.6, H + bar * 0.26, xr - pad * 0.6, H + bar * 0.76], fill=mute, width=max(1, bar // 60))
    return canvas


STYLES = {"35mm_sprocket": _sprocket, "gallery_white": _gallery, "polaroid_classic": _polaroid,
          "minimal_exif_bar": _exif_bar}


@mora_filter(id="film_frame", name="Film Frame",
             description="Print borders aware of the upstream film stock and EXIF (edge codes, stamps).",
             controls=[select("style", "Style", list(STYLES), "35mm_sprocket"),
                       slider("frame_number", "Frame Number", 1, 38, 1, 1),
                       select("theme", "Bar Theme", ["light", "dark"], "light"),
                       toggle("square", "Polaroid square crop", True)])
def film_frame(img, params, ctx):
    ctx = dict(ctx, exif={**(ctx.get("exif") or {}), **(params.get("exif") or {})})
    style = STYLES.get(params.get("style") or "35mm_sprocket")
    if style is None:
        raise ValueError(f"unknown film_frame style '{params.get('style')}'")
    return from_pil(style(to_pil(img), params, ctx))
