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
    for (frame, stereo) in input
        .chunks_exact(in_channels)
        .zip(out.as_chunks_mut::<ENGINE_CHANNELS>().0.iter_mut())
    {
        let left = frame[left_index];
        let right = frame[right_index];
        stereo[0] = left;
        stereo[1] = right;
        peak = peak.max(left.abs()).max(right.abs());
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
    let mut gain = gain_start;
    for (stereo, frame) in input
        .as_chunks::<ENGINE_CHANNELS>()
        .0
        .iter()
        .zip(out.chunks_exact_mut(out_channels))
    {
        gain += gain_step;
        let left = stereo[0] * gain;
        let right = stereo[1] * gain;
        if out_channels == 1 {
            let mono = (left + right) * 0.5;
            frame[0] = mono;
            peak = peak.max(mono.abs());
        } else {
            frame[0] = left;
            frame[1] = right;
            frame[2..].fill(0.0);
            peak = peak.max(left.abs()).max(right.abs());
        }
    }
    peak
}

/// Converts decibels to a linear gain factor.
pub fn db_to_gain(db: f32) -> f32 {
    10.0f32.powf(db / 20.0)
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
}
