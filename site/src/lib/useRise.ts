import { useScroll, useTransform } from 'motion/react';
import { useRef } from 'react';

/**
 * Apple-style section entrance: the section arrives as a slightly smaller card and grows to full
 * width as its top reaches the top of the screen. Transform only, so it stays on the compositor.
 */
export function useRise<T extends HTMLElement>() {
  const ref = useRef<T>(null);
  const { scrollYProgress } = useScroll({ target: ref, offset: ['start end', 'start start'] });
  const scale = useTransform(scrollYProgress, [0, 1], [0.92, 1]);
  const y = useTransform(scrollYProgress, [0, 1], [60, 0]);
  return { ref, style: { scale, y, transformOrigin: '50% 0%' } };
}
