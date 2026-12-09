"""Source resolution + fast decoding for the Mora GPU node.

- Sources are either a mounted NAS path (validated against MORA_NAS_MOUNT_ROOT) or upload bytes.
- Display decode (thumbnails / vision): RAW embedded JPEG thumb first (~5-20 ms), half-size demosaic
  fallback; HEIC/HIF via pillow-heif; MP4/MOV poster frame via ffmpeg (HDR tone-mapped).
- Linear decode (darkroom): RAW -> 16-bit linear ProPhoto RGB, everything else -> sRGB-encoded float32.
"""

from __future__ import annotations

import hashlib
import io
import json
import os
import subprocess
import tempfile
from dataclasses import dataclass
from pathlib import Path

import numpy as np
from PIL import Image, ImageOps

try:
    import pillow_heif

    pillow_heif.register_heif_opener()
except Exception:
    pillow_heif = None

try:
    import rawpy
except Exception:
    rawpy = None

try:
    import torch
    import torch.nn.functional as F

    CUDA = torch.cuda.is_available()
except Exception:
    torch = None
    F = None
    CUDA = False

RAW_EXTENSIONS = {".dng", ".raf", ".arw", ".cr2", ".cr3", ".nef", ".orf", ".rw2", ".pef"}
VIDEO_EXTENSIONS = {".mp4", ".mov", ".m4v"}
NAS_ROOT = os.environ.get("MORA_NAS_MOUNT_ROOT", "/mnt/photos-archive")
FFMPEG = os.environ.get("MORA_FFMPEG", "/usr/local/bin/ffmpeg")
FFPROBE = os.environ.get("MORA_FFPROBE", "/usr/local/bin/ffprobe")
WB_MODES = ("camera", "daylight", "cloudy", "tungsten", "auto")


class SourceError(Exception):
    def __init__(self, status: int, detail: str):
        super().__init__(detail)
        self.status = status
        self.detail = detail


@dataclass(frozen=True)
class Source:
    name: str
    key: str
    path: str | None = None
    data: bytes | None = None

    @property
    def ext(self) -> str:
        return Path(self.name).suffix.lower()

    @property
    def kind(self) -> str:
        if self.ext in RAW_EXTENSIONS and rawpy is not None:
            return "raw"
        if self.ext in VIDEO_EXTENSIONS:
            return "video"
        return "image"

    def stream(self):
        return self.path if self.path else io.BytesIO(self.data)


def resolve_source(source_path: str | None, data: bytes | None = None, filename: str | None = None) -> Source:
    if source_path:
        real = os.path.realpath(source_path)
        if NAS_ROOT:
            root = os.path.realpath(NAS_ROOT)
            if os.path.commonpath([real, root]) != root:
                raise SourceError(403, f"source_path must be inside {NAS_ROOT}")
        try:
            st = os.stat(real)
        except FileNotFoundError:
            raise SourceError(404, f"source_path not found: {source_path}") from None
        return Source(name=os.path.basename(real), key=f"path:{real}|{st.st_mtime_ns}|{st.st_size}", path=real)
    if data:
        return Source(name=filename or "upload.jpg", key="sha1:" + hashlib.sha1(data).hexdigest(), data=data)
    raise SourceError(400, "provide source_path or a multipart file upload")


# ----------------------------------------------------------------------------- GPU resize


def resize_array(arr: np.ndarray, max_edge: int) -> np.ndarray:
    """Antialiased float32 resize (CUDA when available). Never upscales."""
    h, w = arr.shape[:2]
    if not max_edge or max(h, w) <= max_edge:
        return arr
    s = max_edge / float(max(h, w))
    nh, nw = max(1, round(h * s)), max(1, round(w * s))
    if CUDA:
        with torch.no_grad():
            t = torch.from_numpy(np.ascontiguousarray(arr, dtype=np.float32)).cuda().permute(2, 0, 1)[None]
            t = F.interpolate(t, size=(nh, nw), mode="bilinear", antialias=True, align_corners=False)
            return t[0].permute(1, 2, 0).clamp_(min=0).cpu().numpy()
    chans = [np.asarray(Image.fromarray(arr[..., c].astype(np.float32), "F").resize((nw, nh), Image.Resampling.LANCZOS)) for c in range(3)]
    return np.clip(np.stack(chans, -1), 0, None)


def resize_pil(img: Image.Image, max_edge: int) -> Image.Image:
    if max(img.size) <= max_edge:
        return img
    out = resize_array(np.asarray(img, dtype=np.float32), max_edge)
    return Image.fromarray(np.clip(out + 0.5, 0, 255).astype(np.uint8), "RGB")


# ----------------------------------------------------------------------------- display decode

