import { useCallback, useEffect, useRef, useState } from 'react';

export type MicState = 'idle' | 'starting' | 'live' | 'denied' | 'unsupported';

export type Mic = {
  /** 0..1, written every frame while live. Read it in your own frame loop, never in render. */
  levelRef: React.RefObject<number>;
  state: MicState;
  toggle: () => void;
};

/** Reads the visitor's microphone level locally. Nothing leaves the browser. */
export function useMicLevel(): Mic {
  const levelRef = useRef(0);
  const [state, setState] = useState<MicState>('idle');
  const cleanup = useRef<() => void>(() => {});

  const stop = useCallback(() => {
    cleanup.current();
    cleanup.current = () => {};
    levelRef.current = 0;
    setState('idle');
  }, []);

  const start = useCallback(async () => {
    if (!navigator.mediaDevices?.getUserMedia) {
      setState('unsupported');
      return;
    }
    setState('starting');
    try {
      const stream = await navigator.mediaDevices.getUserMedia({
        audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false },
      });
      const ctx = new AudioContext();
      const analyser = ctx.createAnalyser();
      analyser.fftSize = 1024;
      ctx.createMediaStreamSource(stream).connect(analyser);
      const buf = new Float32Array(analyser.fftSize);
      let raf = 0;
      let level = 0;

      const tick = () => {
        analyser.getFloatTimeDomainData(buf);
        let sum = 0;
        for (let i = 0; i < buf.length; i++) sum += buf[i] * buf[i];
        const db = 20 * Math.log10(Math.sqrt(sum / buf.length) + 1e-7);
        const target = Math.min(1, Math.max(0, (db + 60) / 54));
        // Same ballistics as yap's meters: instant attack, steady release.
        level = target > level ? target : level + (target - level) * 0.07;
        levelRef.current = level;
        raf = requestAnimationFrame(tick);
      };
      tick();

      cleanup.current = () => {
        cancelAnimationFrame(raf);
        for (const track of stream.getTracks()) track.stop();
        void ctx.close();
      };
      setState('live');
    } catch {
      setState('denied');
    }
  }, []);

  useEffect(() => () => cleanup.current(), []);

  const toggle = useCallback(() => {
    if (state === 'live') stop();
    else if (state !== 'starting') void start();
  }, [state, start, stop]);

  return { levelRef, state, toggle };
}
