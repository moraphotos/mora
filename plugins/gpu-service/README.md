# Mora GPU Compute Node Service (`mora-gpu`)

Standalone LAN / Cloud GPU compute endpoint for [Mora Photos](https://moraphotos.com), speaking **Mora Plugin Protocol v1**.

Run Mora Core quietly on a low-power NAS (Synology / Unraid / TrueNAS) while offloading heavy image operations to a home NVIDIA GPU PC (e.g. RTX 3080 Ti) or a cloud GPU node:

- **`POST /v1/media/thumbnail`** — CUDA-accelerated high-quality antialiased WebP thumbnail & display proxy rendering (supports JPEG, PNG, WebP, HEIC, and camera RAW via `rawpy`).
- **`POST /v1/darkroom/preview`** — Physically-based 81-wavelength spectral analog film emulation powered by [`andreavolpato/spektrafilm`](https://github.com/andreavolpato/spektrafilm) (Kodak Portra/Gold/Ektar/Vision3/Kodachrome, Fujifilm Pro 400H/Velvia, optical print papers, halation, grain, Black Pro-Mist diffusion, and enlarger filtration).
- **`GET /v1/health`** — Real-time GPU model, VRAM telemetry, engine status, and average render latency.

## Quick Start (Linux NVIDIA GPU Workstation)

```bash
uv venv --python 3.13 .venv
uv pip install --python .venv/bin/python \
  fastapi "uvicorn[standard]" python-multipart pillow pillow-heif rawpy \
  numpy scipy colour-science scikit-image matplotlib opt-einsum numba pyfftw OpenImageIO exiv2 lensfunpy
uv pip install --python .venv/bin/python --no-deps git+https://github.com/andreavolpato/spektrafilm.git
uv pip install --python .venv/bin/python --index-url https://download.pytorch.org/whl/cu126 torch

.venv/bin/python server.py --host 0.0.0.0 --port 8120 --public-url http://192.168.31.25:8120
```

Then configure the endpoint in Mora Core:
```bash
mora serve --gpu-endpoint http://192.168.31.25:8120
```
(Or add/test it live in the Mora Web UI **GPU Compute Nodes** panel.)

## License & Attribution

- Service code: **GNU GPLv3** (`LICENSE`).
- Spectral film simulation & film profiles: [`andreavolpato/spektrafilm`](https://github.com/andreavolpato/spektrafilm) (GPL-3.0 code / CC BY-SA 4.0 film profiles).
