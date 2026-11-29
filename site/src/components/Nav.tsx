import { useLenis } from 'lenis/react';
import { m, useMotionValueEvent, useScroll } from 'motion/react';
import { useCallback, useLayoutEffect, useRef, useState } from 'react';
import { externalProps, useDownload } from '../lib/platform';
import { AppIcon } from './Glyph';
import { DownloadIcon, GitHubIcon } from './Icons';
import { ThemeToggle } from './ThemeToggle';

const LINKS = [
  { href: '#app', label: 'App' },
  { href: '#chain', label: 'Chain' },
  { href: '#apps', label: 'Apps' },
  { href: '#specs', label: 'Specs' },
];

export function useScrollTo() {
  const lenis = useLenis();
  return (href: string) => (e: React.MouseEvent) => {
    if (!href.startsWith('#')) return;
    e.preventDefault();
    const target = document.querySelector<HTMLElement>(href);
    if (!target) return;
    // Expo ease-out: a quick start that settles gently on the section.
    if (lenis) lenis.scrollTo(target, { duration: 1.6, easing: (t) => (t === 1 ? 1 : 1 - 2 ** (-10 * t)) });
    else target.scrollIntoView();
    history.replaceState(null, '', href);
  };
}

export function Nav() {
  const DOWNLOAD = useDownload();
  const { scrollY } = useScroll();
  const [hidden, setHidden] = useState(false);
  const scrollTo = useScrollTo();

  const [active, setActive] = useState(-1);
  const linkRefs = useRef<(HTMLLIElement | null)[]>([]);
  const [pill, setPill] = useState<{ x: number; w: number } | null>(null);

  // The section under a line 40% down the screen is the one you're reading.
  const findActive = useCallback(() => {
    const probe = window.innerHeight * 0.4;
    let found = -1;
    LINKS.forEach((l, i) => {
      const r = document.querySelector(l.href)?.getBoundingClientRect();
      if (r && r.top <= probe && r.bottom > probe) found = i;
    });
    setActive(found);
  }, []);

  // Apple-style: tuck away while reading down, return the moment you scroll up.
  useMotionValueEvent(scrollY, 'change', (y) => {
    const prev = scrollY.getPrevious() ?? 0;
    setHidden(y > 240 && y > prev);
    findActive();
  });

  // Slide the highlight under the active link; re-measure when the layout changes.
  useLayoutEffect(() => {
    const measure = () => {
      const el = active >= 0 ? linkRefs.current[active] : null;
      setPill(el ? { x: el.offsetLeft, w: el.offsetWidth } : null);
    };
    measure();
    window.addEventListener('resize', measure);
    return () => window.removeEventListener('resize', measure);
  }, [active]);

  return (
    <m.header
      className="fixed inset-x-0 top-0 z-50 px-3 pt-[max(0.75rem,env(safe-area-inset-top))] md:px-6"
      animate={{ y: hidden ? '-120%' : '0%' }}
      transition={{ duration: 0.5, ease: [0.16, 1, 0.3, 1] }}
    >
      <nav
        aria-label="Main"
        className="relative mx-auto flex h-12 max-w-[1400px] items-center justify-between rounded-full border border-ink/10 bg-paper pr-1.5 pl-3.5 shadow-[0_6px_24px_-12px_rgba(0,0,0,0.25)]"
      >
        <a href="#top" onClick={scrollTo('#top')} className="flex items-center gap-2.5" aria-label="yap, back to top">
          <AppIcon className="size-8" />
          <span className="text-[21px] leading-none font-bold tracking-[-0.045em]">yap</span>
        </a>
        {/* Centred on the bar itself, not between the logo and the buttons. */}
        <ul className="absolute top-1/2 left-1/2 hidden -translate-x-1/2 -translate-y-1/2 items-center gap-1 md:flex">
          <m.li
            aria-hidden="true"
            className="absolute top-0 left-0 h-8 rounded-full bg-volt"
            initial={false}
            animate={pill ? { x: pill.x, width: pill.w, opacity: 1 } : { opacity: 0 }}
            transition={{ type: 'spring', stiffness: 520, damping: 42 }}
          />
          {LINKS.map((l, i) => (
            <li
              key={l.href}
              ref={(el) => {
                linkRefs.current[i] = el;
              }}
              className="relative"
            >
              <a
                href={l.href}
                onClick={scrollTo(l.href)}
                aria-current={active === i ? 'location' : undefined}
                className={`label flex h-8 items-center px-3.5 transition-colors duration-300 ${
                  active === i ? 'text-night' : 'text-ink/70 hover:text-ink'
                }`}
              >
                {l.label}
              </a>
            </li>
          ))}
        </ul>
        <div className="flex items-center gap-1.5">
          <ThemeToggle />
          <a
            href={DOWNLOAD.href}
            {...externalProps(DOWNLOAD)}
            className="flex h-9 items-center gap-2 rounded-full bg-ink px-4 text-[13px] font-semibold text-paper transition-transform active:scale-95 dark:bg-volt dark:text-night"
          >
            {DOWNLOAD.supported ? 'Download' : 'GitHub'}
            {DOWNLOAD.supported ? <DownloadIcon className="size-4" /> : <GitHubIcon className="size-4" />}
          </a>
        </div>
      </nav>
    </m.header>
  );
}
