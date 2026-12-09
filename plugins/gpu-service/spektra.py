"""SpektraFilm engine: profile catalog, physical parameter mapping, CUDA grain, simulator + tap caches,
and 3D-LUT lattice baking."""

from __future__ import annotations

import ctypes
import dataclasses
import json
import os
import re
import sys
import threading
from collections import OrderedDict
from functools import lru_cache
from pathlib import Path

import numpy as np

from cache import ArrayCache, hkey


def _numba_threadsafe() -> bool:
    """spektrafilm's numba kernels are parallel=True and numba's default `workqueue` layer aborts the whole
    process when two threads enter them at once (concurrent requests, export strips). Use TBB from the venv
    (`uv pip install tbb`) when present; otherwise the caller serialises simulations."""
    lib = Path(sys.prefix) / "lib" / "libtbb.so.12"
    if not lib.exists():
        return False
    ctypes.CDLL(str(lib), mode=ctypes.RTLD_GLOBAL)
    os.environ["NUMBA_THREADING_LAYER"] = "tbb"
    import numba

    numba.config.THREADING_LAYER = "tbb"
    return True


THREADSAFE = _numba_threadsafe()

try:
    import spektrafilm
    from spektrafilm import Simulator, digest_params, init_params
    from spektrafilm.model import grain as _grain_mod
    from spektrafilm.utils.autoexposure import measure_autoexposure_ev
    from spektrafilm.utils.fast_gaussian_filter import fast_gaussian_filter
    from spektrafilm.utils.morph_curves import PrintCurvesMorphParams

    AVAILABLE = True
    VERSION = getattr(spektrafilm, "__version__", None) or "0.3.4"
    PROFILE_DIR = Path(spektrafilm.__file__).parent / "data" / "profiles"
except Exception:  # pragma: no cover - node without spektrafilm
    AVAILABLE = False
    VERSION = None
    PROFILE_DIR = None

try:
    import torch

    CUDA = torch.cuda.is_available()
except Exception:
    torch = None
    CUDA = False

DEFAULT_FILM = "kodak_portra_400"
DEFAULT_PAPER = "kodak_portra_endura"
PRINT_STAGE_KEYS = ("print_paper", "scan_film", "enlarger_y", "enlarger_m", "print_exposure", "preflash",
                    "developer_exhaustion", "pro_mist")


# ----------------------------------------------------------------------------- catalog


def _edge_code(name: str) -> str:
    base = re.sub(r"\s*\((.*?)\)", "", name).upper()
    push = re.search(r"push\s*(\d)", name, re.I)
    return base + (f" PUSH+{push.group(1)}" if push else "")


@lru_cache(maxsize=1)
def catalog() -> dict:
    films, papers = {}, {}
    if not AVAILABLE:
        return {"films": films, "papers": papers}
    for f in sorted(PROFILE_DIR.glob("*.json")):
        info = json.loads(f.read_text())["info"]
        entry = {
            "id": f.stem,
            "name": info.get("name") or f.stem,
            "type": info.get("type"),
            "use": info.get("use"),
            "support": info.get("support"),
        }
        if info.get("stage") == "filming":
            entry["target_print"] = info.get("target_print")
            entry["slide"] = info.get("type") == "positive"
            entry["edge_code"] = _edge_code(entry["name"])
            films[f.stem] = entry
        elif info.get("stage") == "printing":
            papers[f.stem] = entry
    return {"films": films, "papers": papers}


# ----------------------------------------------------------------------------- params


def _f(p: dict, keys, default: float, lo: float, hi: float) -> float:
    for k in (keys if isinstance(keys, tuple) else (keys,)):
        if p.get(k) is not None and p.get(k) != "":
            return round(float(np.clip(float(p[k]), lo, hi)), 3)
    return default


