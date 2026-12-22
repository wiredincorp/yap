import { createContext, useCallback, useContext, useEffect, useState } from 'react';
import { flushSync } from 'react-dom';

export type Theme = 'light' | 'dark';

const KEY = 'yap-theme';
const THEME_COLOR: Record<Theme, string> = { light: '#f7f7f2', dark: '#0a0a0a' };

function current(): Theme {
  return document.documentElement.dataset.theme === 'dark' ? 'dark' : 'light';
}

function apply(theme: Theme) {
  document.documentElement.dataset.theme = theme;
  document.querySelector('meta[name="theme-color"]')?.setAttribute('content', THEME_COLOR[theme]);
}

export type ThemeApi = {
  theme: Theme;
  /** Switch themes, revealing the new one as a circle growing from (x, y). */
  toggle: (origin?: { x: number; y: number }) => void;
};

export const ThemeContext = createContext<ThemeApi>({ theme: 'light', toggle: () => {} });
export const useThemeContext = () => useContext(ThemeContext);

export function useTheme(): ThemeApi {
  // index.html sets data-theme before first paint, so this is already right.
  const [theme, setTheme] = useState<Theme>(current);

  // Follow the system setting until the visitor picks a theme themselves.
  useEffect(() => {
    const media = window.matchMedia('(prefers-color-scheme: dark)');
    const onChange = (e: MediaQueryListEvent) => {
      if (document.documentElement.dataset.themeSource === 'user') return;
      const next = e.matches ? 'dark' : 'light';
      apply(next);
      setTheme(next);
    };
    media.addEventListener('change', onChange);
    return () => media.removeEventListener('change', onChange);
  }, []);

  const toggle = useCallback((origin?: { x: number; y: number }) => {
    const next: Theme = current() === 'dark' ? 'light' : 'dark';
    document.documentElement.dataset.themeSource = 'user';
    try {
      localStorage.setItem(KEY, next);
    } catch {
      // Private mode: the choice just won't persist.
    }
    const swap = () => {
      apply(next);
      // Commit synchronously so the shader repaints before the browser snapshots the new state.
      flushSync(() => setTheme(next));
    };

    const reduce = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    if (!document.startViewTransition || reduce) {
      swap();
      return;
    }

    const x = origin?.x ?? window.innerWidth - 40;
    const y = origin?.y ?? 40;
    const radius = Math.hypot(Math.max(x, window.innerWidth - x), Math.max(y, window.innerHeight - y));
    const transition = document.startViewTransition(swap);
    transition.ready
      .then(() => {
        document.documentElement.animate(
          { clipPath: [`circle(0px at ${x}px ${y}px)`, `circle(${radius}px at ${x}px ${y}px)`] },
          { duration: 750, easing: 'cubic-bezier(0.65, 0, 0.35, 1)', pseudoElement: '::view-transition-new(root)' },
        );
      })
      .catch(() => {});
  }, []);

  return { theme, toggle };
}
