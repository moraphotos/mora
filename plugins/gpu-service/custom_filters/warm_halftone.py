"""Example Mora custom filter: warm newsprint halftone. Edit and save; the GPU node hot-reloads it."""

import numpy as np

from mora_plugin_sdk import mora_filter, slider


@mora_filter(
    id="warm_halftone",
    name="Warm Halftone",
    description="Rotated amplitude-modulated dot screen on warm newsprint.",
    controls=[
        slider("cell", "Dot Size (px)", 3, 24, 8, 1),
        slider("angle", "Screen Angle", 0, 90, 45, 1),
        slider("mix", "Mix", 0.0, 1.0, 0.85, 0.01),
    ],
)
def warm_halftone(img, params, ctx):
    h, w, _ = img.shape
    cell = max(2.0, params["cell"] * ctx.get("scale", 1.0))
    a = np.deg2rad(params["angle"])
    yy, xx = np.mgrid[0:h, 0:w].astype(np.float32)
    u, v = (xx * np.cos(a) + yy * np.sin(a)) / cell, (-xx * np.sin(a) + yy * np.cos(a)) / cell
    cu, cv = np.floor(u) + 0.5, np.floor(v) + 0.5  # cell centres in screen space -> sample the image there
    sx = np.clip(((cu * np.cos(a) - cv * np.sin(a)) * cell).astype(int), 0, w - 1)
    sy = np.clip(((cu * np.sin(a) + cv * np.cos(a)) * cell).astype(int), 0, h - 1)
    ink = 1.0 - img[sy, sx] @ np.array([0.299, 0.587, 0.114], np.float32)
    dist = np.hypot(u - cu, v - cv)
    dot = np.clip((np.sqrt(ink) * 0.62 - dist) * cell, 0.0, 1.0)[..., None]  # antialiased dot edge
    paper, inkc = np.array([0.96, 0.91, 0.80], np.float32), np.array([0.16, 0.09, 0.06], np.float32)
    toned = paper * (1 - dot) + inkc * dot
    return (img * (1 - params["mix"]) + toned * params["mix"]).astype(np.float32)
