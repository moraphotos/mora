"""
Mora GPU Vision Engine (CUDA + CPU fallback):
  - Multilingual Semantic Embeddings (SigLIP 2: Chinese / English / Japanese / 100+ langs)
  - Face Detection & Recognition (MTCNN + InceptionResnetV1 VGGFace2)
  - Pet Detection & Visual Re-ID (YOLOv8n cat/dog/bird + SigLIP 2 crop embedding)
  - Multilingual OCR (RapidOCR)
  - Sharpness / Exposure Quality & Dominant Color
"""

from __future__ import annotations

import os
import threading
import time
from typing import Any

import numpy as np
from PIL import Image

try:
    import torch
except Exception:
    torch = None

AUTO_TAG_PROMPTS: list[tuple[str, str]] = [
    ("cat", "a photo of a cat or kitten"),
    ("dog", "a photo of a dog or puppy"),
    ("portrait", "a close-up portrait of a person"),
    ("people", "people standing or walking together"),
    ("snow", "snowy winter landscape with snow on the ground"),
    ("mountain", "mountains or dramatic alpine peaks"),
    ("ocean", "ocean sea coast water waves"),
    ("architecture", "historic building church castle or architecture"),
    ("street", "urban city street buildings signs"),
    ("night", "night scene city lights dark sky"),
    ("sunset", "golden hour sunset warm sunlight"),
    ("food", "food dish meal restaurant drink coffee"),
    ("nature", "nature trees forest grass lake"),
    ("aerial", "aerial drone view from high above"),
    ("car", "car automobile vehicle on road"),
    ("travel", "scenic travel destination landmark"),
    ("indoor", "cozy indoor room interior cafe"),
    ("temple", "japanese temple shrine traditional gate"),
    ("amusement-park", "theme park disney castle ferris wheel"),
    ("water", "lake river harbor reflection on water"),
]


def _l2_normalize(vec: np.ndarray) -> np.ndarray:
    norm = float(np.linalg.norm(vec))
    if norm <= 1e-8:
        return vec
    return vec / norm


def compute_quality_and_color(img: Image.Image) -> tuple[dict[str, Any], str]:
    small = img.copy()
    small.thumbnail((512, 512), Image.Resampling.BILINEAR)
    arr = np.asarray(small, dtype=np.float32)

    # Dominant color (median of 32x32 downsample avoids outlier bright pixels)
    tiny = np.asarray(small.resize((32, 32), Image.Resampling.BILINEAR), dtype=np.uint8)
    med = np.median(tiny.reshape(-1, 3), axis=0).astype(int)
    dominant_color = f"#{med[0]:02x}{med[1]:02x}{med[2]:02x}"

    # Grayscale luminance
    gray = 0.299 * arr[:, :, 0] + 0.587 * arr[:, :, 1] + 0.114 * arr[:, :, 2]

    # Fast 4-neighbor Laplacian variance for sharpness
    lap = (
        -4.0 * gray[1:-1, 1:-1]
        + gray[:-2, 1:-1]
        + gray[2:, 1:-1]
        + gray[1:-1, :-2]
        + gray[1:-1, 2:]
    )
    lap_var = float(np.var(lap))
    # Map typical photographic Laplacian variance (20..1200) smoothly to 0..100
    sharpness = float(np.clip((np.log1p(lap_var) / np.log1p(1200.0)) * 100.0, 0.0, 100.0))

    # Exposure balance (penalize heavily clipped blacks/whites)
    mean_luma = float(np.mean(gray)) / 255.0
    clipped_ratio = float(np.mean((gray < 5.0) | (gray > 250.0)))
    exposure = float(
        np.clip(100.0 - abs(mean_luma - 0.48) * 110.0 - clipped_ratio * 90.0, 0.0, 100.0)
    )
    overall = round(sharpness * 0.65 + exposure * 0.35, 1)
    is_blurry = lap_var < 28.0

    return (
        {
            "sharpness": round(sharpness, 1),
            "exposure": round(exposure, 1),
            "overall": overall,
            "laplacian_var": round(lap_var, 1),
            "is_blurry": is_blurry,
        },
        dominant_color,
    )


