import { m } from 'motion/react';
import { useRise } from '../lib/useRise';
import { ISSUES_URL, RUNTIMES } from '../lib/content';
import { externalProps, useDownload } from '../lib/platform';
import { stageOf, useRelease } from '../lib/release';
import { Glyph } from './Glyph';
import { HalftoneField } from './HalftoneField';
import { DownloadIcon, GitHubIcon } from './Icons';

const EASE = [0.16, 1, 0.3, 1] as const;

export function Download() {
  const rise = useRise<HTMLElement>();
  const DOWNLOAD = useDownload();
  const { version } = useRelease();
  const stage = stageOf(version);
  return (
    <m.section
      id="download"
      ref={rise.ref}
      style={rise.style}
      className="relative overflow-hidden rounded-t-[28px] bg-night text-day will-change-transform md:rounded-t-[48px]"
    >
      <HalftoneField variant="ink" cell={14} className="cta-field absolute inset-0 h-full w-full" />
      <div className="relative z-10 mx-auto flex min-h-[100svh] max-w-[1400px] flex-col items-center justify-center px-5 py-28 text-center md:px-10">
        <m.div
          initial={{ opacity: 0, scale: 0.7, rotate: -8 }}
          whileInView={{ opacity: 1, scale: 1, rotate: 0 }}
          viewport={{ once: true, amount: 0.6 }}
          transition={{ duration: 1.2, ease: EASE }}
          className="flex size-28 items-center justify-center rounded-[30px] bg-volt shadow-[0_0_80px_rgba(166,255,0,0.35)] md:size-36 md:rounded-[38px]"
        >
          <Glyph className="h-[58%] w-auto text-night" />
        </m.div>

        <h2 className="display mt-12 text-[19vw] md:text-[10vw]">
          Start
          <br />
          yapping.
        </h2>

        <a
          href={DOWNLOAD.href}
          {...externalProps(DOWNLOAD)}
          className="mt-12 flex h-14 max-w-full items-center gap-3 rounded-lg bg-volt px-6 text-[16px] font-bold text-night transition-transform hover:scale-[1.03] active:scale-[0.97] sm:px-8"
        >
          {DOWNLOAD.supported ? (
            <>
              Download yap {version}
              <DownloadIcon className="size-5" />
            </>
          ) : (
            <>
              View yap on GitHub
              <GitHubIcon className="size-5" />
            </>
          )}
        </a>
        <p className="label mt-5 text-day/65">
          {!DOWNLOAD.supported
            ? 'yap runs on Windows 11 x64 and Arm64 · open it on your PC to install'
            : DOWNLOAD.emulated
              ? 'Windows 11 Arm64 · x64 build, runs emulated · per-user install · no admin prompt'
              : 'Windows 11 x64 · per-user install · no admin prompt'}
        </p>
        <p className="label mt-2 text-day/65">
          {stage && `${stage} · expect rough edges · `}
          <a
            href={ISSUES_URL}
            target="_blank"
            rel="noopener noreferrer"
            className="text-volt underline underline-offset-4"
          >
            report a bug
          </a>
        </p>

        <div className="mt-16 w-full max-w-xl text-left">
          <p className="label text-day/60">You also need</p>
          <ul className="mt-3">
            {RUNTIMES.map((r) => (
              <li key={r.name} className="border-t border-day/15 last:border-b">
                <a
                  href={r.href}
                  target="_blank"
                  rel="noreferrer"
                  className="flex items-center justify-between gap-4 py-4 text-[15px] transition-colors hover:text-volt"
                >
                  {r.name}
                  <span aria-hidden="true">↗</span>
                </a>
              </li>
            ))}
          </ul>
          <p className="mt-5 text-[13px] leading-relaxed text-day/65">
            The installer isn’t code-signed yet, so SmartScreen may ask you to confirm. Upgrading keeps your
            settings and presets.
          </p>
        </div>
      </div>
    </m.section>
  );
}
