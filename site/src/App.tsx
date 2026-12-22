import { ReactLenis } from 'lenis/react';
import { domAnimation, LazyMotion, useReducedMotion } from 'motion/react';
import { ThemeContext, useTheme } from './lib/theme';
import { useMicLevel } from './lib/useMicLevel';
import { Apps } from './components/Apps';
import { Chain } from './components/Chain';
import { Download } from './components/Download';
import { Features } from './components/Features';
import { Footer } from './components/Footer';
import { Hero } from './components/Hero';
import { Nav } from './components/Nav';
import { Release } from './components/Release';
import { ScrollProgress } from './components/ScrollProgress';
import { Specs } from './components/Specs';
import { Tour } from './components/Tour';

export default function App() {
  const reduce = useReducedMotion();
  const mic = useMicLevel();
  const theme = useTheme();

  const page = (
    // `strict` turns any full-size `motion.*` component into an error, keeping the bundle small.
    <ThemeContext value={theme}>
    <LazyMotion features={domAnimation} strict>
      <a
        href="#app"
        className="sr-only focus:not-sr-only focus:fixed focus:top-3 focus:left-3 focus:z-[60] focus:rounded-lg focus:bg-ink focus:px-4 focus:py-2 focus:text-paper"
      >
        Skip to content
      </a>
      <ScrollProgress />
      <Nav />
      <main>
        <Hero mic={mic} />
        <Tour />
        <Release />
        <Chain />
        <Apps />
        <Features />
        <Specs />
        <Download />
      </main>
      <Footer />
    </LazyMotion>
    </ThemeContext>
  );

  // Smooth scrolling is a flourish; people who ask for less motion get the native scroll.
  if (reduce) return page;
  return (
    // Anchor clicks go through Nav's scrollTo (eased, one handler); touch keeps native momentum.
    <ReactLenis root options={{ lerp: 0.1, wheelMultiplier: 0.9, touchMultiplier: 1, smoothWheel: true }}>
      {page}
    </ReactLenis>
  );
}
