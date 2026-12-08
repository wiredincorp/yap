//! Sample-format helpers used on the audio threads.
//!
//! Everything here is allocation-free and works on caller-provided buffers of
//! interleaved 32-bit float samples.

/// The engine's internal layout between capture and render: interleaved stereo.
pub const ENGINE_CHANNELS: usize = 2;

/// Maps interleaved input frames to interleaved stereo and returns the peak
/// absolute sample written.
///
/// * `select = Some(c)` takes input channel `c` alone and sends it to both
///   sides. This is the right mode for a microphone plugged into one input of
///   a multi-input interface. An out-of-range `c` falls back to channel 0.
/// * `select = None` copies a mono input to both sides, and takes the first
///   two channels of anything wider.
///
/// Processes as many whole frames as fit in both buffers.
pub fn to_stereo(input: &[f32], in_channels: usize, select: Option<usize>, out: &mut [f32]) -> f32 {
    if in_channels == 0 {
        return 0.0;
    }
    let (left_index, right_index) = match select {
        Some(channel) if channel < in_channels => (channel, channel),
        Some(_) => (0, 0),
        None if in_channels == 1 => (0, 0),
        None => (0, 1),
    };

    let mut peak = 0.0f32;
    let out_pairs = out.as_chunks_mut::<ENGINE_CHANNELS>().0;
    if in_channels == 2 && left_index == 0 && right_index == 1 {
        let in_pairs = input.as_chunks::<2>().0;
        let frames = in_pairs.len().min(out_pairs.len());
        out_pairs[..frames].copy_from_slice(&in_pairs[..frames]);
        for &[l, r] in &in_pairs[..frames] {
            peak = peak.max(l.abs()).max(r.abs());
        }
    } else if in_channels == 1 {
        for (&sample, stereo) in input.iter().zip(out_pairs.iter_mut()) {
            stereo[0] = sample;
            stereo[1] = sample;
            peak = peak.max(sample.abs());
        }
    } else if left_index == right_index {
        for (frame, stereo) in input.chunks_exact(in_channels).zip(out_pairs.iter_mut()) {
            let sample = frame[left_index];
            stereo[0] = sample;
            stereo[1] = sample;
            peak = peak.max(sample.abs());
        }
    } else {
        for (frame, stereo) in input.chunks_exact(in_channels).zip(out_pairs.iter_mut()) {
            let left = frame[left_index];
            let right = frame[right_index];
            stereo[0] = left;
            stereo[1] = right;
            peak = peak.max(left.abs()).max(right.abs());
        }
    }
    peak
}

/// Maps interleaved stereo frames to `out_channels` interleaved channels with a
/// gain that ramps linearly from `gain_start` to `gain_end` across the block,
/// which keeps level changes free of clicks. Returns the peak absolute sample
/// written.
///
/// A mono output gets the average of both sides. Wider outputs get left and
/// right on their first two channels and silence on the rest.
pub fn from_stereo(
    input: &[f32],
    out: &mut [f32],
    out_channels: usize,
    gain_start: f32,
    gain_end: f32,
) -> f32 {
    if out_channels == 0 {
        return 0.0;
    }
    let frames = (input.len() / ENGINE_CHANNELS).min(out.len() / out_channels);
    let gain_step = if frames > 0 {
        (gain_end - gain_start) / frames as f32
    } else {
        0.0
    };

    let mut peak = 0.0f32;
    let in_pairs = &input.as_chunks::<ENGINE_CHANNELS>().0[..frames];
    match out_channels {
        2 => {
            let out_pairs = &mut out.as_chunks_mut::<2>().0[..frames];
            if gain_step == 0.0 {
                let gain = gain_start;
                for (&stereo, frame) in in_pairs.iter().zip(out_pairs.iter_mut()) {
                    let left = stereo[0] * gain;
                    let right = stereo[1] * gain;
                    frame[0] = left;
                    frame[1] = right;
                    peak = peak.max(left.abs()).max(right.abs());
                }
            } else {
                let mut gain = gain_start;
                for (&stereo, frame) in in_pairs.iter().zip(out_pairs.iter_mut()) {
                    gain += gain_step;
                    let left = stereo[0] * gain;
                    let right = stereo[1] * gain;
                    frame[0] = left;
                    frame[1] = right;
                    peak = peak.max(left.abs()).max(right.abs());
                }
            }
        }
        1 => {
            let mut gain = gain_start;
            for (&stereo, dst) in in_pairs.iter().zip(&mut out[..frames]) {
                gain += gain_step;
                let mono = (stereo[0] + stereo[1]) * (0.5 * gain);
                *dst = mono;
                peak = peak.max(mono.abs());
            }
        }
        _ => {
            let mut gain = gain_start;
            for (&stereo, frame) in in_pairs.iter().zip(out.chunks_exact_mut(out_channels)) {
                gain += gain_step;
                let left = stereo[0] * gain;
                let right = stereo[1] * gain;
                frame[0] = left;
                frame[1] = right;
                frame[2..].fill(0.0);
                peak = peak.max(left.abs()).max(right.abs());
            }
        }
    }
    peak
}

/// Converts decibels to a linear gain factor.
pub fn db_to_gain(db: f32) -> f32 {
    10.0f32.powf(db / 20.0)
}

/// Bounds peaks after output gain and channel mapping. Hold gain across
/// adjacent peaks to keep a sustained overload from flattening each crest.
/// Each render endpoint owns its own envelope.
pub(crate) struct OutputLimiter {
    gain: f32,
    held_frames: u32,
    hold_frames: u32,
    release: f32,
}

