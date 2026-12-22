import { StrictMode, useEffect } from 'react';
import { createRoot } from 'react-dom/client';
import { Footer } from './components/Footer';
import { SiteHeader } from './components/SiteHeader';
import { ThemeContext, useTheme } from './lib/theme';

function trackGuideSection() {
  const sections = Array.from(document.querySelectorAll<HTMLAnchorElement>('.docs-toc a[href^="#"]')).flatMap((link) => {
    const id = link.getAttribute('href')?.slice(1);
    const heading = id && document.getElementById(id);
    return heading ? [{ link, heading }] : [];
  });

  let frame: number | undefined;
  let current: HTMLAnchorElement | undefined;

  function update() {
    frame = undefined;
    const readingLine = Math.max(120, window.innerHeight / 4);
    let next: HTMLAnchorElement | undefined;
    for (const { link, heading } of sections) {
      if (heading.getBoundingClientRect().top > readingLine) break;
      next = link;
    }
    const remaining = document.documentElement.scrollHeight - window.scrollY - window.innerHeight;
    if (remaining <= 16) next = sections.at(-1)?.link;
    if (current === next) return;

    current?.removeAttribute('aria-current');
    next?.setAttribute('aria-current', 'location');
    current = next;
  }

  function queueUpdate() {
    frame ??= requestAnimationFrame(update);
  }

  queueUpdate();
  window.addEventListener('scroll', queueUpdate, { passive: true });
  window.addEventListener('resize', queueUpdate);
  return () => {
    if (frame !== undefined) cancelAnimationFrame(frame);
    window.removeEventListener('scroll', queueUpdate);
    window.removeEventListener('resize', queueUpdate);
    current?.removeAttribute('aria-current');
  };
}

function DocsHeader() {
  const theme = useTheme();
  useEffect(trackGuideSection, []);

  return (
    <ThemeContext value={theme}>
      <SiteHeader />
    </ThemeContext>
  );
}

const header = document.getElementById('docs-header');
const footer = document.getElementById('docs-footer');
if (!header || !footer) throw new Error('Missing documentation layout');

createRoot(header).render(
  <StrictMode>
    <DocsHeader />
  </StrictMode>,
);
createRoot(footer).render(<Footer />);
