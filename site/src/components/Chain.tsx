import { m } from 'motion/react';
import { useState } from 'react';
import { EFFECTS, type Effect } from '../lib/content';

const EASE = [0.16, 1, 0.3, 1] as const;

// Little response drawings, one per effect, in a 120×48 box.
const VIZ: Record<Effect['viz'], string> = {
  noise: 'M4 24 L 9 15 L 14 35 L 19 10 L 24 37 L 29 14 L 34 32 L 39 18 L 44 28 L 50 24 H 58 C 64 24, 66 9, 72 9 S 80 39, 86 39 S 94 24, 100 24 H 116',
  highpass: 'M4 44 C 22 44, 30 14, 46 12 S 80 10, 116 10',
  gate: 'M4 40 H 36 V 10 H 84 V 40 H 116',
  eq: 'M4 28 C 20 28, 26 32, 38 32 S 56 26, 66 14 S 84 30, 96 26 S 110 24, 116 24',
  comp: 'M4 44 L 62 16 L 116 8',
  gain: 'M4 34 H 116',
  pitch: 'M4 38 H 32 V 26 H 60 V 14 H 88 V 8 H 116',
  limit: 'M4 40 C 30 40, 50 12, 72 10 H 116',
};

function Viz({ kind, on }: { kind: Effect['viz']; on: boolean }) {
  return (
    <svg viewBox="0 0 120 48" preserveAspectRatio="xMinYMid meet" className="h-16 w-full" aria-hidden="true">
      <g stroke="currentColor" strokeOpacity="0.12" strokeWidth="1">
        <line x1="0" y1="24" x2="120" y2="24" />
        <line x1="40" y1="0" x2="40" y2="48" />
        <line x1="80" y1="0" x2="80" y2="48" />
      </g>
      {kind === 'limit' && <line x1="0" y1="10" x2="120" y2="10" stroke="#ff4d4d" strokeDasharray="2 3" />}
      {kind === 'gate' && <line x1="0" y1="24" x2="120" y2="24" stroke="#ff4d4d" strokeDasharray="2 3" />}
      <m.path
        d={VIZ[kind]}
        fill="none"
        strokeWidth="2.5"
        strokeLinecap="round"
        strokeLinejoin="round"
        initial={{ pathLength: 0 }}
        whileInView={{ pathLength: 1 }}
        viewport={{ once: true, amount: 0.6 }}
        transition={{ duration: 1.2, ease: EASE }}
        stroke={on ? '#7fc400' : 'currentColor'}
        strokeOpacity={on ? 1 : 0.25}
      />
    </svg>
  );
}

function Switch({ on, onToggle, label }: { on: boolean; onToggle: () => void; label: string }) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={on}
      aria-label={label}
      onClick={onToggle}
      className={`relative h-7 w-12 shrink-0 rounded-lg transition-colors duration-300 ${
        on ? 'bg-volt' : 'bg-[#d4d4ce] dark:bg-[#414142]'
      }`}
    >
      <m.span
        className={`absolute top-1/2 left-1 size-[18px] -translate-y-1/2 rounded-[5px] ${on ? 'bg-night' : 'bg-ink'}`}
        animate={{ x: on ? 20 : 0 }}
        transition={{ type: 'spring', stiffness: 600, damping: 32 }}
      />
    </button>
  );
}

function Module({ fx, i }: { fx: Effect; i: number }) {
  const [on, setOn] = useState(true);
  return (
    <m.li
      initial={{ opacity: 0, y: 40 }}
      whileInView={{ opacity: 1, y: 0 }}
      viewport={{ once: true, amount: 0.3 }}
      transition={{ duration: 0.9, ease: EASE, delay: (i % 3) * 0.08 }}
      className={`flex flex-col gap-5 rounded-2xl p-5 transition-colors duration-300 md:p-6 ${
        on ? 'bg-ink/5' : 'bg-ink/3'
      } ${i === 0 ? 'lg:col-span-2' : ''}`}
    >
      <div className="flex items-start justify-between gap-4">
        <div>
          <p className="label text-ink/60">{String(i + 1).padStart(2, '0')}</p>
          <h3 className="mt-3 text-[22px] leading-none font-bold tracking-[-0.035em]">{fx.name}</h3>
          <p className={`label mt-2 transition-colors ${on ? 'text-ink/60' : 'text-ink/30 line-through'}`}>
            {fx.value}
          </p>
        </div>
        <Switch on={on} onToggle={() => setOn((v) => !v)} label={`${fx.name} on`} />
      </div>
      <Viz kind={fx.viz} on={on} />
      <p className="text-[15px] leading-snug text-ink/60">{fx.body}</p>
    </m.li>
  );
}

export function Chain() {
  return (
    <section id="chain" className="relative bg-paper px-5 py-24 md:px-10 md:py-40">
      <div className="mx-auto max-w-[1400px]">
        <header className="grid gap-6 md:grid-cols-2 md:items-end">
          <div>
            <p className="label text-ink/60">03 · Effects</p>
            <h2 className="display mt-5 text-[16vw] md:text-[7vw] lg:text-[6.5rem]">
              Eight effects.
              <br />
              <span className="text-ink/50">In order.</span>
            </h2>
          </div>
          <p className="max-w-md text-[17px] leading-snug text-ink/60 md:justify-self-end md:text-[19px]">
            Changes apply as you make them. Drag to reorder, switch any of them off, or bypass the lot. Go on,
            flip a few.
          </p>
        </header>

        <ol className="mt-14 grid gap-3 sm:grid-cols-2 md:mt-20 lg:grid-cols-3">
          {EFFECTS.map((fx, i) => (
            <Module key={fx.name} fx={fx} i={i} />
          ))}
        </ol>

        <m.div
          initial={{ opacity: 0, y: 30 }}
          whileInView={{ opacity: 1, y: 0 }}
          viewport={{ once: true, amount: 0.4 }}
          transition={{ duration: 0.9, ease: EASE }}
          className="mt-3 flex flex-col gap-6 rounded-2xl bg-night p-6 text-day md:flex-row md:items-center md:justify-between md:p-10"
        >
          <div>
            <p className="label text-volt">+ VST3 / VST2</p>
            <p className="mt-4 text-[28px] leading-[1.05] font-bold tracking-[-0.04em] md:text-[40px]">
              And every plugin you own.
            </p>
          </div>
          <p className="max-w-md text-[15px] leading-snug text-day/75 md:text-[17px]">
            Plugins run in the same chain with their own interfaces, inside yap or in a separate window. Their
            state is saved with your presets.
          </p>
        </m.div>
      </div>
    </section>
  );
}
