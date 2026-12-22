import { useThemeContext } from '../lib/theme';

function Sun() {
  return (
    <svg viewBox="0 0 24 24" className="size-[18px]" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round" aria-hidden="true">
      <circle cx="12" cy="12" r="4.2" fill="currentColor" stroke="none" />
      <path d="M12 2.5v2.2M12 19.3v2.2M2.5 12h2.2M19.3 12h2.2M5.3 5.3l1.5 1.5M17.2 17.2l1.5 1.5M5.3 18.7l1.5-1.5M17.2 6.8l1.5-1.5" />
    </svg>
  );
}

function Moon() {
  return (
    <svg viewBox="0 0 24 24" className="size-[18px]" fill="currentColor" aria-hidden="true">
      <path d="M20.5 14.6A8.5 8.5 0 0 1 9.4 3.5a8.5 8.5 0 1 0 11.1 11.1Z" />
    </svg>
  );
}

export function ThemeToggle() {
  const { theme, toggle } = useThemeContext();
  const label = theme === 'dark' ? 'Switch to light theme' : 'Switch to dark theme';
  const icon = 'pointer-events-none absolute inset-0 grid place-items-center transition-[opacity,rotate,scale] duration-300 ease-out-expo motion-reduce:transition-none';

  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      onClick={(e) => {
        const r = e.currentTarget.getBoundingClientRect();
        toggle({ x: r.left + r.width / 2, y: r.top + r.height / 2 });
      }}
      className="relative size-9 shrink-0 rounded-lg bg-[#e6e6df] text-ink transition-[background-color,scale] hover:bg-[#dadad2] active:scale-90 motion-reduce:transition-none dark:bg-volt dark:text-night dark:hover:bg-volt/85"
    >
      <span aria-hidden="true" className={`${icon} dark:scale-50 dark:rotate-90 dark:opacity-0`}>
        <Sun />
      </span>
      <span aria-hidden="true" className={`${icon} scale-50 -rotate-90 opacity-0 dark:scale-100 dark:rotate-0 dark:opacity-100`}>
        <Moon />
      </span>
    </button>
  );
}
