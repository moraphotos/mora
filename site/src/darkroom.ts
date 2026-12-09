/**
 * Browser darkroom: photo → baked 33³ film LUT, split at a vertical hairline.
 *
 * LUT strip layout (Mora GPU node, `format=webgl_png`): width = n·n = 1089, height = n = 33,
 * texel (x = b·n + r, y = g) holds the developed colour for sRGB input (r, g, b) / (n − 1).
 * Uploaded with UNPACK_FLIP_Y_WEBGL = false. Hardware bilinear covers r/g inside one blue slice;
 * the shader blends the two neighbouring slices → trilinear.
 */

const VERT = `
attribute vec2 aPos;
varying vec2 vUv;
void main() {
  vUv = vec2(aPos.x * 0.5 + 0.5, 0.5 - aPos.y * 0.5);
  gl_Position = vec4(aPos, 0.0, 1.0);
}`;

const FRAG = `
precision highp float;
varying vec2 vUv;
uniform sampler2D uImg;
uniform sampler2D uLutA;
uniform sampler2D uLutB;
uniform float uMix;
uniform float uSplit;
uniform vec2 uScale;
uniform vec2 uOffset;
const float N = 33.0;

vec3 lut3d(sampler2D lut, vec3 c) {
  vec3 s = clamp(c, 0.0, 1.0) * (N - 1.0);
  float b0 = floor(s.b);
  float b1 = min(b0 + 1.0, N - 1.0);
  vec2 size = vec2(N * N, N);
  vec2 p0 = (vec2(b0 * N + s.r, s.g) + 0.5) / size;
  vec2 p1 = (vec2(b1 * N + s.r, s.g) + 0.5) / size;
  return mix(texture2D(lut, p0).rgb, texture2D(lut, p1).rgb, s.b - b0);
}

void main() {
  vec2 uv = vUv * uScale + uOffset;
  vec3 c = texture2D(uImg, uv).rgb;
  if (vUv.x >= uSplit) {
    c = mix(lut3d(uLutA, c), lut3d(uLutB, c), uMix);
  }
  gl_FragColor = vec4(c, 1.0);
}`;

export function loadImage(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.decoding = "async";
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error(`failed to load ${src}`));
    img.src = src;
  });
}

/** Cover-fit: which part of the image fills a canvas of the given aspect. */
function cover(canvasAspect: number, imgAspect: number, focusY: number) {
  if (canvasAspect > imgAspect) {
    const sy = imgAspect / canvasAspect;
    return { scale: [1, sy], offset: [0, (1 - sy) * focusY] };
  }
  const sx = canvasAspect / imgAspect;
  return { scale: [sx, 1], offset: [(1 - sx) / 2, 0] };
}

export class LutRenderer {
  private gl: WebGLRenderingContext;
  private uni: Record<string, WebGLUniformLocation | null> = {};
  private imgTex: WebGLTexture;
  private luts = new Map<string, WebGLTexture>();
  private img: { w: number; h: number; focusY: number } | null = null;
  private lutA: string | null = null;
  private lutB: string | null = null;
  mix = 1;
  split = 0.5;

  static create(canvas: HTMLCanvasElement): LutRenderer | null {
    const gl = canvas.getContext("webgl", { antialias: false, alpha: false, preserveDrawingBuffer: false });
    if (!gl) return null;
    try {
      return new LutRenderer(gl);
    } catch {
      return null;
    }
  }

