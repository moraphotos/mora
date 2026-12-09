"""cube_lut: parse + apply standard .cube 3D LUTs (CUDA trilinear via grid_sample, NumPy fallback) and the
on-disk LUT library behind /v1/luts."""

from __future__ import annotations

import hashlib
import json
import os
import re
import time
from functools import lru_cache
from pathlib import Path

import numpy as np

from mora_plugin_sdk import mora_filter, select, slider

try:
    import torch
    import torch.nn.functional as F

    CUDA = torch.cuda.is_available()
except Exception:
    torch, F, CUDA = None, None, False

LUT_DIR = Path(os.environ.get("MORA_GPU_DATA_DIR", Path(__file__).resolve().parents[1] / "data")) / "luts"
_ID_RE = re.compile(r"^[a-z0-9][a-z0-9_-]{0,80}$")


def parse_cube(text: str) -> dict:
    size, title, dmin, dmax, rows = None, "", [0.0] * 3, [1.0] * 3, []
    for line in text.splitlines():
        s = line.strip()
        if not s or s.startswith("#"):
            continue
        head = s.split()[0].upper()
        if head == "TITLE":
            title = s[5:].strip().strip('"')
        elif head == "LUT_3D_SIZE":
            size = int(s.split()[1])
        elif head == "LUT_1D_SIZE":
            raise ValueError("1D .cube LUTs are not supported")
        elif head == "DOMAIN_MIN":
            dmin = [float(v) for v in s.split()[1:4]]
        elif head == "DOMAIN_MAX":
            dmax = [float(v) for v in s.split()[1:4]]
        elif head == "LUT_3D_INPUT_RANGE":
            lo, hi = (float(v) for v in s.split()[1:3])
            dmin, dmax = [lo] * 3, [hi] * 3
        elif head[0].isdigit() or head[0] in "-+.":
            rows.append(s)
    if not size or not 2 <= size <= 129:
        raise ValueError("missing or invalid LUT_3D_SIZE")
    data = np.array(" ".join(rows).split(), dtype=np.float32)
    if data.size != size**3 * 3:
        raise ValueError(f"expected {size**3} rows, got {data.size // 3}")
    return {"title": title, "size": size, "table": data.reshape(size, size, size, 3),  # [b][g][r]
            "dmin": np.array(dmin, np.float32), "dmax": np.array(dmax, np.float32)}


def apply_table(img: np.ndarray, table: np.ndarray, intensity: float = 1.0, dmin=None, dmax=None) -> np.ndarray:
    x = img if dmin is None else (img - dmin) / np.maximum(dmax - dmin, 1e-6)
    x = np.clip(x, 0.0, 1.0).astype(np.float32)
    if CUDA:
        with torch.no_grad():
            lut = torch.from_numpy(np.ascontiguousarray(table)).cuda().permute(3, 0, 1, 2)[None]  # 1,3,B,G,R
            grid = torch.from_numpy(x).cuda().mul_(2).sub_(1)[None, None]  # 1,1,H,W,(r,g,b)=(x,y,z)
            out = F.grid_sample(lut, grid, mode="bilinear", padding_mode="border", align_corners=True)
            out = out[0, :, 0].permute(1, 2, 0).cpu().numpy()
    else:
        n = table.shape[0] - 1
        p = x * n
        i0 = np.minimum(p.astype(np.int32), n - 1)
        f = p - i0
        out = np.zeros_like(x)
        for db in (0, 1):
            for dg in (0, 1):
                for dr in (0, 1):
                    w = ((f[..., 2] if db else 1 - f[..., 2]) * (f[..., 1] if dg else 1 - f[..., 1])
                         * (f[..., 0] if dr else 1 - f[..., 0]))
                    out += w[..., None] * table[i0[..., 2] + db, i0[..., 1] + dg, i0[..., 0] + dr]
    if intensity >= 0.999:
        return out.astype(np.float32)
    return (img + (out - img) * intensity).astype(np.float32)


# ----------------------------------------------------------------------------- LUT library


def list_luts() -> list[dict]:
    if not LUT_DIR.is_dir():
        return []
    return [json.loads(p.read_text()) for p in sorted(LUT_DIR.glob("*.json"))]


def add_lut(filename: str, text: str, name: str | None = None) -> dict:
    lut = parse_cube(text)
    stem = re.sub(r"[^a-z0-9]+", "-", Path(filename or "lut").stem.lower()).strip("-")[:48] or "lut"
    lut_id = f"{stem}-{hashlib.sha1(text.encode()).hexdigest()[:8]}"
    LUT_DIR.mkdir(parents=True, exist_ok=True)
    (LUT_DIR / f"{lut_id}.cube").write_text(text)
    meta = {"id": lut_id, "name": name or lut["title"] or Path(filename or lut_id).stem, "size": lut["size"],
            "filename": filename, "bytes": len(text.encode()), "created_at": int(time.time())}
    (LUT_DIR / f"{lut_id}.json").write_text(json.dumps(meta))
    return meta


def delete_lut(lut_id: str) -> bool:
    if not _ID_RE.match(lut_id or ""):
        return False
    found = False
    for ext in (".cube", ".json"):
        p = LUT_DIR / f"{lut_id}{ext}"
        if p.exists():
            p.unlink()
            found = True
    return found


@lru_cache(maxsize=16)
def _load(lut_id: str, mtime: int) -> dict:
    return parse_cube((LUT_DIR / f"{lut_id}.cube").read_text())


def load_lut(lut_id: str) -> dict:
    p = LUT_DIR / f"{lut_id}.cube"
    if not _ID_RE.match(lut_id or "") or not p.exists():
        raise ValueError(f"unknown lut_id '{lut_id}'")
    return _load(lut_id, p.stat().st_mtime_ns)


@mora_filter(id="cube_lut", name="Cube LUT", description="Apply an uploaded .cube 3D LUT (trilinear, GPU).",
             controls=[select("lut_id", "LUT", [{"value": "", "label": "None"}], ""),
                       slider("intensity", "Intensity", 0.0, 1.0, 1.0, 0.01)])
def cube_lut(img, params, ctx):
    if not params.get("lut_id"):
        return img
    lut = load_lut(str(params["lut_id"]))
    return apply_table(img, lut["table"], float(params.get("intensity", 1.0)), lut["dmin"], lut["dmax"])
