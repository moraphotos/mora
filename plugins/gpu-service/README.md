# Mora GPU Compute Node (`mora-gpu`) v0.4

Standalone LAN / cloud GPU endpoint for [Mora Photos](https://moraphotos.com), speaking **Mora Plugin Protocol v1**.
Mora Core stays on a quiet NAS; thumbnails, vision AI and the optical darkroom run on a CUDA box (e.g. RTX 3080 Ti).

## Sources

Every media/darkroom endpoint takes **either** `source_path` (form field, JSON field or query; must live under
`MORA_NAS_MOUNT_ROOT`, default `/mnt/photos-archive`) **or** a multipart `file` upload.

- RAW (`.dng .raf .arw .cr2 .cr3 .nef …`): thumbnails/vision use the embedded JPEG (~10–40 ms), falling back to a
  half-size demosaic; the darkroom decodes 16-bit linear ProPhoto RGB (`gamma=(1,1)`, `no_auto_bright`).
- HEIC/HIF via `pillow-heif`; MP4/MOV posters via `ffmpeg` (first keyframe ≥ 0.5 s, HDR tone-mapped).

## Endpoints

| Method | Path | Notes |
|---|---|---|
| GET | `/v1/health` | GPU/VRAM, engines, cache stats, latency (never needs a token) |
| GET | `/v1/manifest` | plugin manifest + `darkroom` catalog: film stocks, print papers, stage specs, LUTs |
| POST | `/v1/media/thumbnail` | `max_edge`, `quality` → WebP |
| POST | `/v1/vision/analyze` | SigLIP2 + faces + pets + OCR + quality |
| POST | `/v1/vision/embed-text` | `{query}` |
| POST | `/v1/darkroom/pipeline` | `stages` + `mode` (`preview` · `export` · `crop100` · `test_strip`) |
| POST | `/v1/darkroom/preview` | v0.3 compatible single SpektraFilm stage |
| POST | `/v1/darkroom/contact-sheet` | `type`: `stock_compare` (1 photo × stocks) or `roll` (N photos, one recipe) |
| POST | `/v1/darkroom/bake-lut` | SpektraFilm → 33³ `.cube` (`format=cube`) or 1089×33 PNG strip (`format=webgl_png`) |
| GET | `/v1/darkroom/preset-luts/{stock}` | disk-cached WebGL strip per stock (pre-baked at startup) |
| POST | `/v1/darkroom/extract-xmp` | recipe from an exported JPEG (`xmp:MoraRecipe`) |
| GET/POST/DELETE | `/v1/luts`, `/v1/luts/{id}` | `.cube` library (`$MORA_GPU_DATA_DIR/luts`) |

### Pipeline request

```json
{
  "source_path": "/mnt/photos-archive/Albums/2023/DSCF4867.RAF",
  "mode": "preview",
  "stages": [
    {"plugin": "raw_develop", "params": {"white_balance": "camera", "exposure_ev": 0.3, "shadows": 20}},
    {"plugin": "spektrafilm", "params": {"film_stock": "kodak_portra_400", "print_paper": "auto", "grain": 1, "halation": 1}},
    {"plugin": "cube_lut", "enabled": false, "params": {"lut_id": "teal-2b1c9f0a", "intensity": 0.6}},
    {"plugin": "film_frame", "params": {"style": "35mm_sprocket", "frame_number": 36}}
  ]
}
```

Mode options: `max_dim` (preview 1440, export ≤ 4096), `quality` (`fast` LUT enlarger/scanner, `full` spectral),
`format` (`webp`/`jpeg`/`png`), `crop_x`/`crop_y`/`crop_size` for `crop100`. Response headers carry
`X-Mora-Film-Stock`, `X-Mora-Edge-Code`, `X-Mora-Crop`, `X-Mora-Test-Strip` (band param + values), `X-Mora-Elapsed-Ms`.

SpektraFilm params: `film_stock`, `print_paper` (`auto` = the film's target print; slides are scanned directly),
`exposure_ev`, `auto_exposure`, `wb_temp_shift`, `wb_tint_shift`, `halation`, `grain`, `grain_seed`, `pro_mist`,
`dir_couplers`, `enlarger_y`, `enlarger_m`, `print_exposure` (stops, + = denser print), `preflash`,
`developer_exhaustion`. Legacy names `halation_amount`, `grain_amount`, `diffusion_strength` still work.

### Caching

Linear decodes are cached as float16 (2 GB RAM + 8 GB SSD under `$MORA_GPU_CACHE_DIR/raw_linear`), every stage
output is cached by the hash of its prefix (source + all upstream stage params), and SpektraFilm's CMY film-density
tap is cached separately — so moving a film-frame or LUT control never re-runs SpektraFilm, and enlarger / paper
tweaks skip the camera + development half.

## Custom filters (Mora Filter SDK)

Drop a `.py` into `custom_filters/` (hot-reloaded by mtime); it appears in the manifest and as a pipeline stage:

```python
from mora_plugin_sdk import mora_filter, slider

@mora_filter(id="fade", name="Fade", controls=[slider("amount", "Amount", 0, 1, 0.3)])
def fade(img, params, ctx):          # img: float32 HxWx3 sRGB in [0, 1]
    return img * (1 - params["amount"]) + 0.5 * params["amount"]
```

See `custom_filters/warm_halftone.py` and `../sdk-python/mora_plugin_sdk/filter_sdk.py`.

## Install (Linux NVIDIA workstation)

```bash
uv venv --python 3.13 .venv
uv pip install --python .venv/bin/python \
  fastapi "uvicorn[standard]" python-multipart pillow pillow-heif rawpy tbb \
  numpy scipy colour-science scikit-image matplotlib opt-einsum numba pyfftw OpenImageIO exiv2 lensfunpy
uv pip install --python .venv/bin/python --no-deps git+https://github.com/andreavolpato/spektrafilm.git
uv pip install --python .venv/bin/python --index-url https://download.pytorch.org/whl/cu126 torch
cp -r ../sdk-python/mora_plugin_sdk .   # the node imports the filter SDK
.venv/bin/python server.py --host 0.0.0.0 --port 8120 --public-url http://192.168.31.25:8120
```

`tbb` matters: spektrafilm's numba kernels are `parallel=True`, and numba's default threading layer aborts the
process when two requests render at once. Without it the node serialises simulations.

Environment: `MORA_GPU_TOKEN` (require `Authorization: Bearer …` or `X-Mora-GPU-Token` on `/v1/*` except health),
`MORA_NAS_MOUNT_ROOT`, `MORA_GPU_CACHE_DIR`, `MORA_GPU_DATA_DIR`, `MORA_CUSTOM_FILTERS_DIR`,
`MORA_DARKROOM_CONCURRENCY` (default 4), `MORA_DARKROOM_WORKERS` (contact sheets, default 4).

## License & Attribution

- Service code: **GNU GPLv3** (`LICENSE`), a separate process from the AGPL-3.0 Mora Core.
- Spectral film simulation & film profiles: [`andreavolpato/spektrafilm`](https://github.com/andreavolpato/spektrafilm)
  (GPL-3.0 code / CC BY-SA 4.0 film profiles).
