import { useLenis } from 'lenis/react';
import { m, useMotionValueEvent, useScroll } from 'motion/react';
import { useCallback, useLayoutEffect, useRef, useState } from 'react';
import { SECTIONS, SiteHeader } from './SiteHeader';

function useScrollTo() {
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
    SECTIONS.forEach((l, i) => {
      const r = document.querySelector(l.href)?.getBoundingClientRect();
      if (r && r.top <= probe && r.bottom > probe) found = i;
    });
    setActive(found);
  }, []);

  useLayoutEffect(() => {
    if (!window.location.hash) return;
    // The homepage's sections mount in React, after the initial document navigation.
    document.getElementById(window.location.hash.slice(1))?.scrollIntoView();
    findActive();
  }, [findActive]);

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
    <SiteHeader hidden={hidden} onHome={scrollTo('#top')}>
      <m.li
        aria-hidden="true"
        className="absolute top-0 left-0 h-8 rounded-lg bg-volt"
        initial={false}
        animate={pill ? { x: pill.x, width: pill.w, opacity: 1 } : { opacity: 0 }}
        transition={{ type: 'spring', stiffness: 520, damping: 42 }}
      />
      {SECTIONS.map((l, i) => (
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
            className={`label flex h-8 items-center px-2 transition-colors duration-300 lg:px-3.5 ${
              active === i ? 'text-night' : 'text-ink/70 hover:text-ink'
            }`}
          >
            {l.label}
          </a>
        </li>
      ))}
    </SiteHeader>
  );
}
