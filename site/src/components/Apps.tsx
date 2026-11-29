import { m, useScroll, useTransform } from 'motion/react';
import { useRef } from 'react';
import { useRise } from '../lib/useRise';

const EASE = [0.16, 1, 0.3, 1] as const;

const ROUTE = ['Your mic', 'yap', 'Virtual cable', 'Every app'];
const APPS = ['Discord', 'OBS', 'Zoom', 'Teams', 'Steam', 'Twitch', 'Meet', 'VRChat'];

function Line({ children, from, className = '' }: { children: React.ReactNode; from: string; className?: string }) {
  const ref = useRef<HTMLParagraphElement>(null);
  const { scrollYProgress } = useScroll({ target: ref, offset: ['start end', 'end start'] });
  const x = useTransform(scrollYProgress, [0, 1], [from, '0%']);
  return (
    <m.p ref={ref} style={{ x }} className={`display whitespace-nowrap text-[17vw] md:text-[10vw] ${className}`}>
      {children}
    </m.p>
  );
}

export function Apps() {
  const rise = useRise<HTMLElement>();
  return (
    <m.section
      id="apps"
      ref={rise.ref}
      style={rise.style}
      className="relative overflow-hidden rounded-t-[28px] bg-night py-24 text-day will-change-transform md:rounded-t-[48px] md:py-40"
    >
      <div className="mx-auto max-w-[1400px] px-5 md:px-10">
        <div className="flex items-start justify-between">
          <p className="label text-day/65">03 — Other apps</p>
          <p className="label quoted text-volt">Virtual microphone</p>
        </div>
      </div>

      <div className="mt-14 flex flex-col gap-1 md:mt-20">
        <Line from="-18%" className="pl-5 md:pl-10">
          Discord hears it.
        </Line>
        <Line from="12%" className="pl-5 text-day/40 md:pl-10">
          OBS hears it.
        </Line>
        <Line from="-10%" className="pl-5 md:pl-10">
          <span className="text-volt">Everything</span> hears it.
        </Line>
      </div>

      <div className="mx-auto mt-16 grid max-w-[1400px] gap-12 px-5 md:mt-24 md:grid-cols-2 md:px-10">
        <p className="max-w-lg text-[17px] leading-snug text-day/75 md:text-[19px]">
          yap sends your processed voice through a virtual cable you already have: VB-CABLE, Virtual Audio Cable
          or Steam’s. <span className="text-day">Settings › Audio</span> finds the cable, turns it on, matches
          its formats and levels, and tells you which microphone to pick in the other app. Something off? It
          offers a one-click fix.
        </p>

        {/* Signal route, drawn like a patch diagram. */}
        <ol className="flex flex-col" aria-label="Signal route">
          {ROUTE.map((step, i) => (
            <m.li
              key={step}
              initial={{ opacity: 0, x: 24 }}
              whileInView={{ opacity: 1, x: 0 }}
              viewport={{ once: true, amount: 0.8 }}
              transition={{ duration: 0.8, ease: EASE, delay: i * 0.1 }}
              className="flex items-center gap-4 border-t border-day/15 py-4 last:border-b"
            >
              <span className="label w-8 text-day/60">{String(i + 1).padStart(2, '0')}</span>
              <span className={`flex-1 text-[22px] font-semibold tracking-[-0.03em] ${i === 1 ? 'text-volt' : ''}`}>
                {step}
              </span>
              <span className="label text-day/60" aria-hidden="true">
                {i < ROUTE.length - 1 ? '→' : '■'}
              </span>
            </m.li>
          ))}
        </ol>
      </div>

      {/* App names marquee. Decorative; the list is in the copy above. */}
      <div className="mt-20 overflow-hidden border-y border-day/15 py-5 md:mt-28" aria-hidden="true">
        <div className="marquee flex w-max gap-10 pr-10">
          {[...APPS, ...APPS].map((a, i) => (
            <span key={`${a}-${i}`} className="label quoted text-[13px] text-day/70">
              {a}
            </span>
          ))}
        </div>
      </div>
    </m.section>
  );
}
