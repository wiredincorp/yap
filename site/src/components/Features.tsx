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
  const a = useTransform(scrollYProgress, [0, 1], ['10%', '0%']);
  const b = useTransform(scrollYProgress, [0, 1], ['0%', '10%']);
  const shots = [
    { src: '/shots/yap-narrow-effects.png', alt: 'Effects in a narrow window', y: a },
    { src: '/shots/yap-narrow-editor.png', alt: 'The equalizer in a narrow window', y: b },
  ];
  return (
    <div ref={ref} className="mt-8 grid grid-cols-2 gap-2 pb-[16%] md:gap-4">
      {shots.map((s) => (
        <m.img
          key={s.src}
          src={s.src}
          alt={s.alt}
          width={454}
          height={780}
          loading="lazy"
          style={{ y: s.y }}
          className="h-auto w-full rounded-[10px] shadow-[0_20px_50px_-15px_rgba(0,0,0,0.35)] ring-1 ring-black/10"
        />
      ))}
    </div>
  );
}

function Window({ src, alt }: { src: string; alt: string }) {
  return (
    <img
      src={src}
      alt={alt}
      width={1240}
      height={780}
      loading="lazy"
      className="mt-6 h-auto w-full rounded-[10px] shadow-[0_20px_50px_-15px_rgba(0,0,0,0.35)]"
    />
  );
}

function Shot({
  label,
  title,
  body,
  src,
  alt,
  delay,
}: {
  label: string;
  title: string;
  body: string;
  src: string;
  alt: string;
  delay?: number;
}) {
  return (
    <Card className="bg-ink/5 md:col-span-3" delay={delay}>
      <p className="label text-ink/60">{label}</p>
      <p className="mt-6 text-[24px] leading-[1.1] font-bold tracking-[-0.035em] md:text-[30px]">{title}</p>
      <p className="mt-4 text-[15px] leading-snug text-ink/70">{body}</p>
      <Window src={src} alt={alt} />
    </Card>
  );
}

export function Features() {
  return (
    <section id="features" className="bg-paper px-5 py-24 md:px-10 md:py-40">
      <div className="mx-auto max-w-[1400px]">
        <p className="label text-ink/60">05 · Built to stay up</p>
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
              One that crashes is stopped on its own. The rest of the chain keeps playing, and Try again brings it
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
              Close the window and audio keeps running. Mute, presets and your devices are one click away in
              the tray.
            </p>
          </Card>

          <Card className="bg-ink/5 md:col-span-3">
            <p className="label text-ink/60">Any window size</p>
            <p className="mt-6 text-[24px] leading-[1.1] font-bold tracking-[-0.035em] md:text-[30px]">
              Fits beside your game or call.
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
                [['Ctrl', '1'], 'Mic'],
                [['Ctrl', '2'], 'Headphones'],
                [['Ctrl', '3'], 'Mixer'],
                [['Ctrl', '4'], 'Soundboard'],
                [['Ctrl', 'K'], 'Search everything'],
                [['Ctrl', ','], 'Settings'],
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

          <Shot
            label="Headphones"
            title="Tune everything you hear."
            body="Five simple sliders, a full equalizer, or an AutoEq tuning made for your headphones."
            src="/shots/yap-headphones.png"
            alt="The Headphones tab with a seven-band equalizer curve and the key of the music playing"
          />
          <Shot
            label="Mixer"
            title="One slider for them. One for you."
            body="Every app that plays sound shows up by itself. Nobody else hears it until you raise its slider."
            src="/shots/yap-mixer.png"
            alt="The Mixer tab with a strip each for a mic, a soundboard, a second input, a music app and a game"
            delay={0.08}
          />

          <Card className="bg-ink/5 md:col-span-3">
            <p className="label text-ink/60">Soundboard</p>
            <p className="mt-6 text-[24px] leading-[1.1] font-bold tracking-[-0.035em] md:text-[30px]">
              Drop a sound, trim it, play it into your mic.
            </p>
            <p className="mt-4 text-[15px] leading-snug text-ink/70">
              Up to 96 sounds, each with its own color or picture. Show them as pads or a list.
            </p>
            <Window src="/shots/yap-soundboard.png" alt="The Soundboard tab with sixteen colored sounds in a list" />
            <a
              href="/docs/#soundboard"
              className="mt-6 inline-flex h-10 items-center rounded-lg bg-ink px-4 text-[14px] font-semibold text-paper transition-transform active:scale-95 dark:bg-volt dark:text-night"
            >
              Soundboard guide
            </a>
          </Card>

          <Card className="bg-ink/5 md:col-span-3" delay={0.06}>
            <p className="label text-ink/60">Plugins</p>
            <p className="mt-6 text-[24px] leading-[1.1] font-bold tracking-[-0.035em] md:text-[30px]">
              Your whole plugin collection, sorted.
            </p>
            <p className="mt-4 text-[15px] leading-snug text-ink/70">
              Folders on the left, stars for favorites, and a switch to hide the ones you never use.
            </p>
            <Window src="/shots/yap-plugins.png" alt="The plugin page with folders on the left and a list of plugins on the right" />
            <a
              href="/docs/#effects-and-presets"
              className="mt-6 inline-flex h-10 items-center rounded-lg bg-ink px-4 text-[14px] font-semibold text-paper transition-transform active:scale-95 dark:bg-volt dark:text-night"
            >
              Plugin guide
            </a>
          </Card>

          <Card className="grid items-center gap-x-10 bg-ink/5 md:col-span-6 md:grid-cols-[1fr_1.4fr]">
            <div>
              <p className="label text-ink/60">Hotkeys</p>
              <p className="mt-6 text-[24px] leading-[1.1] font-bold tracking-[-0.035em] md:text-[30px]">
                Mute from anywhere, even in a game.
              </p>
              <p className="mt-4 text-[15px] leading-snug text-ink/70">
                Mute, push to talk, switch your effects or play a sound. Keys and side mouse buttons keep working while
                yap is in the tray.
              </p>
              <a
                href="/docs/#hotkeys"
                className="mt-6 inline-flex h-10 items-center rounded-lg bg-ink px-4 text-[14px] font-semibold text-paper transition-transform active:scale-95 dark:bg-volt dark:text-night"
              >
                Hotkey guide
              </a>
            </div>
            <Window src="/shots/yap-hotkeys.png" alt="The Hotkeys page with keys set for mute, push to talk, stopping sounds and an air horn" />
          </Card>

          <Card className="bg-ink/5 md:col-span-2">
            <p className="label text-ink/60">Presets</p>
            <p className="mt-6 text-[22px] leading-[1.1] font-bold tracking-[-0.035em]">
              Clean voice, Podcast, Game chat and more. Or save your own.
            </p>
          </Card>
          <Card className="bg-ink/5 md:col-span-2" delay={0.06}>
            <p className="label text-ink/60">Monitor</p>
            <p className="mt-6 text-[22px] leading-[1.1] font-bold tracking-[-0.035em]">
              Hear yourself the way others do. Wear headphones.
            </p>
          </Card>
          <Card className="bg-ink/5 md:col-span-2" delay={0.12}>
            <p className="label text-ink/60">Appearance</p>
            <p className="mt-6 text-[22px] leading-[1.1] font-bold tracking-[-0.035em]">
              Light or dark. Solid, Mica or Acrylic.
            </p>
          </Card>
        </div>
      </div>
    </section>
  );
}