def normalize(p: dict) -> dict:
    """Canonical, clamped spektrafilm stage params (also the cache identity)."""
    cat = catalog()
    film = str(p.get("film_stock") or DEFAULT_FILM)
    if film not in cat["films"]:
        raise ValueError(f"unknown film_stock '{film}'")
    info = cat["films"][film]
    paper = str(p.get("print_paper") or "auto")
    scan = info["slide"] or paper == "direct_scan"
    if paper not in cat["papers"]:
        if paper not in ("auto", "direct_scan"):
            raise ValueError(f"unknown print_paper '{paper}'")
        paper = info.get("target_print") or DEFAULT_PAPER
    return {
        "film_stock": film,
        "print_paper": None if info["slide"] else paper,
        "scan_film": scan,
        "exposure_ev": _f(p, "exposure_ev", 0.0, -3.0, 3.0),
        "auto_exposure": bool(p.get("auto_exposure", True)),
        "wb_temp_shift": _f(p, "wb_temp_shift", 0.0, -100.0, 100.0),
        "wb_tint_shift": _f(p, "wb_tint_shift", 0.0, -100.0, 100.0),
        "halation": _f(p, ("halation", "halation_amount"), 1.0, 0.0, 2.0),
        "grain": _f(p, ("grain", "grain_amount"), 1.0, 0.0, 2.0),
        "grain_seed": int(p.get("grain_seed") or 0),
        "pro_mist": _f(p, ("pro_mist", "diffusion_strength"), 0.0, 0.0, 1.5),
        "dir_couplers": _f(p, "dir_couplers", 1.0, 0.0, 2.0),
        "enlarger_y": _f(p, "enlarger_y", 0.0, -30.0, 30.0),
        "enlarger_m": _f(p, "enlarger_m", 0.0, -30.0, 30.0),
        "print_exposure": _f(p, "print_exposure", 0.0, -2.0, 2.0),
        "preflash": _f(p, "preflash", 0.0, 0.0, 1.0),
        "developer_exhaustion": _f(p, "developer_exhaustion", 0.0, 0.0, 1.0),
    }


def film_key(sp: dict) -> dict:
    return {k: v for k, v in sp.items() if k not in PRINT_STAGE_KEYS}


def _build(sp: dict, quality: str, in_space: str, in_decode: bool, lut_mode: bool = False):
    params = init_params(film_profile=sp["film_stock"], print_profile=sp["print_paper"] or DEFAULT_PAPER)
    params.io.input_color_space = in_space
    params.io.input_cctf_decoding = in_decode
    params.io.output_color_space = "sRGB"
    params.io.output_cctf_encoding = True
    params.io.scan_film = sp["scan_film"]
    fast = quality != "full"
    params.settings.use_enlarger_lut = fast
    params.settings.use_scanner_lut = fast
    if fast:  # cam16ucs gamut compression costs ~1.2 s / 1.4 MP; oklch is visually equivalent for previews
        params.io.output_gamut_compress = dataclasses.replace(params.io.output_gamut_compress, algorithm="oklch")

    params.camera.auto_exposure = False  # measured once on the full frame by the pipeline (consistent crops)
    params.camera.exposure_compensation_ev = sp["exposure_ev"]

    h = sp["halation"]
    params.film_render.halation.active = h > 0.01
    params.film_render.halation.halation_amount = h
    params.film_render.halation.scatter_amount = min(1.0, h)

    g = sp["grain"]
    params.film_render.grain.active = g > 0.01
    params.film_render.grain.particle_area_um2 = round(0.2 * max(g, 0.05), 4)

    params.film_render.dir_couplers.active = sp["dir_couplers"] > 0.01
    params.film_render.dir_couplers.amount = sp["dir_couplers"]

    if sp["pro_mist"] > 0.01:
        df = params.enlarger.diffusion_filter
        df.active, df.filter_family, df.strength = True, "black_pro_mist", sp["pro_mist"]

    params.enlarger.y_filter_shift = sp["enlarger_y"]
    params.enlarger.m_filter_shift = sp["enlarger_m"]
    params.enlarger.print_exposure = float(2.0 ** sp["print_exposure"])
    params.enlarger.preflash_exposure = 0.03 * sp["preflash"]  # raw preflash is unnormalised: 0.03 ~ strong highlight veil
    if sp["developer_exhaustion"] > 0:
        params.print_render.density_curves_morph = PrintCurvesMorphParams(
            active=True, developer_exhaustion=sp["developer_exhaustion"])
    params.debug.lut_mode = lut_mode

    d = digest_params(params)
    if lut_mode:  # constant (image-independent) exposure terms are LUT-safe: restore them after digest
        d.camera.exposure_compensation_ev = sp["exposure_ev"]
        d.enlarger.print_exposure_compensation = True
        d.enlarger.print_exposure = float(2.0 ** sp["print_exposure"])
    return d


