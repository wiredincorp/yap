import { m, useScroll, useSpring } from 'motion/react';

/** A hairline along the top edge that fills as you read, like a tape counter. */
export function ScrollProgress() {
  const { scrollYProgress } = useScroll();
  const scaleX = useSpring(scrollYProgress, { stiffness: 220, damping: 40, mass: 0.4 });
  return (
    <m.div
      aria-hidden="true"
      className="pointer-events-none fixed inset-x-0 top-0 z-[60] h-[2px] origin-left bg-volt-deep dark:bg-volt"
      style={{ scaleX }}
    />
  );
}
