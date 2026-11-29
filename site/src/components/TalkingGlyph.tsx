import { useEffect, useRef } from 'react';
import type { Theme } from '../lib/theme';
import { GLYPH } from './Glyph';

// The hero "y". While the mic is live, a soft field of colour flows inside the letter: three
// blurred blobs drift on slow looping paths, speeding up and growing as you talk, over a base
// tint. It fades in when you start talking and back to the solid glyph when you stop. A glow
// behind the letter breathes with your voice. Everything runs in one rAF loop outside React and
// only touches CSS custom properties, opacity and transform.

const VIEWBOX = '105 77 111 133';
const MASK = `url("data:image/svg+xml,${encodeURIComponent(
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${VIEWBOX}"><path d="${GLYPH}"/></svg>`,
)}")`;

type Palette = { base: string; a: string; b: string; c: string; sheen: string; glow: string };

const PALETTE: Record<Theme, Palette> = {
  // Deep greens on paper so the letter stays readable over the green bloom behind it.
  light: {
    base: '#0a0a0a',
    a: '#5f9e00',
    b: '#0f5c3a',
    c: '#a6ff00',
    sheen: 'rgb(255 255 255 / 0.18)',
    glow: 'rgb(127 196 0 / 0.55)',
  },
  // Paper-white into chartreuse, mint and a warm lime on the dark page.
  dark: {
    base: '#e9f7c8',
    a: '#a6ff00',
    b: '#3dffb0',
    c: '#f4ff6a',
    sheen: 'rgb(255 255 255 / 0.35)',
    glow: 'rgb(166 255 0 / 0.6)',
  },
};

type Props = {
  levelRef: React.RefObject<number>;
  live: boolean;
  theme: Theme;
  className?: string;
};

export function TalkingGlyph({ levelRef, live, theme, className }: Props) {
  const wrap = useRef<HTMLDivElement>(null);
  const fill = useRef<HTMLDivElement>(null);
  const glow = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const el = wrap.current;
    const field = fill.current;
    const halo = glow.current;
    if (!el || !field || !halo) return;
    if (!live) {
      el.style.transform = '';
      field.style.opacity = '0';
      halo.style.opacity = '0';
      return;
    }

    let raf = 0;
    let l = 0;
    let show = 0;
    let t = Math.random() * 10;
    let last = performance.now();
    const tick = (now: number) => {
      const dt = Math.min((now - last) / 1000, 0.05);
      last = now;
      const target = levelRef.current ?? 0;
      l += (target - l) * (1 - Math.exp(-dt * (target > l ? 12 : 3.5)));

      // The colour shows once you're actually talking (not on hiss) and eases out slowly.
      const want = Math.min(1, Math.max(0, (l - 0.04) / 0.2));
      show += (want - show) * (1 - Math.exp(-dt * (want > show ? 8 : 2.5)));

      // Time runs faster the louder you are, so the blobs drift lazily when quiet and swirl when loud.
      t += dt * (0.35 + l * 1.6);
      const r = 0.55 + l * 0.35;
      field.style.setProperty('--x1', `${50 + 38 * Math.sin(t * 0.9)}%`);
      field.style.setProperty('--y1', `${40 + 34 * Math.cos(t * 0.7)}%`);
      field.style.setProperty('--x2', `${50 + 40 * Math.cos(t * 0.6 + 2)}%`);
      field.style.setProperty('--y2', `${55 + 36 * Math.sin(t * 0.8 + 1)}%`);
      field.style.setProperty('--x3', `${50 + 34 * Math.sin(t * 1.1 + 4)}%`);
      field.style.setProperty('--y3', `${50 + 40 * Math.sin(t * 0.5 + 3)}%`);
      field.style.setProperty('--r', `${(r * 100).toFixed(1)}%`);
      // A soft diagonal sheen sweeps across every few seconds.
      field.style.setProperty('--sheen', `${((t * 22) % 260) - 80}%`);
      field.style.opacity = show.toFixed(3);

      halo.style.opacity = (show * (0.35 + l * 0.65)).toFixed(3);
      halo.style.transform = `scale(${(0.85 + l * 0.35).toFixed(3)})`;
      el.style.transform = `scale(${(1 + l * 0.06).toFixed(4)}) rotate(${(l * -2.5).toFixed(3)}deg)`;
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => {
      cancelAnimationFrame(raf);
      el.style.transform = '';
      field.style.opacity = '0';
      halo.style.opacity = '0';
    };
  }, [levelRef, live]);

  const p = PALETTE[theme];
  return (
    <div ref={wrap} className="relative will-change-transform">
      <div
        ref={glow}
        aria-hidden="true"
        className="pointer-events-none absolute inset-[-12%] rounded-full blur-3xl"
        style={{
          background: `radial-gradient(closest-side, ${p.glow}, transparent)`,
          opacity: 0,
          transition: 'opacity 600ms ease-out',
          willChange: 'opacity, transform',
        }}
      />
      <svg viewBox={VIEWBOX} aria-hidden="true" className={`relative block ${className ?? ''}`}>
        <path d={GLYPH} fill="currentColor" />
      </svg>
      <div
        ref={fill}
        aria-hidden="true"
        className="pointer-events-none absolute inset-0"
        style={
          {
            opacity: 0,
            '--x1': '30%',
            '--y1': '30%',
            '--x2': '70%',
            '--y2': '60%',
            '--x3': '45%',
            '--y3': '80%',
            '--r': '55%',
            '--sheen': '-80%',
            background: [
              `linear-gradient(115deg, transparent calc(var(--sheen) - 18%), ${p.sheen} var(--sheen), transparent calc(var(--sheen) + 18%))`,
              `radial-gradient(var(--r) var(--r) at var(--x1) var(--y1), ${p.a}, transparent)`,
              `radial-gradient(var(--r) var(--r) at var(--x2) var(--y2), ${p.b}, transparent)`,
              `radial-gradient(calc(var(--r) * 0.8) calc(var(--r) * 0.8) at var(--x3) var(--y3), ${p.c}, transparent)`,
              p.base,
            ].join(', '),
            maskImage: MASK,
            WebkitMaskImage: MASK,
            maskSize: '100% 100%',
            WebkitMaskSize: '100% 100%',
            maskRepeat: 'no-repeat',
            WebkitMaskRepeat: 'no-repeat',
          } as React.CSSProperties
        }
      />
    </div>
  );
}