_FLIP_TO_TRANSPOSE = {3: Image.Transpose.ROTATE_180, 5: Image.Transpose.ROTATE_90, 6: Image.Transpose.ROTATE_270}


def _open_pil(src: Source, max_edge: int | None = None) -> Image.Image:
    img = Image.open(src.stream())
    if max_edge and img.format == "JPEG":
        img.draft("RGB", (max_edge, max_edge))  # DCT-domain downscale: 4-8x faster decode
    img = ImageOps.exif_transpose(img)
    return img.convert("RGB") if img.mode != "RGB" else img


def _raw_display(src: Source, max_edge: int) -> tuple[Image.Image, str]:
    with rawpy.imread(src.stream()) as raw:
        try:
            th = raw.extract_thumb()
        except Exception:
            th = None
        if th is not None:
            if th.format == rawpy.ThumbFormat.JPEG:
                img = Image.open(io.BytesIO(th.data))
                img.draft("RGB", (max_edge, max_edge))
                oriented = img.getexif().get(0x0112, 1) not in (0, 1)
                img = ImageOps.exif_transpose(img).convert("RGB")
                if not oriented and raw.sizes.flip in _FLIP_TO_TRANSPOSE:
                    img = img.transpose(_FLIP_TO_TRANSPOSE[raw.sizes.flip])
            else:
                img = Image.fromarray(th.data).convert("RGB")
            if max(img.size) >= min(max_edge, 1024):
                return img, "rawpy-embedded-thumb"
        rgb = raw.postprocess(use_camera_wb=True, half_size=True, output_bps=8)
        return Image.fromarray(rgb, "RGB"), "rawpy-half-demosaic"


def _hdr_filter(path: str) -> str:
    try:
        out = subprocess.run(
            [FFPROBE, "-v", "error", "-select_streams", "v:0", "-show_entries", "stream=color_transfer", "-of", "json", path],
            capture_output=True, timeout=10,
        )
        trc = (json.loads(out.stdout or b"{}").get("streams") or [{}])[0].get("color_transfer", "")
    except Exception:
        trc = ""
    if trc in ("arib-std-b67", "smpte2084"):
        return "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p,"
    return ""


def video_poster(src: Source, max_edge: int) -> Image.Image:
    tmp = None
    path = src.path
    if path is None:
        tmp = tempfile.NamedTemporaryFile(suffix=src.ext, delete=False)
        tmp.write(src.data)
        tmp.close()
        path = tmp.name
    try:
        vf = _hdr_filter(path) + f"scale='min({max_edge},iw)':'min({max_edge},ih)':force_original_aspect_ratio=decrease"
        for ss in ("0.5", "0"):  # first clean keyframe at/after 0.5 s, else the very first frame
            out = subprocess.run(
                [FFMPEG, "-v", "error", "-skip_frame", "nokey", "-ss", ss, "-i", path, "-frames:v", "1", "-vf", vf, "-f", "image2pipe", "-vcodec", "png", "-"],
                capture_output=True, timeout=60,
            )
            if out.returncode == 0 and out.stdout:
                return Image.open(io.BytesIO(out.stdout)).convert("RGB")
        raise SourceError(422, f"ffmpeg could not extract a frame: {out.stderr.decode(errors='replace')[-300:]}")
    finally:
        if tmp is not None:
            os.unlink(tmp.name)


def transcode_video_proxy(src: Source, max_height: int = 1080) -> bytes:
    """Transcode any MOV/MP4 (incl. 10-bit HEVC HDR, 4K DJI, PCM audio) into a fast-start
    universal H.264 yuv420p + stereo AAC MP4 web proxy (moov atom at byte 0)."""
    tmp_in = None
    path = src.path
    if path is None:
        tmp_in = tempfile.NamedTemporaryFile(suffix=src.ext or ".mp4", delete=False)
        tmp_in.write(src.data)
        tmp_in.close()
        path = tmp_in.name
    tmp_out = tempfile.NamedTemporaryFile(suffix=".mp4", delete=False)
    tmp_out.close()
    try:
        hdr = _hdr_filter(path)
        scale = f"scale='min(1920,iw)':'min({max_height},ih)':force_original_aspect_ratio=decrease,scale=trunc(iw/2)*2:trunc(ih/2)*2,format=yuv420p"
        vf = hdr + scale
        cmd = [
            FFMPEG, "-y", "-v", "error",
            "-i", path,
            "-map", "0:v:0",
            "-map", "0:a:0?",
            "-vf", vf,
            "-c:v", "libx264", "-preset", "veryfast", "-crf", "22", "-pix_fmt", "yuv420p",
            "-c:a", "aac", "-ac", "2", "-b:a", "128k",
            "-movflags", "+faststart",
            tmp_out.name,
        ]
        out = subprocess.run(cmd, capture_output=True, timeout=600)
        if out.returncode != 0 or not os.path.exists(tmp_out.name) or os.path.getsize(tmp_out.name) < 512:
            raise SourceError(422, f"ffmpeg video proxy failed: {out.stderr.decode(errors='replace')[-400:]}")
        return Path(tmp_out.name).read_bytes()
    finally:
        if tmp_in is not None and os.path.exists(tmp_in.name):
            os.unlink(tmp_in.name)
        if os.path.exists(tmp_out.name):
            os.unlink(tmp_out.name)


