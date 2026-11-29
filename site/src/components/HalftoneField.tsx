import { type RefObject, useEffect, useLayoutEffect, useRef, useState } from 'react';

// A halftone dot field driven by "voice" rings. Each screen cell draws one dot whose size follows
// concentric waves from a source near the pointer; the visitor's mic level (when on) speeds and
// widens them. One full-screen triangle, WebGL1, no libraries.

const VERT = `
attribute vec2 a;
void main() { gl_Position = vec4(a, 0.0, 1.0); }
`;

const FRAG = `
precision mediump float;
uniform vec2 uRes;
uniform float uTime;
uniform float uPhase;
uniform vec2 uPointer;
uniform float uLevel;
uniform float uCell;
uniform vec3 uBg;
uniform vec3 uDot;
uniform vec3 uGlow;
uniform float uDotA;
uniform float uGlowA;

float hash(vec2 p) { return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }
float noise(vec2 p) {
  vec2 i = floor(p), f = fract(p);
  vec2 u = f * f * (3.0 - 2.0 * f);
  return mix(mix(hash(i), hash(i + vec2(1.0, 0.0)), u.x),
             mix(hash(i + vec2(0.0, 1.0)), hash(i + vec2(1.0, 1.0)), u.x), u.y);
}
float fbm(vec2 p) {
  float v = 0.0, a = 0.5;
  for (int i = 0; i < 4; i++) { v += a * noise(p); p *= 2.03; a *= 0.5; }
  return v;
}

void main() {
  vec2 frag = gl_FragCoord.xy;
  vec2 cell = floor(frag / uCell);
  vec2 local = fract(frag / uCell) - 0.5;
  float m = min(uRes.x, uRes.y);
  vec2 aspect = uRes / m;
  vec2 uv = ((cell + 0.5) * uCell - 0.5 * uRes) / m;
  vec2 puv = (frag - 0.5 * uRes) / m;
  vec2 src = uPointer * aspect * 0.5 * 0.35;

  float t = uTime;
  float warp = fbm(uv * 2.2 + vec2(t * 0.08, -t * 0.06));
  float d = length(uv - src);
  // The ring phase is integrated on the CPU. Multiplying the clock by the level here made the
  // rings jump whenever the level changed.
  float rings = 0.5 + 0.5 * sin(d * 22.0 - uPhase + warp * 4.0);
  float falloff = exp(-d * d * (3.4 - uLevel * 2.2));
  float field = rings * falloff * (0.55 + uLevel * 0.9) + warp * 0.16;
  float r = clamp(field, 0.0, 1.0) * 0.46;
  float aa = 1.2 / uCell;
  float dotMask = 1.0 - smoothstep(r - aa, r + aa, length(local));

  float bd = length(puv - src * 0.6) + 0.05 * sin(t * 0.9 + warp * 6.0);
  float bloom = smoothstep(0.58 + uLevel * 0.3, 0.0, bd);

  vec3 col = mix(uBg, uGlow, bloom * uGlowA);
  col = mix(col, uDot, dotMask * uDotA);
  float vig = smoothstep(1.3, 0.2, length(puv));
  col = mix(uBg, col, mix(1.0, vig, 0.55));
  gl_FragColor = vec4(col, 1.0);
}
`;

// Colour sets: dark dots on paper (light page), green dots on the dark page, and green dots on the
// always-black sections. Backgrounds match the page colours in styles.css exactly.
type Rgb = [number, number, number];
const hex = (h: string): Rgb => [1, 3, 5].map((i) => Number.parseInt(h.slice(i, i + 2), 16) / 255) as Rgb;
const VOLT = hex('#a6ff00');
const VARIANTS = {
  paper: { bg: hex('#f7f7f2'), dot: hex('#0a0a0a'), dotA: 0.9, glow: VOLT, glowA: 0.9 },
  dusk: { bg: hex('#121211'), dot: VOLT, dotA: 0.75, glow: VOLT, glowA: 0.24 },
  ink: { bg: hex('#0a0a0a'), dot: VOLT, dotA: 0.85, glow: VOLT, glowA: 0.18 },
} as const;

export type HalftoneVariant = keyof typeof VARIANTS;

type Props = {
  variant?: HalftoneVariant;
  levelRef?: RefObject<number>;
  /** Dot pitch in CSS pixels. */
  cell?: number;
  className?: string;
  /** Use it to mask the dots away from text: copy never sits directly on the field. */
  style?: React.CSSProperties;
};

function compile(gl: WebGLRenderingContext, type: number, src: string) {
  const shader = gl.createShader(type);
  if (!shader) return null;
  gl.shaderSource(shader, src);
  gl.compileShader(shader);
  return gl.getShaderParameter(shader, gl.COMPILE_STATUS) ? shader : null;
}