# ----------------------------------------------------------------------------- CUDA grain

_tls = threading.local()

if AVAILABLE:
    _orig_layer_particle_model = _grain_mod.layer_particle_model

    def _layer_particle_model_cuda(density, density_max=2.2, n_particles_per_pixel=10, grain_uniformity=0.98,
                                   seed=None, blur_particle=0.0, method="poisson_binomial", use_fast_stats=False):
        """Same poisson->binomial silver-halide model as spektrafilm, sampled on the GPU (~40x faster),
        seeded deterministically from (layer seed, request grain_seed)."""
        if not CUDA or method != "poisson_binomial":
            return _orig_layer_particle_model(density, density_max, n_particles_per_pixel, grain_uniformity,
                                              seed, blur_particle, method, use_fast_stats)
        gen = torch.Generator(device="cuda")
        gen.manual_seed(int(seed or 0) + 1_000_003 * getattr(_tls, "grain_seed", 0))
        with torch.no_grad():
            d = torch.from_numpy(np.ascontiguousarray(density, dtype=np.float32)).cuda()
            p = (d / density_max).clamp_(1e-6, 1 - 1e-6)
            sat = 1 - p * grain_uniformity * (1 - 1e-6)
            seeds = torch.poisson(n_particles_per_pixel / sat, generator=gen)
            dev = torch.binomial(seeds, p, generator=gen)
            grain = (dev * (density_max / n_particles_per_pixel) * sat).double().cpu().numpy()
        if blur_particle > 0:
            grain = fast_gaussian_filter(grain, blur_particle * np.sqrt(density_max / n_particles_per_pixel))
        return grain

    _grain_mod.layer_particle_model = _layer_particle_model_cuda


# ----------------------------------------------------------------------------- colour fast path

if AVAILABLE:
    import sys

    import colour.algebra.common as _cac

    _orig_vecmul = _cac.vecmul

    def _blas_vecmul(m, v):
        """colour's vecmul is a generic einsum (~22 ms per call on 1.4 MP); a fixed 3x3 matrix is just a BLAS matmul."""
        m_arr = np.asarray(m)
        if m_arr.ndim == 2:
            v_arr = np.asarray(v, dtype=np.float64)
            if v_arr.ndim >= 1 and v_arr.shape[-1] == m_arr.shape[1]:
                return v_arr @ m_arr.T.astype(np.float64)
        return _orig_vecmul(m, v)

    for _mod in list(sys.modules.values()):
        if getattr(_mod, "__name__", "").startswith(("colour", "spektrafilm")) and getattr(_mod, "vecmul", None) is _orig_vecmul:
            _mod.vecmul = _blas_vecmul


# ----------------------------------------------------------------------------- simulators + tap cache


class _SimCache:
    def __init__(self, size: int = 24):
        self.size = size
        self._d: OrderedDict[str, tuple] = OrderedDict()
        self._lock = threading.Lock()

    def get(self, sp: dict, quality: str, in_space: str, in_decode: bool, lut_mode: bool = False):
        key = hkey(json.dumps(sp, sort_keys=True), quality, in_space, in_decode, lut_mode)
        with self._lock:
            hit = self._d.get(key)
            if hit:
                self._d.move_to_end(key)
                return hit
        entry = (Simulator(_build(sp, quality, in_space, in_decode, lut_mode)), threading.Lock())
        with self._lock:
            self._d[key] = entry
            while len(self._d) > self.size:
                self._d.popitem(last=False)
        return entry


SIMS = _SimCache()
FILM_TAPS = ArrayCache(ram_bytes=768 * 2**20)  # CMY film-density buffers: enlarger/paper tweaks skip filming
_gpu_sem = threading.Semaphore(int(os.environ.get("MORA_DARKROOM_CONCURRENCY", "4")) if THREADSAFE else 1)


