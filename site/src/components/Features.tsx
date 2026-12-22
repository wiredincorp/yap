import { m, useScroll, useTransform } from 'motion/react';
import { useRef } from 'react';

const EASE = [0.16, 1, 0.3, 1] as const;

function Card({
  children,
  className = '',
  delay = 0,
}: {
  children: React.ReactNode;
  className?: string;
  delay?: number;
}) {
  return (
    <m.article
      initial={{ opacity: 0, y: 40 }}
      whileInView={{ opacity: 1, y: 0 }}
      viewport={{ once: true, amount: 0.25 }}
      transition={{ duration: 0.9, ease: EASE, delay }}
      className={`relative overflow-hidden rounded-2xl p-6 md:p-8 ${className}`}
    >
      {children}
    </m.article>
  );
}

function Key({ children }: { children: React.ReactNode }) {
  return (
    <kbd className="inline-flex h-11 min-w-11 items-center justify-center rounded-lg bg-ink/8 px-3 font-mono text-[13px] font-semibold">
      {children}
    </kbd>
  );
}

function Narrow() {
  const ref = useRef<HTMLDivElement>(null);
  const { scrollYProgress } = useScroll({ target: ref, offset: ['start end', 'end start'] });
  const a = useTransform(scrollYProgress, [0, 1], ['12%', '-12%']);
  const b = useTransform(scrollYProgress, [0, 1], ['-4%', '4%']);
  const shots = [
    { src: '/shots/yap-narrow-effects.png', alt: 'Effects on a narrow window', y: a },
    { src: '/shots/yap-narrow-editor.png', alt: 'Editor on a narrow window', y: b },
    { src: '/shots/yap-narrow-routing.png', alt: 'Routing on a narrow window', y: a },
  ];
  return (
    <div ref={ref} className="mt-8 grid grid-cols-3 gap-2 md:gap-4">
      {shots.map((s) => (
        <m.img
          key={s.src}
          src={s.src}
          alt={s.alt}
          width={404}
          height={752}
          loading="lazy"
          style={{ y: s.y }}
          className="h-auto w-full rounded-[10px] shadow-[0_20px_50px_-15px_rgba(0,0,0,0.35)] ring-1 ring-black/10"
        />
      ))}
    </div>
  );
}

