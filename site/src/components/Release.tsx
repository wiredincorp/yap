import { m } from 'motion/react';

const EASE = [0.16, 1, 0.3, 1] as const;

const POINTS = [
  { value: '0.1 s', label: 'Tries again sooner', note: 'After an audio hiccup, down from 2 s' },
  { value: '±2 oct', label: 'New pitch effect', note: 'Make your voice higher or lower' },
  { value: '330 px', label: 'Fits small windows', note: 'With compact lists and one page menu' },
];

/** What the newest version changed: three facts and the rest, with the short film about the app. */
export function Release() {
  return (
    <section id="new" className="bg-paper px-5 py-24 md:px-10 md:py-40">
      <div className="mx-auto max-w-[1400px]">
        <p className="label text-ink/60">02 · New in 1.7</p>
        <h2 className="display mt-5 text-[16vw] md:text-[7vw] lg:text-[6.5rem]">
          Fewer
          <br />
          <span className="text-ink/50">dropouts.</span>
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
          A stuck plugin or driver no longer stops yap. It gets a virtual cable and sets it up for you, asks before
          using a new mic, and shows every app that plays sound in the mixer. The film is from 1.6, when yap got its new
          app. yap is still an alpha, so expect rough edges and changes between builds.
        </p>
      </div>
    </section>
  );
}
