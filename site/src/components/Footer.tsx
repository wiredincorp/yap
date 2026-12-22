import { WIREDIN_URL } from '../lib/content';
import { AppIcon } from './Glyph';

export function Footer() {
  return (
    <footer className="bg-night px-5 pt-16 pb-[max(2rem,env(safe-area-inset-bottom))] text-day md:px-10">
      <div className="mx-auto max-w-[1400px]">
        <div className="flex flex-col gap-10 border-t border-day/15 pt-10 md:flex-row md:items-end md:justify-between">
          <div className="flex items-center gap-3">
            <AppIcon className="size-10" />
            <div>
              <p className="text-[17px] font-bold tracking-[-0.04em]">yap</p>
              <p className="label mt-1 text-day/65">Your microphone. Your chain.</p>
            </div>
          </div>
          <div className="flex flex-col gap-2 md:items-end">
            <a href="/docs/" className="label w-fit text-volt underline underline-offset-4">Documentation</a>
            <p className="label text-day/65">MIT OR Apache-2.0 · Plugins are never redistributed</p>
            <p className="label text-day/70">
              A{' '}
              <a href={WIREDIN_URL} className="text-volt underline underline-offset-4">
                wired-in
              </a>{' '}
              project · {new Date().getFullYear()}
            </p>
          </div>
        </div>
      </div>
    </footer>
  );
}
