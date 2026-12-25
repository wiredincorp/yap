import { m } from 'motion/react';

const EASE = [0.16, 1, 0.3, 1] as const;

const POINTS = [
  { value: 'Once', label: 'No more doubles', note: 'yap leaves its own copy out where an app already plays' },
  { value: '1 strip', label: 'For each app', note: 'Discord, Steam and others come with their helpers' },
  { value: '24 MB', label: 'For played sounds', note: 'The most they keep, and they let go of it after three minutes' },
];

/** What the newest version changed: three facts and the rest, with the short film about the app. */
export function Release() {
  return (
    <section id="new" className="bg-paper px-5 py-24 md:px-10 md:py-40">
      <div className="mx-auto max-w-[1400px]">
        <p className="label text-ink/60">02 · New in 1.9</p>
        <h2 className="display mt-5 text-[16vw] md:text-[7vw] lg:text-[6.5rem]">
          Hear it
          <br />
          <span className="text-ink/50">once.</span>
        </h2>

        <m.video
          src="/yap-1.6.mp4"
          poster="/yap-1.6.jpg"
          width={1920}
          height={1080}
          controls
          playsInline
          preload="none"
          aria-label="A 50-second tour of the new yap app, set to music. Captions are in the picture."
          initial={{ opacity: 0, y: 40 }}
          whileInView={{ opacity: 1, y: 0 }}
          viewport={{ once: true, amount: 0.2 }}
          transition={{ duration: 0.9, ease: EASE }}
          className="mt-14 aspect-video h-auto w-full rounded-2xl bg-night md:mt-20 md:rounded-3xl"
        />

        <dl className="mt-3 grid gap-3 md:grid-cols-3">
          {POINTS.map((p) => (
            <div key={p.label} className="flex flex-col rounded-2xl bg-ink/5 p-6 md:p-8">
              <dt className="order-2 mt-6 text-[20px] leading-tight font-bold tracking-[-0.03em]">{p.label}</dt>
              <dd className="order-1 text-[44px] leading-none font-bold tracking-[-0.05em] md:text-[60px]">{p.value}</dd>
              <dd className="order-3 mt-2 text-[15px] leading-snug text-ink/70">{p.note}</dd>
            </div>
          ))}
        </dl>

        <p className="mt-10 max-w-2xl text-[17px] leading-snug text-ink/70 md:text-[20px]">
          The mixer is calmer and lines up, you can turn off the pages you don't use, and yap warns you when a shared
          screen would play an app twice. Themes come from{' '}
          <a href="https://open-vsx.org" className="underline">
            Open VSX
          </a>
          , and sounds from links use the free{' '}
          <a href="https://github.com/yt-dlp/yt-dlp" className="underline">
            yt-dlp
          </a>{' '}
          add-on, so only take sounds you have the right to use. The
          film is from 1.6, when yap got its new app. yap is still an alpha, so expect rough edges and changes between
          builds.
        </p>
      </div>
    </section>
  );
}
