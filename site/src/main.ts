import { LutRenderer, developOnCpu, fitToEdge, loadImage } from "./darkroom";
import { STRINGS, type Key, type Lang } from "./i18n";

/** The 8 stocks baked into /public/luts (33³ strips from the Mora GPU node's /v1/darkroom/preset-luts). */
const STOCKS = [
  { id: "kodak_portra_400", name: "Portra 400", edge: "KODAK PORTRA 400" },
  { id: "kodak_vision3_500t", name: "Vision3 500T", edge: "KODAK VISION3 500T" },
  { id: "kodak_gold_200", name: "Gold 200", edge: "KODAK GOLD 200" },
  { id: "fujifilm_velvia_100", name: "Velvia 100", edge: "FUJIFILM VELVIA 100" },
  { id: "kodak_kodachrome_64", name: "Kodachrome 64", edge: "KODAK KODACHROME 64" },
  { id: "fujifilm_pro_400h", name: "Pro 400H", edge: "FUJIFILM PRO 400H" },
  { id: "kodak_ektar_100", name: "Ektar 100", edge: "KODAK EKTAR 100" },
  { id: "kodak_portra_800_push1", name: "Portra 800 +1", edge: "KODAK PORTRA 800 PUSH+1" },
];

/** Scenic demo frames (no people). focusY: vertical cover-crop focus, 0 = top. */
const FRAMES = [
  { src: "/demo/hero-1.jpg", label: "HENNINGSVÆR · LOFOTEN", alt: "Henningsvær, Lofoten, seen from above", focusY: 0.55 },
  { src: "/demo/hero-2.jpg", label: "LAKE TEKAPO · NEW ZEALAND", alt: "Stone church at Lake Tekapo in falling snow", focusY: 0.6 },
];

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const frame = $<HTMLDivElement>("frame");
const base = $<HTMLImageElement>("base");
const glCanvas = $<HTMLCanvasElement>("gl");
const cpuCanvas = $<HTMLCanvasElement>("cpu");
const hairline = $<HTMLDivElement>("hairline");
const caption = $<HTMLSpanElement>("caption");
const fileInput = $<HTMLInputElement>("file");

let lang: Lang = "en";
let stock = STOCKS[0];
let frameIdx: number | null = 0; // null = the visitor's own photo
let split = 0.5;
let photo: { source: CanvasImageSource; w: number; h: number } | null = null;
let ownUrl: string | null = null;

const t = (k: Key) => STRINGS[lang][k];

/* ---------- language ---------- */

function applyLang(next: Lang) {
  lang = next;
  document.documentElement.lang = lang === "zh" ? "zh-CN" : "en";
  document.title = t("title");
  for (const el of document.querySelectorAll<HTMLElement>("[data-i18n]")) el.textContent = t(el.dataset.i18n as Key);
  for (const b of document.querySelectorAll<HTMLButtonElement>("[data-lang]")) b.setAttribute("aria-pressed", String(b.dataset.lang === lang));
  if (frameIdx === null) caption.textContent = t("yours");
  try {
    localStorage.setItem("mora.lang", lang);
  } catch {}
}

function initialLang(): Lang {
  try {
    const saved = localStorage.getItem("mora.lang");
    if (saved === "en" || saved === "zh") return saved;
  } catch {}
  return navigator.language.toLowerCase().startsWith("zh") ? "zh" : "en";
}

/* ---------- darkroom ---------- */

const gl = LutRenderer.create(glCanvas);
const lutCache = new Map<string, Promise<HTMLImageElement>>();
const lutImage = (id: string) => {
  if (!lutCache.has(id)) lutCache.set(id, loadImage(`/luts/${id}.png`));
  return lutCache.get(id)!;
};

let raf = 0;
function draw() {
  if (gl && !raf) raf = requestAnimationFrame(() => ((raf = 0), gl.draw()));
}

function setSplit(x: number) {
  split = Math.min(1, Math.max(0, x));
  hairline.style.left = `${split * 100}%`;
  cpuCanvas.style.clipPath = `inset(0 0 0 ${split * 100}%)`;
  frame.setAttribute("aria-valuenow", String(Math.round(split * 100)));
  if (gl) {
    gl.split = split;
    draw();
  }
}

/** Develop the current photo with the current stock (WebGL, else CPU, else stay static). */
async function develop(crossfade: boolean) {
  const id = stock.id;
  const lut = await lutImage(id).catch(() => null);
  if (!lut || !photo || id !== stock.id) return;
  if (gl) {
    if (!gl.hasLut(id)) gl.addLut(id, lut);
    gl.setLut(id);
    glCanvas.hidden = false;
    if (crossfade && gl.mix < 1) {
      const start = performance.now();
      const step = (now: number) => {
        const k = Math.min(1, (now - start) / 450);
        gl.mix = k * k * (3 - 2 * k);
        gl.draw();
        if (k < 1) requestAnimationFrame(step);
      };
      requestAnimationFrame(step);
    } else {
      gl.mix = 1;
      draw();
    }
  } else {
    const dev = developOnCpu(photo.source, photo.w, photo.h, lut);
    cpuCanvas.width = dev.width;
    cpuCanvas.height = dev.height;
    cpuCanvas.getContext("2d")!.drawImage(dev, 0, 0);
    cpuCanvas.hidden = false;
  }
  hairline.hidden = false;
}

