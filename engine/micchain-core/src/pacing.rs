//! Decides how much delay the path between two audio devices needs, and which
//! resampling ratio holds it there. Pure arithmetic: no allocation, no clock.
//!
//! Every time the output device takes audio, the render side reports:
//!
//! * the **delay** from a sample being captured to it being played, from both
//!   devices' own timestamps, which changes smoothly; and
//! * the **spare** audio that was queued beyond what the device took, as it
//!   would have been had the last capture packet been about to arrive. Two
//!   clocks drift through every alignment, so the lucky ones do not last.
//!
//! `delay - spare` is the smallest delay that would still have had audio ready
//! at that moment. It does not depend on how much is queued now, so its recent
//! maximum, plus a margin, is the lowest delay this pair of devices has shown
//! it can sustain. The path starts with a generous queue and settles there. A
//! worse moment raises it at once; a long quiet stretch lets it fall again.

/// Fastest correction. 0.2% is 3.5 cents, too little to hear as a pitch
/// change. It is only used on the way to a new delay, for seconds at a time.
const MAX_CORRECTION: f64 = 0.002;

/// How fast the delay is moved on purpose. The loop is told about the move, so
/// it has nothing to correct and cannot overshoot into an underrun. What is
/// left of `MAX_CORRECTION` follows the clocks.
const SLIDE: f64 = 0.0015;

/// How hard a delay error (in seconds) pulls on the ratio, per second.
const PROPORTIONAL: f64 = 0.3;

/// Integral gain for a critically damped loop. It learns the clock difference.
const INTEGRAL: f64 = PROPORTIONAL * PROPORTIONAL / 4.0;

/// Smoothing of the measured delay, in seconds.
const SMOOTHING: f64 = 1.0;

/// How long to watch before lowering the delay, in seconds.
const LEARNING: f64 = 10.0;

/// The worst moment is remembered for `BUCKETS` buckets of `BUCKET` seconds.
const BUCKETS: usize = 8;
const BUCKET: f64 = 30.0;

pub struct Pacing {
    rate: f64,
    /// Kept on top of the worst requirement seen, in frames.
    margin: f64,
    /// Most delay allowed beyond what playback started with, in frames.
    headroom: f64,
    /// Most a start can queue beyond what is needed, in frames. Anything more
    /// at the first measurement piled up while the output stalled.
    start_allowance: f64,
    /// `false` without timestamps. How much is queued then says nothing about
    /// where in the capture cycle the output reads, so the delay chosen at the
    /// start is kept.
    learns: bool,
    delay: Option<f64>,
    started_with: f64,
    target: f64,
    /// `target` with the smoothing of the measurement applied, so that the two
    /// stay comparable while the target moves.
    smoothed_target: f64,
    integral: f64,
    watched: f64,
    needs: [f64; BUCKETS],
    bucket_age: f64,
}

impl Pacing {
    pub fn new(rate: u32, margin: f64, headroom: f64, start_allowance: f64) -> Self {
        Self {
            rate: f64::from(rate),
            margin,
            headroom,
            start_allowance,
            learns: true,
            delay: None,
            started_with: 0.0,
            target: 0.0,
            smoothed_target: 0.0,
            integral: 0.0,
            watched: 0.0,
            needs: [f64::MIN; BUCKETS],
            bucket_age: 0.0,
        }
    }

    /// Playback is about to start again with a freshly filled queue. What was
    /// learned about the devices is kept.
    pub fn restart(&mut self) {
        self.delay = None;
        self.watched = 0.0;
    }

    /// Holds the starting delay from now on, for a device without timestamps.
    pub fn hold(&mut self) {
        if self.learns {
            self.learns = false;
            self.restart();
        }
    }

    /// The smoothed delay in frames, once there is one.
    pub fn delay(&self) -> Option<f64> {
        self.delay
    }

    /// Frames by which `delay` is above what the path aims for.
    pub fn excess(&self, delay: f64) -> f64 {
        self.delay.map_or(0.0, |_| delay - self.target)
    }