def decode_display(src: Source, max_edge: int) -> tuple[Image.Image, str]:
    """Fast display-referred RGB decode, resized to <= max_edge. Returns (image, decoder label)."""
    if src.kind == "raw":
        img, how = _raw_display(src, max_edge)
    elif src.kind == "video":
        img, how = video_poster(src, max_edge), "ffmpeg-poster"
    else:
        img, how = _open_pil(src, max_edge), "pillow"
    return resize_pil(img, max_edge), how


# ----------------------------------------------------------------------------- linear decode (darkroom)

_WB_TWEAK = {"cloudy": (1.08, 1.0, 0.90), "tungsten": (0.62, 1.0, 1.65)}


def decode_linear(src: Source, max_dim: int, wb_mode: str = "camera") -> tuple[np.ndarray, str]:
    """Return (float32 HxWx3, space). RAW -> ('linear_prophoto'), others -> ('srgb', encoded)."""
    if src.kind == "raw":
        with rawpy.imread(src.stream()) as raw:
            long_edge = max(raw.sizes.width, raw.sizes.height)
            kw = dict(no_auto_bright=True, output_bps=16, gamma=(1, 1), output_color=rawpy.ColorSpace.ProPhoto,
                      half_size=bool(max_dim) and max_dim * 2 <= long_edge)
            if wb_mode in ("daylight", "cloudy", "tungsten"):
                mul = list(raw.daylight_whitebalance)
                r, _, b = _WB_TWEAK.get(wb_mode, (1.0, 1.0, 1.0))
                kw["user_wb"] = [mul[0] * r, mul[1], mul[2] * b, (mul[3] or mul[1])]
            else:
                kw["use_camera_wb"] = True
            arr = raw.postprocess(**kw).astype(np.float32) * (1.0 / 65535.0)
        return resize_array(arr, max_dim), "linear_prophoto"
    if src.kind == "video":
        img = video_poster(src, max_dim or 4096)
    else:
        img = _open_pil(src, max_dim or None)
    return resize_array(np.asarray(img, dtype=np.float32) * (1.0 / 255.0), max_dim), "srgb"


# ----------------------------------------------------------------------------- EXIF


def _fmt_shutter(v) -> str | None:
    try:
        f = float(v)
    except Exception:
        return None
    if f <= 0:
        return None
    return f"1/{round(1 / f)}s" if f < 0.5 else f"{f:g}s"


def _exif_from_pil(img: Image.Image) -> dict:
    ex = img.getexif()
    sub = ex.get_ifd(0x8769)
    def clean(v):
        return str(v or "").replace("\x00", "").strip()

    make, model = clean(ex.get(271)), clean(ex.get(272))
    camera = model if (not make or make.split()[0].lower() in model.lower()) else f"{make} {model}"
    out = {
        "camera": camera or None,
        "lens": clean(sub.get(42036)) or None,
        "focal_length": f"{float(sub[37386]):g}mm" if sub.get(37386) else None,
        "aperture": f"ƒ/{float(sub[33437]):.1f}".replace(".0", "") if sub.get(33437) else None,
        "shutter": _fmt_shutter(sub.get(33434)) if sub.get(33434) else None,
        "iso": f"ISO {sub[34855]}" if sub.get(34855) else None,
        "date": str(sub.get(36867) or ex.get(306) or "")[:10].replace(":", ".") or None,
    }
    return {k: v for k, v in out.items() if v}


def read_exif(src: Source) -> dict:
    """Best-effort EXIF for frame stamps. RAW files: read from the embedded JPEG preview."""
    try:
        if src.kind == "raw":
            with rawpy.imread(src.stream()) as raw:
                th = raw.extract_thumb()
            if th.format != rawpy.ThumbFormat.JPEG:
                return {}
            return _exif_from_pil(Image.open(io.BytesIO(th.data)))
        if src.kind == "image":
            return _exif_from_pil(Image.open(src.stream()))
    except Exception:
        pass
    return {}
