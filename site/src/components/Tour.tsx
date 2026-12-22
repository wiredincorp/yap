import { type MotionValue, m, useScroll, useTransform } from 'motion/react';
import { useRef } from 'react';
import { TOUR } from '../lib/content';

// Apple-style pinned scroll: the headline gives way to the app window, which tilts up flat, then
// each part of the window is called out in turn.

const START = 0.42;
const STEP = (0.98 - START) / TOUR.length;

function range(i: number): [number, number, number, number] {
  const a = START + i * STEP;
  return [a, a + STEP * 0.2, a + STEP * 0.8, a + STEP];
}

function Pin({ p, i }: { p: MotionValue<number>; i: number }) {
  const [a, b, c, d] = range(i);
  const last = i === TOUR.length - 1;
  const scale = useTransform(p, [a - 0.02, b, c, d], [0.4, 1.25, 1.25, 1]);
  const active = useTransform(p, last ? [a, b] : [a, b, c, d], last ? [0, 1] : [0, 1, 1, 0]);
  const shown = useTransform(p, [START - 0.04, START], [0, 1]);
  const { x, y } = TOUR[i].pin;
  return (
    <m.div
      className="absolute -translate-x-1/2 -translate-y-1/2"
      style={{ left: `${x}%`, top: `${y}%`, opacity: shown, scale }}
    >
      <span className="relative flex size-6 items-center justify-center rounded-full bg-day font-mono text-[10px] font-bold text-night shadow-[0_0_0_3px_rgba(10,10,10,0.6)] md:size-7 md:text-[11px]">
        <m.span className="absolute inset-0 rounded-full bg-volt" style={{ opacity: active }} />
        <span className="relative">{String(i + 1).padStart(2, '0')}</span>
      </span>
    </m.div>
  );
}

function Caption({ p, i }: { p: MotionValue<number>; i: number }) {
  const [a, b, c, d] = range(i);
  const last = i === TOUR.length - 1;
  const opacity = useTransform(p, last ? [a, b] : [a, b, c, d], last ? [0, 1] : [0, 1, 1, 0]);
  const y = useTransform(p, [a, b], [16, 0]);
  const t = TOUR[i];
  return (
    <m.div style={{ opacity, y }} className="absolute inset-x-0 top-0 flex flex-col items-center gap-3 text-center">
      <span className="label text-ink/65">
        {String(i + 1).padStart(2, '0')} / {String(TOUR.length).padStart(2, '0')}
      </span>
      <p className="text-[26px] leading-none font-bold tracking-[-0.04em] md:text-[34px]">{t.key}</p>
      <p className="max-w-[34ch] text-[15px] leading-snug text-ink/70 md:text-[17px]">{t.body}</p>
    </m.div>
  );
}

export function Tour() {
  const ref = useRef<HTMLElement>(null);
  const { scrollYProgress: p } = useScroll({ target: ref, offset: ['start start', 'end end'] });

  const headOpacity = useTransform(p, [0, 0.12, 0.3], [1, 1, 0]);
  const headScale = useTransform(p, [0, 0.3], [1, 0.86]);
  // Lift instead of blur: animating `filter` on huge type repaints every frame and stutters.
  const headY = useTransform(p, [0, 0.3], ['0%', '-35%']);
  const winY = useTransform(p, [0, 0.4], ['62%', '0%']);
  const winScale = useTransform(p, [0, 0.4], [0.78, 1]);
  const winTilt = useTransform(p, [0, 0.4], [28, 0]);
  // The shadow is drawn once and faded in; animating box-shadow itself repaints a 120px blur per frame.
  const shadow = useTransform(p, [0, 0.4], [0.15, 1]);

  return (
    <section id="app" ref={ref} className="relative h-[320vh] bg-paper dark:bg-night" aria-label="The yap window">
      <div className="sticky top-0 flex h-[100svh] flex-col items-center justify-center overflow-hidden px-3 md:px-10">
        <m.h2
          style={{ opacity: headOpacity, scale: headScale, y: headY }}
          className="display absolute top-[16svh] px-4 text-center text-[15vw] md:top-[14svh] md:text-[8.5vw]"
        >
          One window.
          <br />
          <span className="text-ink/50">Every voice.</span>
        </m.h2>

        <div className="w-full max-w-[1120px]" style={{ perspective: '1600px' }}>
          <m.div
            style={{ y: winY, scale: winScale, rotateX: winTilt }}
            className="relative origin-bottom rounded-[10px] will-change-transform md:rounded-[14px]"
          >
            <m.div
              aria-hidden="true"
              style={{ opacity: shadow }}
              className="pointer-events-none absolute inset-0 rounded-[10px] shadow-[0_40px_120px_-20px_rgba(0,0,0,0.3)] md:rounded-[14px]"
            />
            <img
              src="/shots/yap-mic.png"
              width={1240}
              height={780}
              alt="The Mic tab in yap: noise suppression, high-pass, parametric EQ, compressor and limiter in a list, the EQ curve with five colored dots, and level meters along the bottom."
              className="relative block h-auto w-full rounded-[10px] ring-1 ring-black/10 md:rounded-[14px]"
            />
            {TOUR.map((t, i) => (
              <Pin key={t.key} p={p} i={i} />
            ))}
          </m.div>
        </div>

        <div className="relative mt-8 h-32 w-full max-w-xl md:mt-12">
          {TOUR.map((t, i) => (
            <Caption key={t.key} p={p} i={i} />
          ))}
        </div>
      </div>
    </section>
  );
}