    /// The queue was just shortened by `frames`.
    pub fn trimmed(&mut self, frames: f64) {
        if let Some(delay) = &mut self.delay {
            *delay = (*delay - frames).max(self.smoothed_target);
        }
    }

    /// Takes one measurement, `elapsed` frames after the previous one, and
    /// returns the resampling ratio to use. `spare` is negative by the number
    /// of frames that were missing.
    pub fn observe(&mut self, delay: f64, spare: f64, elapsed: f64) -> f64 {
        let seconds = elapsed / self.rate;
        let weight = (seconds / SMOOTHING).min(1.0);
        let smoothed = match self.delay {
            Some(current) => current + (delay - current) * weight,
            None => {
                // A backlog that piled up before the first measurement is
                // skipped, rather than kept as the target for minutes.
                let start = if self.learns {
                    delay.min(delay - spare + self.margin + self.start_allowance)
                } else {
                    delay
                };
                self.started_with = start;
                self.target = start;
                self.smoothed_target = start;
                delay
            }
        };
        self.delay = Some(smoothed);
        self.watched += seconds;
        let mut slide = 0.0;

        if self.learns {
            self.bucket_age += seconds;
            if self.bucket_age >= BUCKET {
                self.bucket_age = 0.0;
                self.needs.rotate_right(1);
                self.needs[0] = f64::MIN;
            }
            // Where the delay is now, rather than a second ago.
            let current = smoothed + self.target - self.smoothed_target;
            self.needs[0] = self.needs[0].max(current - spare);
            let need = self.needs.iter().copied().fold(f64::MIN, f64::max);
            let wanted = (need + self.margin).min(self.started_with + self.headroom);
            // Raise it straight away, but watch for a while before lowering it.
            if wanted > self.target || self.watched >= LEARNING {
                let step = SLIDE * elapsed;
                slide = (wanted - self.target).clamp(-step, step);
                self.target += slide;
            }
        }
        self.smoothed_target += (self.target - self.smoothed_target) * weight;

        let error = (smoothed - self.smoothed_target) / self.rate;
        let correction = PROPORTIONAL * error + self.integral - slide / elapsed.max(1.0);
        // Hold the integral while saturated, so a long slide does not overshoot.
        if correction.abs() < MAX_CORRECTION {
            self.integral =
                (self.integral + INTEGRAL * error * seconds).clamp(-MAX_CORRECTION, MAX_CORRECTION);
        }
        1.0 + correction.clamp(-MAX_CORRECTION, MAX_CORRECTION)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    const PERIOD: f64 = 480.0;

    /// Two devices whose clocks differ by `ppm`; `need(second)` is the smallest
    /// delay that works. Returns the delay over time and how often audio ran out.
    fn simulate(ppm: f64, start: f64, seconds: f64, need: impl Fn(f64) -> f64) -> (Vec<f64>, u32) {
        let mut pacing = Pacing::new(RATE, 48.0, 2.0 * PERIOD, 4.0 * PERIOD);
        let (mut delay, mut missing) = (start, 0);
        let mut history = Vec::new();
        for step in 0..(seconds * f64::from(RATE) / PERIOD) as usize {
            let spare = delay - need(step as f64 * PERIOD / f64::from(RATE));
            missing += u32::from(spare < 0.0);
            let ratio = pacing.observe(delay, spare, PERIOD);
            assert!((ratio - 1.0).abs() <= MAX_CORRECTION + 1e-12);
            // The capture clock gains `ppm`; playing at `ratio` uses it up.
            delay += PERIOD * (ppm / 1e6 - (ratio - 1.0));
            history.push(delay);
        }
        (history, missing)
    }

    fn at(history: &[f64], second: usize) -> f64 {
        history[second * RATE as usize / PERIOD as usize]
    }

    #[test]
    fn a_generous_start_settles_at_the_need_plus_the_margin_for_any_clock_drift() {
        for ppm in [-300.0, 0.0, 300.0] {
            let (history, missing) = simulate(ppm, 2400.0, 240.0, |_| 1000.0);
            let settled = history[history.len() - 1];
            assert_eq!(missing, 0, "{ppm} ppm");
            assert!((settled - 1048.0).abs() < 24.0, "{ppm} ppm: {settled}");
        }
    }

    #[test]
    fn jitter_is_covered_at_its_peak_and_not_on_average() {
        // One wake in a hundred needs another full period.
        let (history, missing) = simulate(60.0, 2400.0, 240.0, |t| {
            let late = (t * 100.0).round() as u32 % 100 == 50;
            1000.0 + if late { 480.0 } else { 0.0 }
        });
        assert_eq!(missing, 0);
        assert!((history[history.len() - 1] - 1528.0).abs() < 24.0);
    }

    #[test]
    fn a_harder_stretch_raises_the_delay_for_minutes_and_is_then_forgotten() {
        let (history, _) = simulate(0.0, 2400.0, 600.0, |t| {
            let hard = (100.0..101.0).contains(&t);
            1000.0 + if hard { 300.0 } else { 0.0 }
        });
        assert!((at(&history, 95) - 1048.0).abs() < 40.0);
        assert!((at(&history, 200) - 1348.0).abs() < 60.0);
        assert!((at(&history, 590) - 1048.0).abs() < 40.0);
    }

    #[test]
    fn one_enormous_stall_cannot_raise_the_delay_past_the_headroom() {
        let (history, _) = simulate(0.0, 2000.0, 120.0, |t| {
            let stalled = (10.0..10.02).contains(&t);
            if stalled { 20_000.0 } else { 1000.0 }
        });
        assert!(history.iter().all(|&delay| delay < 2000.0 + 3.0 * PERIOD));
    }

    #[test]
    fn a_backlog_already_there_at_the_first_look_is_not_the_target() {
        let mut pacing = Pacing::new(RATE, 48.0, 960.0, 1920.0);
        // 26 000 frames queued where 1000 would have done.
        pacing.observe(27_000.0, 26_000.0, PERIOD);
        assert!((pacing.excess(27_000.0) - (27_000.0 - 1000.0 - 48.0 - 1920.0)).abs() < 1.0);
        // A generous start is kept as it is.
        let mut pacing = Pacing::new(RATE, 48.0, 960.0, 1920.0);
        pacing.observe(2800.0, 1850.0, PERIOD);
        assert_eq!(pacing.excess(2800.0), 0.0);
    }

    #[test]
    fn without_timestamps_the_starting_delay_is_held() {
        let mut pacing = Pacing::new(RATE, 48.0, PERIOD, 4.0 * PERIOD);
        pacing.hold();
        let mut delay = 1500.0;
        for _ in 0..24_000 {
            let ratio = pacing.observe(delay, delay, PERIOD);
            delay += PERIOD * (100.0 / 1e6 - (ratio - 1.0));
        }
        assert!((delay - 1500.0).abs() < 10.0, "{delay}");
    }

    #[test]
    fn a_restart_takes_the_new_delay_and_keeps_what_was_learned() {
        let mut pacing = Pacing::new(RATE, 48.0, 960.0, 1920.0);
        let mut delay = 1500.0;
        for _ in 0..6000 {
            let ratio = pacing.observe(delay, delay - 1200.0, PERIOD);
            delay -= PERIOD * (ratio - 1.0);
        }
        assert!((delay - 1248.0).abs() < 5.0, "{delay}");
        assert!((pacing.excess(1500.0) - 252.0).abs() < 5.0);
        pacing.restart();
        assert_eq!(pacing.delay(), None);
        assert_eq!(pacing.excess(9000.0), 0.0);
        pacing.observe(2000.0, 900.0, PERIOD);
        assert_eq!(pacing.delay(), Some(2000.0));
        assert_eq!(pacing.excess(2000.0), 0.0, "not lowered straight away");
    }
}