export function HalftoneField({ variant = 'paper', levelRef, cell = 12, className, style }: Props) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [failed, setFailed] = useState(false);
  const variantRef = useRef(variant);
  const recolor = useRef<(() => void) | null>(null);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const gl = canvas.getContext('webgl', { antialias: false, alpha: false, powerPreference: 'low-power' });
    const vs = gl && compile(gl, gl.VERTEX_SHADER, VERT);
    const fs = gl && compile(gl, gl.FRAGMENT_SHADER, FRAG);
    const program = gl?.createProgram();
    if (!gl || !vs || !fs || !program) {
      setFailed(true);
      return;
    }
    gl.attachShader(program, vs);
    gl.attachShader(program, fs);
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
      setFailed(true);
      return;
    }
    gl.useProgram(program);

    const buffer = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
    const loc = gl.getAttribLocation(program, 'a');
    gl.enableVertexAttribArray(loc);
    gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);

    const u = (name: string) => gl.getUniformLocation(program, name);
    const uRes = u('uRes');
    const uTime = u('uTime');
    const uPhase = u('uPhase');
    const uPointer = u('uPointer');
    const uLevel = u('uLevel');
    const uCell = u('uCell');
    const uBg = u('uBg');
    const uDot = u('uDot');
    const uGlow = u('uGlow');
    const uDotA = u('uDotA');
    const uGlowA = u('uGlowA');
    const setColors = () => {
      const v = VARIANTS[variantRef.current];
      gl.uniform3fv(uBg, v.bg);
      gl.uniform3fv(uDot, v.dot);
      gl.uniform3fv(uGlow, v.glow);
      gl.uniform1f(uDotA, v.dotA);
      gl.uniform1f(uGlowA, v.glowA);
    };
    setColors();

    const reduce = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    const pointer = { x: 0, y: 0, tx: 0, ty: 0 };
    let time = 6;
    let phase = time * 1.6;
    let level = 0;
    let last = performance.now();
    let raf = 0;
    let onScreen = true;

    const draw = () => {
      gl.uniform1f(uTime, time);
      gl.uniform1f(uPhase, phase);
      gl.uniform2f(uPointer, pointer.x, pointer.y);
      gl.uniform1f(uLevel, level);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    };

    const resize = () => {
      // Dots hide sub-pixel detail, so 1.5x is plenty even on 3x phones.
      const dpr = Math.min(window.devicePixelRatio || 1, 1.5);
      const w = Math.max(1, Math.round(canvas.clientWidth * dpr));
      const h = Math.max(1, Math.round(canvas.clientHeight * dpr));
      if (canvas.width !== w || canvas.height !== h) {
        canvas.width = w;
        canvas.height = h;
      }
      gl.viewport(0, 0, w, h);
      gl.uniform2f(uRes, w, h);
      gl.uniform1f(uCell, cell * dpr);
      draw();
    };

    const frame = (now: number) => {
      const dt = Math.min((now - last) / 1000, 0.05);
      last = now;
      time = (time + dt) % 600;
      // Ease the mic level so the field swells and settles instead of twitching with every
      // syllable: quick to rise, slower to fall.
      const target = levelRef?.current ?? 0;
      level += (target - level) * (1 - Math.exp(-dt * (target > level ? 10 : 3)));
      // Louder voice, faster rings. Wrap at a multiple of 2π so sin() stays continuous.
      phase = (phase + dt * (1.6 + level * 4)) % (Math.PI * 2 * 400);
      const k = 1 - Math.exp(-dt * 2.5);
      pointer.x += (pointer.tx - pointer.x) * k;
      pointer.y += (pointer.ty - pointer.y) * k;
      draw();
      raf = requestAnimationFrame(frame);
    };

    const run = () => {
      cancelAnimationFrame(raf);
      if (reduce || !onScreen || document.hidden) return;
      last = performance.now();
      raf = requestAnimationFrame(frame);
    };

    const onMove = (e: PointerEvent) => {
      const r = canvas.getBoundingClientRect();
      pointer.tx = ((e.clientX - r.left) / r.width) * 2 - 1;
      pointer.ty = -(((e.clientY - r.top) / r.height) * 2 - 1);
    };

    const ro = new ResizeObserver(resize);
    ro.observe(canvas);
    const io = new IntersectionObserver(([entry]) => {
      onScreen = entry.isIntersecting;
      run();
    });
    io.observe(canvas);
    document.addEventListener('visibilitychange', run);
    window.addEventListener('pointermove', onMove, { passive: true });
    resize();
    run();
    // A theme change only swaps colours: repaint at once, before the theme transition snapshots it.
    recolor.current = () => {
      setColors();
      draw();
    };

    return () => {
      recolor.current = null;
      cancelAnimationFrame(raf);
      ro.disconnect();
      io.disconnect();
      document.removeEventListener('visibilitychange', run);
      window.removeEventListener('pointermove', onMove);
      gl.deleteProgram(program);
      gl.deleteShader(vs);
      gl.deleteShader(fs);
      gl.deleteBuffer(buffer);
    };
  }, [cell, levelRef]);

  useLayoutEffect(() => {
    variantRef.current = variant;
    recolor.current?.();
  }, [variant]);

  if (failed) {
    const bg =
      variant === 'paper'
        ? 'radial-gradient(45% 40% at 50% 45%, #a6ff00, #f7f7f2 70%)'
        : `radial-gradient(60% 50% at 50% 45%, rgba(166,255,0,0.2), ${variant === 'ink' ? '#0a0a0a' : '#121211'} 70%)`;
    return <div aria-hidden="true" className={className} style={{ ...style, background: bg }} />;
  }
  return <canvas ref={canvasRef} aria-hidden="true" className={className} style={style} />;
}
