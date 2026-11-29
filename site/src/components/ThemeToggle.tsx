import { AnimatePresence, m } from 'motion/react';
import { useThemeContext } from '../lib/theme';

// A tactile two-position switch, like a hardware toggle: the knob springs across and its icon
// spins from sun to moon. The page itself changes through the View Transition in lib/theme.ts.

function Sun() {
  return (
    <svg viewBox="0 0 24 24" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round" aria-hidden="true">
      <circle cx="12" cy="12" r="4.2" fill="currentColor" stroke="none" />
      <path d="M12 2.5v2.2M12 19.3v2.2M2.5 12h2.2M19.3 12h2.2M5.3 5.3l1.5 1.5M17.2 17.2l1.5 1.5M5.3 18.7l1.5-1.5M17.2 6.8l1.5-1.5" />
    </svg>
  );
}

function Moon() {
  return (
    <svg viewBox="0 0 24 24" className="size-3.5" fill="currentColor" aria-hidden="true">
      <path d="M20.5 14.6A8.5 8.5 0 0 1 9.4 3.5a8.5 8.5 0 1 0 11.1 11.1Z" />
    </svg>
  );
}

export function ThemeToggle() {
  const { theme, toggle } = useThemeContext();
  const dark = theme === 'dark';

  return (
    <button
      type="button"
      role="switch"
      aria-checked={dark}
      aria-label="Dark theme"
      onClick={(e) => {
        const r = e.currentTarget.getBoundingClientRect();
        toggle({ x: r.left + r.width / 2, y: r.top + r.height / 2 });
      }}
      className="relative flex h-9 w-[68px] shrink-0 items-center rounded-full bg-ink/[0.08] px-1 transition-colors dark:bg-volt"
    >
      <span className="label pointer-events-none absolute left-2.5 text-[9px] text-ink/45 dark:text-night/70" aria-hidden="true">
        {dark ? 'DK' : ''}
      </span>
      <span className="label pointer-events-none absolute right-2.5 text-[9px] text-ink/45 dark:text-night/70" aria-hidden="true">
        {dark ? '' : 'LT'}
      </span>
      <m.span
        className="relative flex size-7 items-center justify-center overflow-hidden rounded-full bg-ink text-paper dark:bg-night"
        animate={{ x: dark ? 32 : 0 }}
        transition={{ type: 'spring', stiffness: 520, damping: 30 }}
      >
        <AnimatePresence mode="popLayout" initial={false}>
          <m.span
            key={theme}
            initial={{ rotate: -120, scale: 0.4, opacity: 0 }}
            animate={{ rotate: 0, scale: 1, opacity: 1 }}
            exit={{ rotate: 120, scale: 0.4, opacity: 0 }}
            transition={{ duration: 0.45, ease: [0.16, 1, 0.3, 1] }}
            className={`flex ${dark ? 'text-volt' : ''}`}
          >
            {dark ? <Moon /> : <Sun />}
          </m.span>
        </AnimatePresence>
      </m.span>
    </button>
  );
}
