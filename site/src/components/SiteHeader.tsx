import type { MouseEventHandler, ReactNode } from 'react';
import { externalProps, useDownload } from '../lib/platform';
import { AppIcon } from './Glyph';
import { DownloadIcon, GitHubIcon } from './Icons';
import { ThemeToggle } from './ThemeToggle';

export const SECTIONS = [
  { href: '#app', label: 'App' },
  { href: '#new', label: 'New' },
  { href: '#chain', label: 'Chain' },
  { href: '#apps', label: 'Apps' },
  { href: '#specs', label: 'Specs' },
];

type HeaderProps = {
  children?: ReactNode;
  hidden?: boolean;
  onHome?: MouseEventHandler<HTMLAnchorElement>;
};

export function SiteHeader({ children, hidden, onHome }: HeaderProps) {
  const download = useDownload();
  const label = download.supported ? 'Download yap for Windows x64' : 'View yap on GitHub';

  return (
    <header
      className={`fixed inset-x-0 top-0 z-50 px-3 pt-[max(0.75rem,env(safe-area-inset-top))] transition-transform duration-500 ease-out-expo motion-reduce:transition-none focus-within:translate-y-0 md:px-6 ${hidden ? '-translate-y-[120%]' : ''}`}
    >
      <nav
        aria-label="Main"
        className="relative mx-auto flex h-12 max-w-[1400px] items-center justify-between rounded-xl bg-paper/90 pr-1.5 pl-2 shadow-[0_4px_20px_rgba(0,0,0,0.10)] backdrop-blur-xl dark:bg-[#202021]/90"
      >
        <a
          href={onHome ? '#top' : '/'}
          onClick={onHome}
          aria-label={onHome ? 'yap, back to top' : 'yap home'}
          className="flex items-center gap-2 text-xl font-bold tracking-tight"
        >
          <AppIcon className="size-8 shrink-0" />
          <span className="hidden min-[360px]:inline">yap</span>
        </a>
        <ul className="absolute top-1/2 left-1/2 hidden -translate-x-1/2 -translate-y-1/2 items-center gap-0.5 text-[13px] font-semibold md:flex lg:gap-1">
          {children ?? SECTIONS.map(({ href, label: text }) => (
            <li key={href}>
              <a href={`/${href}`} className="label flex h-8 items-center px-2 text-ink/70 transition-colors hover:text-ink lg:px-3.5">
                {text}
              </a>
            </li>
          ))}
        </ul>
        <div className="flex items-center gap-1.5">
          <a
            href="/docs/"
            aria-current={onHome ? undefined : 'page'}
            className="flex h-9 items-center rounded-lg px-2.5 text-[13px] font-semibold text-ink/75 transition-colors hover:text-ink aria-[current=page]:bg-volt aria-[current=page]:text-night"
          >
            Docs
          </a>
          <ThemeToggle />
          <a
            href={download.href}
            {...externalProps(download)}
            aria-label={label}
            title={label}
            className="grid size-9 shrink-0 place-items-center rounded-lg bg-ink text-paper transition-transform active:scale-95 dark:bg-volt dark:text-night"
          >
            {download.supported ? <DownloadIcon className="size-[18px]" /> : <GitHubIcon className="size-[18px]" />}
          </a>
        </div>
      </nav>
    </header>
  );
}