class MoraVisionEngine:
    """Lazy-loading CUDA Vision Suite with automatic idle VRAM unload."""

    def __init__(self) -> None:
        self._lock = threading.RLock()
        self._device = (
            "cuda" if (torch is not None and torch.cuda.is_available()) else "cpu"
        )
        self._siglip_model_id = os.environ.get(
            "MORA_SIGLIP_MODEL", "google/siglip2-base-patch16-384"
        )
        self._siglip_model = None
        self._siglip_processor = None
        self._tag_embeddings: np.ndarray | None = None

        self._mtcnn = None
        self._facenet = None
        self._yolo = None
        self._ocr = None

        self._last_used = 0.0
        self._ttl_seconds = int(os.environ.get("MORA_VISION_TTL", "600"))
        self._status: dict[str, str] = {
            "siglip": "unloaded",
            "faces": "unloaded",
            "pets": "unloaded",
            "ocr": "unloaded",
        }

        reaper = threading.Thread(target=self._ttl_reaper, daemon=True)
        reaper.start()

    def _ttl_reaper(self) -> None:
        while True:
            time.sleep(30)
            if self._last_used <= 0:
                continue
            if time.time() - self._last_used > self._ttl_seconds:
                self.unload_all()

    def unload_all(self) -> None:
        with self._lock:
            self._siglip_model = None
            self._siglip_processor = None
            self._tag_embeddings = None
            self._mtcnn = None
            self._facenet = None
            self._yolo = None
            self._ocr = None
            self._last_used = 0.0
            for k in self._status:
                self._status[k] = "unloaded"
            if torch is not None and torch.cuda.is_available():
                torch.cuda.empty_cache()

    def status_summary(self) -> dict[str, Any]:
        return {
            "device": self._device,
            "siglip_model": self._siglip_model_id,
            "modules": dict(self._status),
        }

    def _ensure_siglip(self) -> bool:
        if self._siglip_model is not None:
            return True
        try:
            from transformers import AutoModel, AutoProcessor

            self._status["siglip"] = "loading"
            dtype = torch.float16 if self._device == "cuda" else torch.float32
            self._siglip_processor = AutoProcessor.from_pretrained(self._siglip_model_id)
            self._siglip_model = (
                AutoModel.from_pretrained(self._siglip_model_id, dtype=dtype)
                .to(self._device)
                .eval()
            )
            # Precompute tag text embeddings once
            prompts = [p for _, p in AUTO_TAG_PROMPTS]
            inputs = self._siglip_processor(
                text=prompts,
                padding="max_length",
                max_length=64,
                truncation=True,
                return_tensors="pt",
            ).to(self._device)
            with torch.no_grad():
                feats = self._siglip_model.get_text_features(**inputs)
                if not isinstance(feats, torch.Tensor):
                    feats = feats.pooler_output
                feats = feats / feats.norm(dim=-1, keepdim=True)
                self._tag_embeddings = feats.float().cpu().numpy()
            self._status["siglip"] = "ready"
            return True
        except Exception as exc:
            self._status["siglip"] = f"error: {exc}"
            return False

    def _ensure_faces(self) -> bool:
        if self._mtcnn is not None and self._facenet is not None:
            return True
        try:
            from facenet_pytorch import InceptionResnetV1, MTCNN

            self._status["faces"] = "loading"
            self._mtcnn = MTCNN(
                image_size=160,
                margin=20,
                min_face_size=36,
                thresholds=[0.65, 0.75, 0.80],
                keep_all=True,
                device=self._device,
            )
            self._facenet = (
                InceptionResnetV1(pretrained="vggface2").to(self._device).eval()
            )
            self._status["faces"] = "ready"
            return True
        except Exception as exc:
            self._status["faces"] = f"error: {exc}"
            return False

    def _ensure_yolo(self) -> bool:
        if self._yolo is not None:
            return True
        try:
            from ultralytics import YOLO

            self._status["pets"] = "loading"
            weights_path = os.environ.get("MORA_YOLO_WEIGHTS", "/srv/mora-gpu/yolov8n.pt")
            if not os.path.exists(weights_path):
                weights_path = "yolov8n.pt"
            self._yolo = YOLO(weights_path)
            self._status["pets"] = "ready"
            return True
        except Exception as exc:
            self._status["pets"] = f"error: {exc}"
            return False

    def _ensure_ocr(self) -> bool:
        if self._ocr is not None:
            return True
        try:
            from rapidocr import RapidOCR

            self._status["ocr"] = "loading"
            self._ocr = RapidOCR()
            self._status["ocr"] = "ready"
            return True
        except Exception as exc:
            self._status["ocr"] = f"error: {exc}"
            return False

    def embed_text(self, query: str) -> list[float]:
        with self._lock:
            self._last_used = time.time()
            if not self._ensure_siglip():
                raise RuntimeError(f"SigLIP unavailable: {self._status['siglip']}")
            inputs = self._siglip_processor(
                text=[query.strip().lower()],
                padding="max_length",
                max_length=64,
                truncation=True,
                return_tensors="pt",
            ).to(self._device)
            with torch.no_grad():
                feats = self._siglip_model.get_text_features(**inputs)
                if not isinstance(feats, torch.Tensor):
                    feats = feats.pooler_output
                feats = feats / feats.norm(dim=-1, keepdim=True)
                vec = feats[0].float().cpu().numpy()
            return [round(float(x), 6) for x in vec]

    def _embed_pil_image(self, img: Image.Image) -> np.ndarray | None:
        if not self._ensure_siglip():
            return None
        inputs = self._siglip_processor(images=img, return_tensors="pt").to(self._device)
        if self._device == "cuda":
            inputs = {
                k: (v.half() if torch.is_floating_point(v) else v)
                for k, v in inputs.items()
            }
        with torch.no_grad():
            feats = self._siglip_model.get_image_features(**inputs)
            if not isinstance(feats, torch.Tensor):
                feats = feats.pooler_output
            feats = feats / feats.norm(dim=-1, keepdim=True)
            return _l2_normalize(feats[0].float().cpu().numpy())

    def analyze_image(self, img: Image.Image) -> dict[str, Any]:
        t0 = time.perf_counter()
        with self._lock:
            self._last_used = time.time()

            # Work on a clean 1024px RGB proxy for fast, accurate vision analysis
            work = img.copy()
            work.thumbnail((1024, 1024), Image.Resampling.BILINEAR)
            w, h = work.size

            quality, dominant_color = compute_quality_and_color(work)

            # 1. SigLIP 2 Multilingual Semantic Embedding + Zero-Shot Auto Tags
            embedding_list: list[float] = []
            auto_tags: list[dict[str, Any]] = []
            img_vec = self._embed_pil_image(work)
            if img_vec is not None:
                embedding_list = [round(float(x), 6) for x in img_vec]
                if self._tag_embeddings is not None:
                    scores = self._tag_embeddings @ img_vec
                    # SigLIP cosine similarities typically cluster around 0.05..0.22; pick top clear matches
                    ranked = sorted(
                        zip([t for t, _ in AUTO_TAG_PROMPTS], scores.tolist()),
                        key=lambda kv: kv[1],
                        reverse=True,
                    )
                    top_score = ranked[0][1] if ranked else 0.0
                    for tag, sc in ranked[:5]:
                        if sc >= max(0.085, top_score - 0.045):
                            auto_tags.append({"tag": tag, "score": round(float(sc), 4)})

            # 2. Face Detection & 512-d Recognition Embeddings
            faces_out: list[dict[str, Any]] = []
            if self._ensure_faces():
                try:
                    boxes, probs = self._mtcnn.detect(work)
                    if boxes is not None and probs is not None:
                        aligned = self._mtcnn(work)
                        if aligned is not None:
                            if aligned.ndim == 3:
                                aligned = aligned.unsqueeze(0)
                            with torch.no_grad():
                                face_embs = (
                                    self._facenet(aligned.to(self._device))
                                    .float()
                                    .cpu()
                                    .numpy()
                                )
                            for idx, (box, prob) in enumerate(zip(boxes, probs)):
                                if prob is None or float(prob) < 0.90:
                                    continue
                                if idx >= len(face_embs):
                                    break
                                x1, y1, x2, y2 = [float(v) for v in box]
                                bw, bh = x2 - x1, y2 - y1
                                if bw < 32 or bh < 32:
                                    continue
                                emb = _l2_normalize(face_embs[idx])
                                faces_out.append(
                                    {
                                        "kind": "person",
                                        "label": "person",
                                        "confidence": round(float(prob), 4),
                                        "bbox": [
                                            round(max(0.0, x1 / w), 4),
                                            round(max(0.0, y1 / h), 4),
                                            round(min(1.0, x2 / w), 4),
                                            round(min(1.0, y2 / h), 4),
                                        ],
                                        "embedding": [round(float(x), 6) for x in emb],
                                    }
                                )
                except Exception as exc:
                    print(f"[mora-vision] face pass warning: {exc}")

            # 3. Pet Detection (YOLOv8n COCO: 14=bird, 15=cat, 16=dog) + SigLIP 2 Re-ID Crop Embedding
            pets_out: list[dict[str, Any]] = []
            if self._ensure_yolo():
                try:
                    yolo_res = self._yolo.predict(
                        work,
                        device=0 if self._device == "cuda" else "cpu",
                        classes=[14, 15, 16],
                        conf=0.42,
                        verbose=False,
                    )
                    cls_names = {14: "bird", 15: "cat", 16: "dog"}
                    for r in yolo_res:
                        if r.boxes is None:
                            continue
                        for b in r.boxes:
                            cls_id = int(b.cls[0].item())
                            conf = float(b.conf[0].item())
                            x1, y1, x2, y2 = [float(v) for v in b.xyxy[0].tolist()]
                            if (x2 - x1) < 36 or (y2 - y1) < 36:
                                continue
                            # Crop with 8% padding for visual Re-ID
                            pad_x = (x2 - x1) * 0.08
                            pad_y = (y2 - y1) * 0.08
                            crop = work.crop(
                                (
                                    max(0, int(x1 - pad_x)),
                                    max(0, int(y1 - pad_y)),
                                    min(w, int(x2 + pad_x)),
                                    min(h, int(y2 + pad_y)),
                                )
                            )
                            crop_vec = self._embed_pil_image(crop)
                            pets_out.append(
                                {
                                    "kind": "pet",
                                    "label": cls_names.get(cls_id, "pet"),
                                    "confidence": round(conf, 4),
                                    "bbox": [
                                        round(max(0.0, x1 / w), 4),
                                        round(max(0.0, y1 / h), 4),
                                        round(min(1.0, x2 / w), 4),
                                        round(min(1.0, y2 / h), 4),
                                    ],
                                    "embedding": (
                                        [round(float(x), 6) for x in crop_vec]
                                        if crop_vec is not None
                                        else []
                                    ),
                                }
                            )
                except Exception as exc:
                    print(f"[mora-vision] pet pass warning: {exc}")

            # 4. Multilingual OCR (RapidOCR)
            ocr_lines: list[str] = []
            if self._ensure_ocr():
                try:
                    ocr_res = self._ocr(np.asarray(work))
                    # RapidOCR v3 returns an object with .txts and .scores
                    txts = getattr(ocr_res, "txts", None)
                    scores = getattr(ocr_res, "scores", None)
                    if txts is not None and scores is not None:
                        for txt, sc in zip(txts, scores):
                            if float(sc) >= 0.65 and len(str(txt).strip()) >= 2:
                                ocr_lines.append(str(txt).strip())
                    elif isinstance(ocr_res, tuple) and ocr_res[0]:
                        for item in ocr_res[0]:
                            if len(item) >= 3 and float(item[2]) >= 0.65:
                                ocr_lines.append(str(item[1]).strip())
                except Exception as exc:
                    print(f"[mora-vision] ocr pass warning: {exc}")

            elapsed_ms = round((time.perf_counter() - t0) * 1000.0, 1)
            return {
                "embedding": embedding_list,
                "embedding_dim": len(embedding_list),
                "auto_tags": auto_tags,
                "faces": faces_out,
                "pets": pets_out,
                "ocr_text": " ".join(ocr_lines),
                "quality": quality,
                "dominant_color": dominant_color,
                "elapsed_ms": elapsed_ms,
                "device": self._device,
            }