export function Features() {
  return (
    <section id="features" className="bg-paper px-5 py-24 md:px-10 md:py-40">
      <div className="mx-auto max-w-[1400px]">
        <p className="label text-ink/60">04 · Built to stay up</p>
        <h2 className="display mt-5 text-[16vw] md:text-[7vw] lg:text-[6.5rem]">
          Built to keep
          <br />
          <span className="text-ink/50">talking.</span>
        </h2>

        <div className="mt-14 grid gap-3 md:mt-20 md:grid-cols-6">
          <Card className="flex flex-col bg-volt text-night md:col-span-4">
            <p className="label">Plugin sandbox</p>
            <p className="mt-10 max-w-xl text-[28px] leading-[1.05] font-bold tracking-[-0.04em] md:mt-auto md:pt-20 md:text-[44px]">
              Every plugin is tried in a throwaway process first.
            </p>
            <p className="mt-5 max-w-lg text-[15px] leading-snug text-night/75 md:text-[17px]">
              One that crashes is stopped on its own. The rest of the chain keeps playing, and Retry brings it
              back. Plugin windows belong to the engine, so they can’t take the app down.
            </p>
          </Card>

          <Card className="bg-night text-day md:col-span-2" delay={0.08}>
            <p className="label text-day/65">Notification area</p>
            <img
              src="/shots/yap-tray-menu.png"
              alt="The yap tray flyout: running from a USB microphone to VB-CABLE, with switches for mute, monitor and bypass, then input, output, presets and stop"
              width={900}
              height={1338}
              loading="lazy"
              className="mx-auto mt-6 h-auto w-full max-w-[264px]"
            />
            <p className="mt-6 text-[15px] leading-snug text-day/75">
              Close the window and audio keeps running. Mute, monitor, presets and routing are one click away
              in the tray.
            </p>
          </Card>

          <Card className="bg-ink/5 md:col-span-3">
            <p className="label text-ink/60">Any window size</p>
            <p className="mt-6 text-[24px] leading-[1.1] font-bold tracking-[-0.035em] md:text-[30px]">
              Narrow? Effects, Editor and Routing, one at a time.
            </p>
            <Narrow />
          </Card>

          <Card className="flex flex-col justify-between gap-10 bg-ink/5 md:col-span-3" delay={0.08}>
            <div>
              <p className="label text-ink/60">Keys</p>
              <p className="mt-6 text-[24px] leading-[1.1] font-bold tracking-[-0.035em] md:text-[30px]">
                Hands stay on the keyboard.
              </p>
            </div>
            <dl className="grid gap-4">
              {[
                [['Ctrl', ','], 'Settings'],
                [['Alt', 'S'], 'Settings, too'],
                [['Esc'], 'Back'],
                [['I'], 'Input'],
                [['O'], 'Output'],
                [['V'], 'Virtual microphone'],
              ].map(([keys, what]) => (
                <div key={what as string} className="flex items-center justify-between gap-4 border-t border-ink/10 pt-4">
                  <dt className="flex gap-1.5">
                    {(keys as string[]).map((k) => (
                      <Key key={k}>{k}</Key>
                    ))}
                  </dt>
                  <dd className="label text-ink/60">{what as string}</dd>
                </div>
              ))}
            </dl>
          </Card>

          <Card className="bg-ink/5 md:col-span-3">
            <p className="label text-ink/60">Soundboard</p>
            <p className="mt-6 text-[24px] leading-[1.1] font-bold tracking-[-0.035em] md:text-[30px]">
              Drop a sound, trim it, play it into your mic.
            </p>
            <p className="mt-4 text-[15px] leading-snug text-ink/70">
              Attach pad images, drag to reorder, and trigger clips from a pad or hotkey.
            </p>
            <a
              href="/docs/#soundboard"
              className="mt-6 inline-flex h-10 items-center rounded-lg bg-ink px-4 text-[14px] font-semibold text-paper transition-transform active:scale-95 dark:bg-volt dark:text-night"
            >
              Soundboard guide
            </a>
          </Card>

          <Card className="bg-ink/5 md:col-span-3" delay={0.06}>
            <p className="label text-ink/60">App audio</p>
            <p className="mt-6 text-[24px] leading-[1.1] font-bold tracking-[-0.035em] md:text-[30px]">
              Mix music or game audio with separate out and monitor levels.
            </p>
            <p className="mt-4 text-[15px] leading-snug text-ink/70">
              Pick any running app and balance what your call hears separately from your headphones.
            </p>
            <a
              href="/docs/#app-audio"
              className="mt-6 inline-flex h-10 items-center rounded-lg bg-ink px-4 text-[14px] font-semibold text-paper transition-transform active:scale-95 dark:bg-volt dark:text-night"
            >
              App audio guide
            </a>
          </Card>

          <Card className="bg-ink/5 md:col-span-2">
            <p className="label text-ink/60">Presets</p>
            <p className="mt-6 text-[22px] leading-[1.1] font-bold tracking-[-0.035em]">
              Versioned JSON. Save, load, import, export.
            </p>
          </Card>
          <Card className="bg-ink/5 md:col-span-2" delay={0.06}>
            <p className="label text-ink/60">Monitor</p>
            <p className="mt-6 text-[22px] leading-[1.1] font-bold tracking-[-0.035em]">
              Hear yourself on a second device. Use headphones.
            </p>
          </Card>
          <Card className="bg-ink/5 md:col-span-2" delay={0.12}>
            <p className="label text-ink/60">Appearance</p>
            <p className="mt-6 text-[22px] leading-[1.1] font-bold tracking-[-0.035em]">
              Mica, Acrylic or Gradient. Light or dark. 100–150%.
            </p>
          </Card>
        </div>
      </div>
    </section>
  );
}