  private constructor(gl: WebGLRenderingContext) {
    this.gl = gl;
    const prog = gl.createProgram()!;
    for (const [type, src] of [[gl.VERTEX_SHADER, VERT], [gl.FRAGMENT_SHADER, FRAG]] as const) {
      const sh = gl.createShader(type)!;
      gl.shaderSource(sh, src);
      gl.compileShader(sh);
      if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(sh) ?? "shader");
      gl.attachShader(prog, sh);
    }
    gl.linkProgram(prog);
    if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(prog) ?? "link");
    gl.useProgram(prog);
    const buf = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buf);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
    const loc = gl.getAttribLocation(prog, "aPos");
    gl.enableVertexAttribArray(loc);
    gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
    for (const n of ["uImg", "uLutA", "uLutB", "uMix", "uSplit", "uScale", "uOffset"]) {
      this.uni[n] = gl.getUniformLocation(prog, n);
    }
    gl.uniform1i(this.uni.uImg, 0);
    gl.uniform1i(this.uni.uLutA, 1);
    gl.uniform1i(this.uni.uLutB, 2);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false);
    this.imgTex = this.texture();
  }

  private texture() {
    const gl = this.gl;
    const t = gl.createTexture()!;
    gl.bindTexture(gl.TEXTURE_2D, t);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    return t;
  }

  addLut(id: string, img: HTMLImageElement) {
    const gl = this.gl;
    const t = this.texture();
    gl.pixelStorei(gl.UNPACK_COLORSPACE_CONVERSION_WEBGL, gl.NONE); // LUT texels are data, not colour
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGB, gl.RGB, gl.UNSIGNED_BYTE, img);
    this.luts.set(id, t);
  }

  hasLut(id: string) {
    return this.luts.has(id);
  }

  /** Cross-fade from the current stock to `id` (caller animates `mix` 0 → 1). */
  setLut(id: string) {
    this.lutA = this.lutB ?? id;
    this.lutB = id;
    this.mix = this.lutA === id ? 1 : 0;
  }

  setImage(source: TexImageSource, w: number, h: number, focusY: number) {
    const gl = this.gl;
    gl.bindTexture(gl.TEXTURE_2D, this.imgTex);
    gl.pixelStorei(gl.UNPACK_COLORSPACE_CONVERSION_WEBGL, gl.BROWSER_DEFAULT_WEBGL); // photos: honour ICC → sRGB
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGB, gl.RGB, gl.UNSIGNED_BYTE, source);
    this.img = { w, h, focusY };
  }

  get maxTextureSize(): number {
    return this.gl.getParameter(this.gl.MAX_TEXTURE_SIZE);
  }

  draw() {
    const gl = this.gl;
    const canvas = gl.canvas as HTMLCanvasElement;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const w = Math.round(canvas.clientWidth * dpr);
    const h = Math.round(canvas.clientHeight * dpr);
    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w;
      canvas.height = h;
    }
    const a = this.lutA && this.luts.get(this.lutA);
    const b = this.lutB && this.luts.get(this.lutB);
    if (!this.img || !a || !b || !w || !h) return;
    const fit = cover(w / h, this.img.w / this.img.h, this.img.focusY);
    gl.viewport(0, 0, w, h);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.imgTex);
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, a);
    gl.activeTexture(gl.TEXTURE2);
    gl.bindTexture(gl.TEXTURE_2D, b);
    gl.uniform1f(this.uni.uMix, this.mix);
    gl.uniform1f(this.uni.uSplit, this.split);
    gl.uniform2f(this.uni.uScale, fit.scale[0], fit.scale[1]);
    gl.uniform2f(this.uni.uOffset, fit.offset[0], fit.offset[1]);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }
}

/** Downscale a decoded photo so its long edge fits the GPU (and keeps phones responsive). */
export function fitToEdge(img: HTMLImageElement | ImageBitmap, maxEdge: number): HTMLCanvasElement | null {
  const long = Math.max(img.width, img.height);
  if (long <= maxEdge) return null;
  const k = maxEdge / long;
  const c = document.createElement("canvas");
  c.width = Math.round(img.width * k);
  c.height = Math.round(img.height * k);
  const ctx = c.getContext("2d")!;
  ctx.imageSmoothingQuality = "high";
  ctx.drawImage(img, 0, 0, c.width, c.height);
  return c;
}

/**
 * No-WebGL fallback: develop the photo once on the CPU with the same trilinear lookup,
 * returning a canvas the hero can clip against the original.
 */
export function developOnCpu(photo: CanvasImageSource, w: number, h: number, lut: HTMLImageElement): HTMLCanvasElement {
  const N = 33;
  const lc = document.createElement("canvas");
  lc.width = N * N;
  lc.height = N;
  const lctx = lc.getContext("2d", { colorSpace: "srgb" } as CanvasRenderingContext2DSettings)!;
  lctx.drawImage(lut, 0, 0);
  const L = lctx.getImageData(0, 0, N * N, N).data;
  const out = document.createElement("canvas");
  out.width = w;
  out.height = h;
  const ctx = out.getContext("2d")!;
  ctx.drawImage(photo, 0, 0, w, h);
  const im = ctx.getImageData(0, 0, w, h);
  const d = im.data;
  const k = (N - 1) / 255;
  const at = (r: number, g: number, b: number, ch: number) => L[(g * N * N + b * N + r) * 4 + ch];
  for (let i = 0; i < d.length; i += 4) {
    const r = d[i] * k, g = d[i + 1] * k, b = d[i + 2] * k;
    const r0 = Math.floor(r), g0 = Math.floor(g), b0 = Math.floor(b);
    const r1 = Math.min(r0 + 1, N - 1), g1 = Math.min(g0 + 1, N - 1), b1 = Math.min(b0 + 1, N - 1);
    const fr = r - r0, fg = g - g0, fb = b - b0;
    for (let ch = 0; ch < 3; ch++) {
      const c00 = at(r0, g0, b0, ch) * (1 - fr) + at(r1, g0, b0, ch) * fr;
      const c10 = at(r0, g1, b0, ch) * (1 - fr) + at(r1, g1, b0, ch) * fr;
      const c01 = at(r0, g0, b1, ch) * (1 - fr) + at(r1, g0, b1, ch) * fr;
      const c11 = at(r0, g1, b1, ch) * (1 - fr) + at(r1, g1, b1, ch) * fr;
      const c0 = c00 * (1 - fg) + c10 * fg;
      const c1 = c01 * (1 - fg) + c11 * fg;
      d[i + ch] = c0 * (1 - fb) + c1 * fb;
    }
  }
  ctx.putImageData(im, 0, 0);
  return out;
}
