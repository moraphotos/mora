"""geometry: lossless flip / 90° rotate, straighten (auto-inscribed, no black corners) and normalized crop.
Works on any [H, W, 3] buffer regardless of color space; runs first so the film sees the final frame."""

from __future__ import annotations

import math

import cv2
import numpy as np

from mora_plugin_sdk import select, slider, toggle

GEOMETRY_SPEC = {
    "id": "geometry",
    "name": "Crop & Rotate",
    "kind": "builtin",
    "description": "Lossless rotation, straighten, flip, and crop applied before film development.",
    "controls": [
        select("rotate_deg", "Rotate", [{"value": v, "label": f"{v}°"} for v in ("0", "90", "180", "270")], "0"),
        slider("straighten", "Straighten (°)", -45.0, 45.0, 0.0, 0.1),
        toggle("flip_h", "Flip Horizontal", False),
        toggle("flip_v", "Flip Vertical", False),
        slider("crop_x", "Crop X", 0.0, 0.95, 0.0, 0.001),
        slider("crop_y", "Crop Y", 0.0, 0.95, 0.0, 0.001),
        slider("crop_w", "Crop Width", 0.05, 1.0, 1.0, 0.001),
        slider("crop_h", "Crop Height", 0.05, 1.0, 1.0, 0.001),
    ],
}

MIN_PX = 16
_ROT_K = {0: 0, 90: -1, 180: 2, 270: 1}  # clockwise degrees -> np.rot90 k


def normalize(p: dict) -> dict:
    """Defaults + type coercion; raises ValueError on an unsupported rotation."""
    rot = int(float(p.get("rotate_deg") or 0)) % 360
    if rot not in _ROT_K:
        raise ValueError(f"rotate_deg must be 0, 90, 180 or 270 (got {p.get('rotate_deg')!r})")

    def num(key, default):
        v = p.get(key)
        return float(default if v is None or v == "" else v)

    return {"rotate_deg": rot, "straighten": num("straighten", 0.0),
            "flip_h": bool(p.get("flip_h")), "flip_v": bool(p.get("flip_v")),
            "crop_x": num("crop_x", 0.0), "crop_y": num("crop_y", 0.0),
            "crop_w": num("crop_w", 1.0), "crop_h": num("crop_h", 1.0)}


def is_identity(p: dict) -> bool:
    return (p["rotate_deg"] == 0 and abs(p["straighten"]) < 1e-4 and not p["flip_h"] and not p["flip_v"]
            and p["crop_x"] <= 0 and p["crop_y"] <= 0 and p["crop_w"] >= 1 and p["crop_h"] >= 1)


def _straighten(img: np.ndarray, deg: float) -> np.ndarray:
    """Rotate clockwise by `deg` (Lightroom sign) and keep the largest same-aspect rectangle with no empty corners."""
    H, W = img.shape[:2]
    t = math.radians(abs(deg))
    s = math.cos(t) + max(W / H, H / W) * math.sin(t)  # shrink factor so the W×H aspect fits inside the rotated frame
    w, h = max(MIN_PX, int(W / s)), max(MIN_PX, int(H / s))
    m = cv2.getRotationMatrix2D((W / 2 - 0.5, H / 2 - 0.5), -deg, 1.0)
    m[0, 2] += (w - W) / 2
    m[1, 2] += (h - H) / 2
    src = img if img.dtype == np.float32 else img.astype(np.float32)
    out = cv2.warpAffine(src, m, (w, h), flags=cv2.INTER_CUBIC, borderMode=cv2.BORDER_REFLECT)
    np.clip(out, src.min(), src.max(), out=out)  # bicubic overshoot must not create negative light
    return out.astype(img.dtype, copy=False)


def apply(img: np.ndarray, params: dict) -> np.ndarray:
    p = normalize(params)
    if is_identity(p):
        return img
    x = img
    if p["flip_h"]:
        x = np.fliplr(x)
    if p["flip_v"]:
        x = np.flipud(x)
    if p["rotate_deg"]:
        x = np.rot90(x, _ROT_K[p["rotate_deg"]])
    if abs(p["straighten"]) >= 1e-4:
        x = _straighten(np.ascontiguousarray(x), float(np.clip(p["straighten"], -45.0, 45.0)))
    H, W = x.shape[:2]
    if p["crop_x"] > 0 or p["crop_y"] > 0 or p["crop_w"] < 1 or p["crop_h"] < 1:
        mw, mh = min(MIN_PX, W), min(MIN_PX, H)
        x0 = int(np.clip(round(p["crop_x"] * W), 0, W - mw))
        y0 = int(np.clip(round(p["crop_y"] * H), 0, H - mh))
        w = int(np.clip(round(p["crop_w"] * W), mw, W - x0))
        h = int(np.clip(round(p["crop_h"] * H), mh, H - y0))
        x = x[y0:y0 + h, x0:x0 + w]
    return np.ascontiguousarray(x)