impl OutputLimiter {
    pub(crate) fn new(sample_rate: u32) -> Self {
        Self {
            gain: 1.0,
            held_frames: 0,
            hold_frames: (sample_rate / 100).max(1),
            release: 1.0 - (-1.0 / (0.06 * sample_rate.max(1) as f64)).exp() as f32,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.gain = 1.0;
        self.held_frames = 0;
    }

    /// Returns the peak of the samples actually sent to the device.
    pub(crate) fn process(&mut self, output: &mut [f32], channels: usize, peak: f32) -> f32 {
        if peak <= 1.0 && self.gain == 1.0 {
            return peak;
        }

        let audible_channels = channels.min(ENGINE_CHANNELS);
        let mut limited_peak = 0.0f32;
        for frame in output.chunks_exact_mut(channels) {
            let samples = &mut frame[..audible_channels];
            let peak = samples
                .iter()
                .fold(0.0f32, |peak, sample| peak.max(sample.abs()));
            let target = if peak > 1.0 { 1.0 / peak } else { 1.0 };
            if target < 1.0 && target <= self.gain {
                self.gain = target;
                self.held_frames = self.hold_frames;
            } else if self.held_frames > 0 {
                self.held_frames -= 1;
            } else {
                self.gain = (self.gain + (1.0 - self.gain) * self.release).min(target);
                if target == 1.0 && self.gain > 0.9999 {
                    self.gain = 1.0;
                }
            }
            for sample in samples {
                *sample = (*sample * self.gain).clamp(-1.0, 1.0);
                limited_peak = limited_peak.max(sample.abs());
            }
        }
        limited_peak
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_input_goes_to_both_sides() {
        let mut out = [0.0; 4];
        let peak = to_stereo(&[0.25, -0.5], 1, None, &mut out);
        assert_eq!(out, [0.25, 0.25, -0.5, -0.5]);
        assert_eq!(peak, 0.5);
    }

    #[test]
    fn wide_input_keeps_its_first_two_channels() {
        let mut out = [0.0; 4];
        to_stereo(&[0.1, 0.2, 0.9, 0.3, 0.4, 0.9], 3, None, &mut out);
        assert_eq!(out, [0.1, 0.2, 0.3, 0.4]);
    }

    #[test]
    fn a_selected_channel_is_sent_to_both_sides() {
        let mut out = [0.0; 4];
        let peak = to_stereo(&[0.1, 0.7, 0.2, -0.8], 2, Some(1), &mut out);
        assert_eq!(out, [0.7, 0.7, -0.8, -0.8]);
        assert_eq!(peak, 0.8);
    }

    #[test]
    fn an_out_of_range_selection_falls_back_to_the_first_channel() {
        let mut out = [0.0; 2];
        to_stereo(&[0.3, 0.6], 2, Some(5), &mut out);
        assert_eq!(out, [0.3, 0.3]);
    }

    #[test]
    fn stereo_to_mono_averages_both_sides() {
        let mut out = [0.0; 2];
        from_stereo(&[0.2, 0.4, -1.0, 1.0], &mut out, 1, 1.0, 1.0);
        assert!((out[0] - 0.3).abs() < 1e-6);
        assert_eq!(out[1], 0.0);
    }

    #[test]
    fn stereo_to_surround_fills_front_pair_and_silences_the_rest() {
        let mut out = [9.0; 6];
        let peak = from_stereo(&[0.5, -0.25], &mut out, 6, 1.0, 1.0);
        assert_eq!(out, [0.5, -0.25, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(peak, 0.5);
    }

    #[test]
    fn gain_ramps_across_the_block_and_lands_on_the_target() {
        let input = [1.0; 8];
        let mut out = [0.0; 8];
        from_stereo(&input, &mut out, 2, 0.0, 1.0);
        assert_eq!([out[0], out[2], out[4], out[6]], [0.25, 0.5, 0.75, 1.0]);
    }

    #[test]
    fn only_whole_frames_that_fit_both_buffers_are_written() {
        let mut out = [7.0; 4];
        from_stereo(&[0.5, 0.5, 0.5, 0.5, 0.5, 0.5], &mut out, 2, 1.0, 1.0);
        assert_eq!(out, [0.5; 4]);

        let mut short = [7.0; 6];
        to_stereo(&[0.1, 0.2], 1, None, &mut short);
        assert_eq!(short, [0.1, 0.1, 0.2, 0.2, 7.0, 7.0]);
    }

    #[test]
    fn decibels_convert_to_linear_gain() {
        assert!((db_to_gain(0.0) - 1.0).abs() < 1e-6);
        assert!((db_to_gain(-6.0206) - 0.5).abs() < 1e-4);
        assert!((db_to_gain(20.0) - 10.0).abs() < 1e-4);
    }

    #[test]
    fn output_limiting_links_channels_and_recovers_across_buffers() {
        let mut limiter = OutputLimiter::new(1_000);
        let clean = [0.5, -0.25];
        let mut output = clean;
        assert_eq!(limiter.process(&mut output, 2, 0.5), 0.5);
        assert_eq!(output, clean);

        let mut overload = [2.0, -1.0];
        assert_eq!(limiter.process(&mut overload, 2, 2.0), 1.0);
        assert_eq!(overload, [1.0, -0.5]);
        assert_eq!(limiter.process(&mut output, 2, 0.5), 0.25);
        assert_eq!(output, [0.25, -0.125]);

        let mut quiet = [0.25; 2_000];
        limiter.process(&mut quiet, 2, 0.25);
        assert!(quiet[20] > 0.125 && quiet[20] < 0.25);
        assert_eq!(quiet[1_999], 0.25);
        output = clean;
        assert_eq!(limiter.process(&mut output, 2, 0.5), 0.5);
        assert_eq!(output, clean);
    }
}