async function showPhoto(src: string, alt: string, focusY: number, decoded: HTMLImageElement | ImageBitmap) {
  base.src = src;
  base.alt = alt;
  base.style.objectPosition = `50% ${focusY * 100}%`;
  cpuCanvas.style.objectPosition = base.style.objectPosition;
  const edge = gl ? Math.min(gl.maxTextureSize, 4096) : 1600; // CPU path stays light
  const source = fitToEdge(decoded, edge) ?? decoded;
  photo = { source, w: source.width, h: source.height };
  if (gl) gl.setImage(source, source.width, source.height, focusY);
  await develop(false);
}

async function selectFrame(i: number) {
  const f = FRAMES[i];
  frameIdx = i;
  caption.textContent = f.label;
  for (const b of document.querySelectorAll<HTMLButtonElement>("[data-frame]")) b.setAttribute("aria-pressed", String(Number(b.dataset.frame) === i));
  const img = await loadImage(f.src).catch(() => null);
  if (img && frameIdx === i) await showPhoto(f.src, f.alt, f.focusY, img);
}

async function openFile(file: File | undefined) {
  if (!file) return;
  let bitmap: ImageBitmap;
  try {
    bitmap = await createImageBitmap(file, { imageOrientation: "from-image" });
  } catch {
    return; // not a decodable image (e.g. RAW / HEIC in most browsers): keep the current frame
  }
  if (ownUrl) URL.revokeObjectURL(ownUrl);
  ownUrl = URL.createObjectURL(file);
  frameIdx = null;
  caption.textContent = t("yours");
  for (const b of document.querySelectorAll<HTMLButtonElement>("[data-frame]")) b.setAttribute("aria-pressed", "false");
  await showPhoto(ownUrl, file.name, 0.5, bitmap);
}

function selectStock(i: number) {
  stock = STOCKS[i];
  $("edge").textContent = stock.edge;
  ($("demo") as HTMLAnchorElement).href = `https://demo.moraphotos.com/?stock=${stock.id}`;
  for (const [j, b] of [...$("stocks").children].entries()) b.setAttribute("aria-checked", String(j === i));
  void develop(true);
}

/* ---------- wiring ---------- */

$("stocks").append(
  ...STOCKS.map((s, i) => {
    const b = document.createElement("button");
    b.type = "button";
    b.role = "radio";
    b.textContent = s.name;
    b.setAttribute("aria-checked", String(i === 0));
    b.addEventListener("click", () => selectStock(i));
    return b;
  }),
);

const follow = (e: PointerEvent) => {
  const r = frame.getBoundingClientRect();
  setSplit((e.clientX - r.left) / r.width);
};
frame.addEventListener("pointermove", follow);
frame.addEventListener("pointerdown", follow);
frame.addEventListener("keydown", (e) => {
  const step = { ArrowLeft: -0.05, ArrowRight: 0.05, Home: -1, End: 1 }[e.key];
  if (step === undefined) return;
  e.preventDefault();
  setSplit(split + step);
});
new ResizeObserver(draw).observe(frame);

for (const b of document.querySelectorAll<HTMLButtonElement>("[data-frame]")) {
  b.addEventListener("click", () => void selectFrame(Number(b.dataset.frame)));
}

$("pick").addEventListener("click", () => fileInput.click());
fileInput.addEventListener("change", () => {
  void openFile(fileInput.files?.[0]);
  fileInput.value = "";
});

const hasFiles = (e: DragEvent) => e.dataTransfer?.types.includes("Files") ?? false;
document.addEventListener("dragover", (e) => {
  if (!hasFiles(e)) return;
  e.preventDefault();
  frame.classList.add("dragging");
});
document.addEventListener("dragleave", (e) => {
  if (!e.relatedTarget) frame.classList.remove("dragging");
});
document.addEventListener("drop", (e) => {
  if (!hasFiles(e)) return;
  e.preventDefault();
  frame.classList.remove("dragging");
  void openFile(e.dataTransfer!.files[0]);
});

for (const b of document.querySelectorAll<HTMLButtonElement>("[data-lang]")) {
  b.addEventListener("click", () => applyLang(b.dataset.lang as Lang));
}

$("copy").addEventListener("click", async () => {
  const btn = $("copy");
  try {
    await navigator.clipboard.writeText($("snippet").textContent ?? "");
    btn.textContent = t("copied");
    setTimeout(() => (btn.textContent = t("copy")), 1600);
  } catch {}
});

applyLang(initialLang());
setSplit(0.5);
void selectFrame(0);