def _input_space(space: str) -> tuple[str, bool]:
    return {"linear_prophoto": ("ProPhoto RGB", False), "linear_srgb": ("sRGB", False)}.get(space, ("sRGB", True))


def _sim_space(space: str, ae: float) -> tuple[str, bool]:
    cs, dec = _input_space(space)
    return (cs, False) if ae else (cs, dec)  # with AE we decode sRGB ourselves to scale in linear light


def measure_ae(img: np.ndarray, space: str) -> float:
    cs, dec = _input_space(space)
    return float(measure_autoexposure_ev(img.astype(np.float64), cs, dec))


def film_stage(img: np.ndarray, space: str, sp: dict, quality: str, pixel_size_um: float, ae_ev: float = 0.0,
               cache_key: str | None = None) -> np.ndarray:
    """Expose + develop the negative/slide -> CMY film density (cached by input identity + film params).
    Auto-exposure scales the scene like spektrafilm's own AE (before the film, not print-compensated);
    `exposure_ev` is the creative camera exposure that a negative print then balances."""
    ae = round(ae_ev, 3) if sp["auto_exposure"] else 0.0
    key = hkey(cache_key, json.dumps(film_key(sp), sort_keys=True), quality, space, ae, round(pixel_size_um, 4)) if cache_key else None
    if key and (hit := FILM_TAPS.get(key)) is not None:
        return hit
    img, cs, dec = _expose_input(img, space, ae)
    sim, lock = SIMS.get(sp, quality, cs, dec)
    with _gpu_sem, lock:
        rs = sim._pipeline._resize_service
        rs.film_format_mm = pixel_size_um * max(img.shape[:2]) / 1000.0
        _tls.grain_seed = sp["grain_seed"]
        cmy = sim._pipeline.process(img, collect="cmy_film")
    cmy = np.asarray(cmy, dtype=np.float32)
    return FILM_TAPS.put(key, cmy) if key else cmy


def _expose_input(img: np.ndarray, space: str, ae: float) -> tuple[np.ndarray, str, bool]:
    cs, dec = _sim_space(space, ae)
    if ae:  # scale the scene in linear light
        img = (_srgb_decode(img) if space == "srgb" else img) * np.float32(2.0 ** ae)
    return img, cs, dec


def _srgb_decode(x: np.ndarray) -> np.ndarray:
    return np.where(x <= 0.04045, x / 12.92, ((np.maximum(x, 0.04045) + 0.055) / 1.055) ** 2.4).astype(np.float32)


def print_stage(cmy: np.ndarray, sp: dict, quality: str, pixel_size_um: float, space: str, ae_ev: float = 0.0) -> np.ndarray:
    """Enlarger -> paper -> scan (or direct slide scan) -> sRGB float32 (same simulator as film_stage)."""
    cs, dec = _sim_space(space, round(ae_ev, 3) if sp["auto_exposure"] else 0.0)
    sim, lock = SIMS.get(sp, quality, cs, dec)
    with _gpu_sem, lock:
        sim._pipeline._resize_service.pixel_size_um = pixel_size_um
        out = sim._pipeline.process(np.array(cmy, dtype=np.float64), inject="cmy_film")
    return np.clip(np.asarray(out, dtype=np.float32), 0.0, 1.0)


# ----------------------------------------------------------------------------- LUT lattice


def identity_strip(n: int = 33) -> np.ndarray:
    """(n, n*n, 3) strip: x = b*n + r, y = g  (WebGL-friendly 2D layout of a 3D LUT)."""
    g = np.linspace(0.0, 1.0, n)
    b, r = np.divmod(np.arange(n * n), n)
    strip = np.empty((n, n * n, 3))
    strip[..., 0] = g[r][None, :]
    strip[..., 1] = g[:, None]
    strip[..., 2] = g[b][None, :]
    return strip


def bake_strip(sp: dict, n: int = 33) -> np.ndarray:
    """Run the per-pixel spektrafilm transform (spatial/stochastic effects off) on an identity lattice."""
    sim, lock = SIMS.get(sp, "full", "sRGB", True, lut_mode=True)
    with _gpu_sem, lock:
        out = sim.process(identity_strip(n))
    return np.clip(np.asarray(out, dtype=np.float32), 0.0, 1.0)
