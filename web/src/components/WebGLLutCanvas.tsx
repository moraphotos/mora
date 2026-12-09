import { useEffect, useRef, useState } from "react";

/**
 * 60fps WebGL film preview: photo → exposure (linear light) → trilinear 3D LUT → contrast / warmth.
 *
 * LUT strip layout from the GPU node (`format=webgl_png`, UNPACK_FLIP_Y = false):
 *   width = n*n, height = n, texel (x = b*n + r, y = g) holds the graded colour for input (r, g, b) / (n-1).
 */

const lutImages = new Map<string, Promise<HTMLImageElement>>();

/** Fetch (once) and decode a LUT strip; hovering a stock card calls this before the swap. */
export function preloadLut(url: string): Promise<HTMLImageElement> {
  let p = lutImages.get(url);
  if (!p) {
    p = new Promise<HTMLImageElement>((resolve, reject) => {
      const img = new Image();
      img.decoding = "async";
      img.onload = () => resolve(img);
      img.onerror = () => {
        lutImages.delete(url);
        reject(new Error(`LUT ${url} failed to load`));
      };
      img.src = url;
    });
    lutImages.set(url, p);
  }
  return p;
}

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
uniform sampler2D uLut;
uniform float uN;
uniform float uLutOn;
uniform float uGain;
uniform float uContrast;
uniform float uWarmth;

vec3 toLinear(vec3 c) { return mix(c / 12.92, pow((c + 0.055) / 1.055, vec3(2.4)), step(0.04045, c)); }
vec3 toSrgb(vec3 c) { return mix(c * 12.92, 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, step(0.0031308, c)); }

vec3 lut3d(vec3 c) {
  vec3 s = clamp(c, 0.0, 1.0) * (uN - 1.0);
  float b0 = floor(s.b);
  float b1 = min(b0 + 1.0, uN - 1.0);
  vec2 size = vec2(uN * uN, uN);
  vec2 p0 = (vec2(b0 * uN + s.r, s.g) + 0.5) / size;
  vec2 p1 = (vec2(b1 * uN + s.r, s.g) + 0.5) / size;
  return mix(texture2D(uLut, p0).rgb, texture2D(uLut, p1).rgb, s.b - b0);
}

