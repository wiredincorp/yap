import { m, useScroll, useTransform } from 'motion/react';
import { useEffect, useRef } from 'react';
import { WIREDIN_URL } from '../lib/content';
import { externalProps, useDownload } from '../lib/platform';
import { useRelease } from '../lib/release';
import { useThemeContext } from '../lib/theme';
import type { Mic } from '../lib/useMicLevel';
import { HalftoneField } from './HalftoneField';
import { DownloadIcon, GitHubIcon } from './Icons';
import { TalkingGlyph } from './TalkingGlyph';

const EASE = [0.16, 1, 0.3, 1] as const;

function MeterBar({ levelRef, active }: { levelRef: React.RefObject<number>; active: boolean }) {
  const bar = useRef<HTMLDivElement>(null);
  const peak = useRef<HTMLDivElement>(null);
  const readout = useRef<HTMLSpanElement>(null);

  useEffect(() => {
    if (!active) return;
    let raf = 0;
    let hold = 0;
    let holdAt = 0;
    const tick = (now: number) => {
      const l = levelRef.current ?? 0;
      if (l >= hold || now - holdAt > 1200) {
        hold = l;
        holdAt = now;
      }
      if (bar.current) bar.current.style.transform = `scaleX(${l})`;
      if (peak.current) peak.current.style.left = `${hold * 100}%`;
      if (readout.current) readout.current.textContent = l < 0.01 ? '−∞' : `${(l * 54 - 60).toFixed(1)}`;
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  }, [levelRef, active]);

  return (
    <div className="flex items-center gap-3" aria-hidden="true">
      <span className="label w-12 text-ink/70">Input</span>
      <div className="relative h-1 flex-1 overflow-hidden rounded-full bg-ink/15">
        <div
          ref={bar}
          className="absolute inset-0 origin-left bg-ink"
          style={{ transform: 'scaleX(0)' }}
        />
        <div ref={peak} className="absolute top-0 h-full w-0.5 bg-volt-deep" style={{ left: '0%' }} />
      </div>
      <span ref={readout} className="label w-10 text-right tabular-nums text-ink/70">
        −∞
      </span>
    </div>
  );
}

export function Hero({ mic }: { mic: Mic }) {
  const section = useRef<HTMLElement>(null);
  const { version } = useRelease();
  const { scrollYProgress } = useScroll({ target: section, offset: ['start start', 'end start'] });
  const glyphScale = useTransform(scrollYProgress, [0, 1], [1, 1.5]);
  const glyphY = useTransform(scrollYProgress, [0, 1], ['0%', '25%']);
  const fade = useTransform(scrollYProgress, [0, 0.6], [1, 0]);
  const live = mic.state === 'live';
  const { theme } = useThemeContext();
  const DOWNLOAD = useDownload();

  const micLabel = {
    idle: 'Talk to it',
    starting: 'Listening…',
    live: 'Stop',
    denied: 'Mic blocked',
    unsupported: 'No mic here',
  }[mic.state];

  return (
    <section id="top" ref={section} className="relative h-[100svh] min-h-[620px] overflow-hidden bg-paper dark:bg-night">
      <HalftoneField
        variant={theme === 'dark' ? 'dusk' : 'paper'}
        levelRef={mic.levelRef}
        className="hero-field absolute inset-0 h-full w-full"
      />
      <div className="grain dark:hidden" />

      <div className="relative z-10 mx-auto flex h-full max-w-[1400px] flex-col px-5 pt-24 pb-[max(1.25rem,env(safe-area-inset-bottom))] md:px-10 md:pt-28 md:pb-10">
        <m.div
          className="flex items-start justify-between"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          transition={{ duration: 1, delay: 0.6 }}
        >
          <a
            href={WIREDIN_URL}
            className="label rounded-lg bg-paper/85 px-2.5 py-1.5 text-ink underline-offset-4 backdrop-blur-md hover:underline dark:bg-night/85"
          >
            wired-in presents
          </a>
          <p className="label rounded-lg bg-paper/85 px-2.5 py-1.5 text-right leading-[1.5] text-ink backdrop-blur-md dark:bg-night/85">
            v{version}
            <br />
            <span className="text-ink/65">Windows 11 · x64</span>
          </p>
        </m.div>

        {/* The glyph is the product shot. */}
        <div className="flex flex-1 items-center justify-center">
          <m.div style={{ scale: glyphScale, y: glyphY, opacity: fade }}>
            <m.div
              initial={{ opacity: 0, scale: 0.6, filter: 'blur(16px)' }}
              animate={{ opacity: 1, scale: 1, filter: 'blur(0px)' }}
              transition={{ duration: 1.4, ease: EASE }}
            >
              <TalkingGlyph
                levelRef={mic.levelRef}
                live={live}
                theme={theme}
                className="h-[20svh] max-h-[230px] min-h-[100px] w-auto text-ink drop-shadow-[0_30px_40px_rgba(0,0,0,0.18)]"
              />
            </m.div>
          </m.div>
        </div>

        <m.div
          style={{ opacity: fade }}
          className="grid gap-6 md:grid-cols-[1fr_minmax(0,420px)] md:items-end md:gap-10"
        >
          <m.h1
            className="display -mb-[0.06em] pb-[0.14em] text-[31vw] md:text-[17vw] lg:text-[15rem]"
            initial={{ y: '40%', opacity: 0 }}
            animate={{ y: '0%', opacity: 1 }}
            transition={{ duration: 1.1, ease: EASE, delay: 0.15 }}
          >
            yap
          </m.h1>

          <m.div
            className="flex flex-col gap-5 md:pb-6"
            initial={{ y: 24, opacity: 0 }}
            animate={{ y: 0, opacity: 1 }}
            transition={{ duration: 1, ease: EASE, delay: 0.35 }}
          >
            <p className="text-[22px] leading-[1.15] font-semibold tracking-[-0.03em] md:text-[26px]">
              Your microphone.
              <br />
              <span className="text-ink/60">Your chain.</span>
            </p>
            <div className="flex flex-wrap gap-2 sm:flex-nowrap">
              <a
                href={DOWNLOAD.href}
                {...externalProps(DOWNLOAD)}
                className="flex h-12 flex-1 items-center justify-center gap-2 whitespace-nowrap rounded-lg bg-ink px-4 text-[15px] font-semibold text-paper transition-transform active:scale-[0.97] md:flex-none md:px-6"
              >
                {DOWNLOAD.supported ? (
                  <>
                    <DownloadIcon className="size-[18px] shrink-0" />
                    {/* The icon already says "download"; on phones the OS is enough. Screen readers get it all. */}
                    <span>
                      <span className="sr-only md:not-sr-only">Download for </span>Windows {DOWNLOAD.archLabel}
                    </span>
                  </>
                ) : (
                  <>
                    <GitHubIcon className="size-[18px] shrink-0" />
                    <span>
                      <span className="sr-only md:not-sr-only">View on </span>GitHub
                    </span>
                  </>
                )}
              </a>
              <button
                type="button"
                onClick={mic.toggle}
                aria-pressed={live}
                className={`flex h-12 items-center justify-center gap-2 whitespace-nowrap rounded-lg px-4 text-[15px] font-semibold transition-[transform,background-color,color] active:scale-[0.97] sm:px-5 ${
                  live ? 'bg-ink text-paper' : 'bg-volt text-night'
                }`}
              >
                <span
                  className={`size-2 rounded-full ${live ? 'animate-pulse bg-[#ff3b30]' : 'bg-night'}`}
                  aria-hidden="true"
                />
                {micLabel}
              </button>
            </div>
            <MeterBar levelRef={mic.levelRef} active={live} />
            <p className="label leading-relaxed text-ink/65 normal-case tracking-normal">
              “Talk to it” listens in your browser only. Nothing is recorded or sent.
            </p>
          </m.div>
        </m.div>
      </div>
    </section>
  );
}
