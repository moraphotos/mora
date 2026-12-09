"""raw_develop: scene-linear basic development (white balance, exposure, tone, saturation)."""

from __future__ import annotations

import numpy as np

from mora_plugin_sdk import select, slider

SPEC = {
    "id": "raw_develop",
    "name": "RAW Develop",
    "kind": "builtin",
    "description": "Scene-linear white balance, exposure and tone before the film is exposed.",
    "controls": [
        select("white_balance", "White Balance", ["camera", "daylight", "cloudy", "tungsten", "auto"], "camera"),
        slider("exposure_ev", "Exposure (EV)", -5.0, 5.0, 0.0, 0.05),
        slider("highlights", "Highlights", -100, 100, 0, 1),
        slider("shadows", "Shadows", -100, 100, 0, 1),
        slider("contrast", "Contrast", -100, 100, 0, 1),
        slider("saturation", "Saturation", -100, 100, 0, 1),
    ],
}

LUMA = {"linear_prophoto": np.array([0.28804, 0.71187, 0.00009], np.float32),
        "linear_srgb": np.array([0.2126, 0.7152, 0.0722], np.float32)}
# Display-referred sources were already balanced in-camera: presets are relative corrections.
NONRAW_WB = {"cloudy": (1.06, 1.0, 0.90), "tungsten": (0.72, 1.0, 1.50)}


def srgb_to_linear(x: np.ndarray) -> np.ndarray:
    return np.where(x <= 0.04045, x / 12.92, ((np.maximum(x, 0.04045) + 0.055) / 1.055) ** 2.4).astype(np.float32)


def linearize(img: np.ndarray, space: str) -> tuple[np.ndarray, str]:
    return (srgb_to_linear(img), "linear_srgb") if space == "srgb" else (img, space)


def gray_world(img: np.ndarray, space: str) -> np.ndarray:
    lin, sp = linearize(img, space)
    y = lin @ LUMA[sp]
    m = (y > 0.01) & (lin.max(-1) < 0.95)
    mean = lin[m].mean(0) if m.sum() > 64 else lin.reshape(-1, 3).mean(0)
    return np.clip(mean[1] / np.maximum(mean, 1e-6), 0.5, 2.0).astype(np.float32)


def _smooth(t):
    t = np.clip(t, 0.0, 1.0)
    return t * t * (3 - 2 * t)


def apply(img: np.ndarray, space: str, p: dict, ctx: dict) -> tuple[np.ndarray, str]:
    x, space = linearize(img, space)
    wb = p.get("white_balance") or "camera"
    gains = np.ones(3, np.float32)
    if wb == "auto":
        gains = ctx["auto_wb"](space)
    elif not ctx.get("is_raw"):
        gains = np.array(NONRAW_WB.get(wb, (1, 1, 1)), np.float32)
    x = x * (gains * np.float32(2.0 ** float(p.get("exposure_ev") or 0)))

    h, s, c = (float(p.get(k) or 0) / 100.0 for k in ("highlights", "shadows", "contrast"))
    luma = LUMA[space]
    if h or s or c:
        y = np.maximum(x @ luma, 1e-6)
        ev = np.log2(y / 0.18)
        ev2 = ev * (1 + 0.5 * c) + h * 1.5 * _smooth(ev / 3.0) + s * 1.5 * _smooth(-ev / 5.0)
        x = x * np.exp2(ev2 - ev)[..., None]
    sat = float(p.get("saturation") or 0) / 100.0
    if sat:
        y = (x @ luma)[..., None]
        x = y + (x - y) * (1 + sat)
    return np.maximum(x, 0).astype(np.float32), space