void main() {
  vec3 c = texture2D(uImg, vUv).rgb;
  c = toSrgb(clamp(toLinear(c) * uGain, 0.0, 1.0));
  if (uLutOn > 0.5) c = lut3d(c);
  c = (c - 0.5) * uContrast + 0.5;
  c *= vec3(1.0 + uWarmth * 0.08, 1.0, 1.0 - uWarmth * 0.08);
  gl_FragColor = vec4(clamp(c, 0.0, 1.0), 1.0);
}`;

interface Props {
  imageUrl: string;
  lutUrl: string | null;
  /** Camera exposure in EV: multiplies linear light by 2^ev. */
  exposureEv?: number;
  /** -100..100 */
  contrast?: number;
  /** -100..100 (+ = warmer) */
  warmth?: number;
  className?: string;
  onImageSize?: (w: number, h: number) => void;
  onLutReady?: (url: string | null) => void;
  /** The photo at `imageUrl` is decoded and on screen. */
  onLoad?: () => void;
  /** The photo at `imageUrl` could not be loaded or decoded. */
  onError?: () => void;
}

interface GlState {
  gl: WebGLRenderingContext;
  uni: Record<string, WebGLUniformLocation | null>;
  img: WebGLTexture;
  lut: WebGLTexture;
  lutN: number;
  hasImg: boolean;
}

function compile(gl: WebGLRenderingContext, type: number, src: string) {
  const sh = gl.createShader(type)!;
  gl.shaderSource(sh, src);
  gl.compileShader(sh);
  if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(sh) ?? "shader");
  return sh;
}

function makeTexture(gl: WebGLRenderingContext) {
  const t = gl.createTexture()!;
  gl.bindTexture(gl.TEXTURE_2D, t);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  return t;
}

export function WebGLLutCanvas({
  imageUrl,
  lutUrl,
  exposureEv = 0,
  contrast = 0,
  warmth = 0,
  className,
  onImageSize,
  onLutReady,
  onLoad,
  onError,
}: Props) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const glRef = useRef<GlState | null>(null);
  /** No WebGL (context refused or shaders failed): show the plain photo instead of a black canvas. */
  const [noGl, setNoGl] = useState(false);
  const cb = useRef({ onImageSize, onLoad, onError });
  cb.current = { onImageSize, onLoad, onError };
  const frame = useRef(0);
  const uniforms = useRef({ exposureEv, contrast, warmth, lutOn: false });
  uniforms.current.exposureEv = exposureEv;
  uniforms.current.contrast = contrast;
  uniforms.current.warmth = warmth;

  const draw = () => {
    cancelAnimationFrame(frame.current);
    frame.current = requestAnimationFrame(() => {
      const s = glRef.current;
      if (!s || !s.hasImg) return;
      const { gl, uni } = s;
      const u = uniforms.current;
      gl.viewport(0, 0, gl.drawingBufferWidth, gl.drawingBufferHeight);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, s.img);
      gl.activeTexture(gl.TEXTURE1);
      gl.bindTexture(gl.TEXTURE_2D, s.lut);
      gl.uniform1f(uni.uN, s.lutN);
      gl.uniform1f(uni.uLutOn, u.lutOn ? 1 : 0);
      gl.uniform1f(uni.uGain, Math.pow(2, u.exposureEv));
      gl.uniform1f(uni.uContrast, 1 + u.contrast / 100);
      gl.uniform1f(uni.uWarmth, u.warmth / 100);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    });
  };

  // One-time GL setup
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const gl = canvas.getContext("webgl", { premultipliedAlpha: false, antialias: false });
    if (!gl) {
      setNoGl(true);
      return;
    }
    try {
      const prog = gl.createProgram()!;
      gl.attachShader(prog, compile(gl, gl.VERTEX_SHADER, VERT));
      gl.attachShader(prog, compile(gl, gl.FRAGMENT_SHADER, FRAG));
      gl.linkProgram(prog);
      if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(prog) ?? "link");
      gl.useProgram(prog);
      const buf = gl.createBuffer();
      gl.bindBuffer(gl.ARRAY_BUFFER, buf);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
      const loc = gl.getAttribLocation(prog, "aPos");
      gl.enableVertexAttribArray(loc);
      gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
      gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
      const uni: GlState["uni"] = {};
      for (const n of ["uImg", "uLut", "uN", "uLutOn", "uGain", "uContrast", "uWarmth"]) uni[n] = gl.getUniformLocation(prog, n);
      gl.uniform1i(uni.uImg, 0);
      gl.uniform1i(uni.uLut, 1);
      glRef.current = { gl, uni, img: makeTexture(gl), lut: makeTexture(gl), lutN: 33, hasImg: false };
    } catch (e) {
      console.warn("WebGL preview unavailable, falling back to <img>:", e);
      gl.getExtension("WEBGL_lose_context")?.loseContext();
      setNoGl(true);
      return;
    }
    return () => {
      cancelAnimationFrame(frame.current);
      gl.getExtension("WEBGL_lose_context")?.loseContext();
      glRef.current = null;
    };
  }, []);

  // Photo: wipe the previous one first so ←/→ never shows a stale frame while the next decodes.
  useEffect(() => {
    if (noGl) return;
    const s0 = glRef.current;
    if (s0) {
      cancelAnimationFrame(frame.current);
      s0.hasImg = false;
      s0.gl.clearColor(0, 0, 0, 0);
      s0.gl.clear(s0.gl.COLOR_BUFFER_BIT);
    }
    let alive = true;
    const img = new Image();
    img.decoding = "async";
    img.onload = () => {
      const s = glRef.current;
      const canvas = canvasRef.current;
      if (!alive || !s || !canvas) return;
      canvas.width = img.naturalWidth;
      canvas.height = img.naturalHeight;
      const { gl } = s;
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, s.img);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGB, gl.RGB, gl.UNSIGNED_BYTE, img);
      s.hasImg = true;
      cb.current.onImageSize?.(img.naturalWidth, img.naturalHeight);
      draw();
      cb.current.onLoad?.();
    };
    img.onerror = () => {
      if (alive) cb.current.onError?.();
    };
    img.src = imageUrl;
    return () => {
      alive = false;
      img.onload = img.onerror = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [imageUrl, noGl]);

  // LUT strip (cached across stocks; hover → instant swap)
  useEffect(() => {
    let alive = true;
    if (!lutUrl) {
      uniforms.current.lutOn = false;
      draw();
      onLutReady?.(null);
      return;
    }
    preloadLut(lutUrl)
      .then((img) => {
        const s = glRef.current;
        if (!alive || !s) return;
        const { gl } = s;
        gl.activeTexture(gl.TEXTURE1);
        gl.bindTexture(gl.TEXTURE_2D, s.lut);
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGB, gl.RGB, gl.UNSIGNED_BYTE, img);
        s.lutN = img.naturalHeight;
        uniforms.current.lutOn = true;
        draw();
        onLutReady?.(lutUrl);
      })
      .catch(() => {
        if (!alive) return;
        uniforms.current.lutOn = false;
        draw();
        onLutReady?.(null);
      });
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [lutUrl]);

  // Slider drags: just a redraw, no React re-layout
  useEffect(draw, [exposureEv, contrast, warmth]);

  if (noGl) {
    return (
      <img
        src={imageUrl}
        alt=""
        draggable={false}
        className={`${className ?? ""} object-contain`}
        onLoad={(e) => {
          cb.current.onImageSize?.(e.currentTarget.naturalWidth, e.currentTarget.naturalHeight);
          cb.current.onLoad?.();
        }}
        onError={() => cb.current.onError?.()}
      />
    );
  }
  return <canvas ref={canvasRef} className={className} />;
}
