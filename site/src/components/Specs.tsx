import { m } from 'motion/react';
import { SPECS } from '../lib/content';
import { useRelease } from '../lib/release';

export function Specs() {
  const { version } = useRelease();
  return (
    <section id="specs" className="border-t border-ink/10 bg-paper px-5 py-24 md:px-10 md:py-40">
      <div className="mx-auto grid max-w-[1400px] gap-12 md:grid-cols-[1fr_2fr]">
        <div>
          <p className="label text-ink/60">05 — Specs</p>
          <h2 className="display mt-5 text-[16vw] md:text-[5vw] lg:text-[5rem]">
            The
            <br />
            sheet.
          </h2>
        </div>
        <dl>
          {SPECS.map(([k, v], i) => (
            <m.div
              key={k}
              initial={{ opacity: 0 }}
              whileInView={{ opacity: 1 }}
              viewport={{ once: true, amount: 1 }}
              transition={{ duration: 0.6, delay: (i % 4) * 0.05 }}
              className="grid grid-cols-[minmax(0,2fr)_minmax(0,3fr)] gap-4 border-t border-ink/10 py-4 last:border-b md:grid-cols-[1fr_2fr]"
            >
              <dt className="label pt-1 text-ink/60">{k}</dt>
              <dd className="text-[15px] leading-snug font-medium md:text-[17px]">{k === 'Version' ? version : v}</dd>
            </m.div>
          ))}
        </dl>
      </div>
    </section>
  );
}
