//! Small clock-drift corrections around unity ratio, using cubic interpolation.
//! This is not a general sample-rate converter; Windows performs nominal-rate
//! conversion. All storage is caller-owned; the audio path allocates nothing.
#[derive(Default, Clone)]
pub struct DriftResampler {
    phase: f64,
    filtered_error: f64,
    ratio: f64,
    previous: [f32; 2],
}
impl DriftResampler {
    pub fn new() -> Self {
        Self {
            ratio: 1.0,
            ..Self::default()
        }
    }
    pub fn update_fill(&mut self, buffered: u32, target: u32) {
        let error = (f64::from(buffered) - f64::from(target)) / f64::from(target.max(1));
        self.filtered_error += (error - self.filtered_error) * 0.002;
        self.ratio = (1.0 + self.filtered_error * 0.003).clamp(0.998, 1.002);
    }
    pub fn input_frames(&self, output_frames: usize) -> usize {
        (self.phase + output_frames as f64 * self.ratio).floor() as usize + 3
    }
    /// A safe output length with the current phase, leaving the three
    /// lookahead frames required by interpolation.
    pub(crate) fn available_output_frames(&self, input_frames: usize) -> usize {
        ((input_frames.saturating_sub(3) as f64 - self.phase) / self.ratio).floor() as usize
    }
    pub fn ratio(&self) -> f64 {
        self.ratio
    }
    /// Returns input frames consumed. The caller must retain the unconsumed
    /// right-hand interpolation samples in its ring for the next block.
    pub fn process(&mut self, input: &[f32], output: &mut [f32]) -> usize {
        let frames = output.len() / 2;
        assert!(input.len() / 2 >= self.input_frames(frames));
        for out in output.as_chunks_mut::<2>().0 {
            let index = self.phase.floor() as usize;
            let t = self.phase - self.phase.floor();
            for channel in 0..2 {
                let a = if index == 0 {
                    self.previous[channel]
                } else {
                    input[(index - 1) * 2 + channel]
                };
                let b = input[index * 2 + channel];
                let c = input[(index + 1) * 2 + channel];
                let d = input[(index + 2) * 2 + channel];
                let (a, b, c, d) = (f64::from(a), f64::from(b), f64::from(c), f64::from(d));
                out[channel] = (b + 0.5
                    * t
                    * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a))))
                    as f32;
            }
            self.phase += self.ratio;
        }
        let consumed = self.phase.floor() as usize;
        if consumed > 0 {
            self.previous
                .copy_from_slice(&input[(consumed - 1) * 2..consumed * 2]);
        }
        self.phase -= consumed as f64;
        consumed
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interpolation_state_is_continuous_across_block_boundaries() {
        let mut whole = DriftResampler::new();
        for _ in 0..1000 {
            whole.update_fill(1800, 720);
        }
        let mut chunked = whole.clone();
        let input: Vec<f32> = (0..2400).map(|n| ((n / 2) as f32 * 0.03).sin()).collect();
        let mut reference = [0.0; 1600];
        let consumed = whole.process(&input, &mut reference);
        let mut actual = [0.0; 1600];
        let mut cursor = 0;
        for block in actual.chunks_mut(64) {
            cursor += chunked.process(&input[cursor * 2..], block);
        }
        assert_eq!(cursor, consumed);
        assert!(
            actual
                .iter()
                .zip(reference)
                .all(|(a, b)| (a - b).abs() < 1e-6)
        );
    }
    #[test]
    fn nominal_ratio_preserves_samples_and_lookahead() {
        let mut resampler = DriftResampler::new();
        let input: Vec<f32> = (0..206).map(|v| v as f32).collect();
        let mut output = [0.0; 200];
        assert_eq!(resampler.process(&input, &mut output), 100);
        assert_eq!(output, input[..200]);
    }
    #[test]
    fn feedback_tracks_both_clock_directions_without_unbounded_buffer_growth() {
        for ppm in [-700.0, 700.0] {
            let mut resampler = DriftResampler::new();
            let mut buffered = 720.0f64;
            for _ in 0..120_000 {
                buffered += 480.0 * (1.0 + ppm / 1e6);
                resampler.update_fill(buffered.round() as u32, 1200);
                buffered -= 480.0 * resampler.ratio();
                assert!((100.0..2400.0).contains(&buffered));
            }
            assert!((resampler.ratio() - (1.0 + ppm / 1e6)).abs() < 0.0001);
        }
    }
    #[test]
    fn fractional_processing_remains_finite_and_continuous() {
        let mut r = DriftResampler::new();
        for _ in 0..1000 {
            r.update_fill(2000, 720);
        }
        let input: Vec<f32> = (0..220).map(|v| (v as f32 * 0.01).sin()).collect();
        let mut output = [0.0; 200];
        let used = r.process(&input, &mut output);
        assert!((99..=101).contains(&used));
        assert!(output.iter().all(|s| s.is_finite()));
    }
}
