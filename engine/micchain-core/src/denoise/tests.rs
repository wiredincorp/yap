use super::*;

/// Repeatable pink noise (Paul Kellet's filter), like a fan.
fn fan_noise(frames: usize, level: f64) -> Vec<f64> {
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut white = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    };
    let mut b = [0.0f64; 7];
    (0..frames)
        .map(|_| {
            let w = white();
            b[0] = 0.99886 * b[0] + w * 0.0555179;
            b[1] = 0.99332 * b[1] + w * 0.0750759;
            b[2] = 0.96900 * b[2] + w * 0.1538520;
            b[3] = 0.86650 * b[3] + w * 0.3104856;
            b[4] = 0.55000 * b[4] + w * 0.5329522;
            b[5] = -0.7616 * b[5] - w * 0.0168980;
            let pink = b[..6].iter().sum::<f64>() + b[6] + w * 0.5362;
            b[6] = w * 0.115926;
            pink * 0.11 * level
        })
        .collect()
}

fn rms(x: &[f64]) -> f64 {
    (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt()
}

fn run(suppressor: &mut Suppressor, input: &[f64]) -> Vec<f64> {
    let mut left = input.to_vec();
    let mut right = input.to_vec();
    for (l, r) in left.chunks_mut(480).zip(right.chunks_mut(480)) {
        suppressor.process(l, r);
    }
    assert_eq!(left, right, "a mono input stays mono");
    left
}

#[test]
fn steady_noise_is_turned_down_at_every_common_rate() {
    for rate in [44_100u32, 48_000, 88_200, 96_000] {
        let mut suppressor = Suppressor::new(rate);
        suppressor.set_range_db(-100.0);
        let input = fan_noise(rate as usize * 3, 0.05);
        let output = run(&mut suppressor, &input);
        // Judge the last second, once it has settled.
        let tail = rate as usize;
        let before = rms(&input[input.len() - tail..]);
        let after = rms(&output[output.len() - tail..]);
        let reduction = 20.0 * (before / after).log10();
        assert!(reduction > 15.0, "{rate} Hz: only {reduction:.1} dB");
        assert!(suppressor.reduction_db() > 10.0);
    }
}

#[test]
fn the_range_limits_how_much_is_taken_away() {
    let mut suppressor = Suppressor::new(48_000);
    suppressor.set_range_db(-6.0);
    let input = fan_noise(48_000 * 3, 0.05);
    let output = run(&mut suppressor, &input);
    let tail = 48_000;
    let reduction =
        20.0 * (rms(&input[input.len() - tail..]) / rms(&output[output.len() - tail..])).log10();
    assert!((4.0..7.5).contains(&reduction), "{reduction:.1} dB");
}

#[test]
fn with_no_range_the_voice_passes_unchanged() {
    let mut suppressor = Suppressor::new(48_000);
    suppressor.set_range_db(0.0);
    let input = fan_noise(48_000, 0.05);
    let output = run(&mut suppressor, &input);
    for (a, b) in input.iter().zip(&output) {
        assert!((a - b).abs() < 1e-6, "no delay and no change");
    }
}

#[test]
fn the_filter_matches_the_gains_and_adds_almost_no_delay() {
    let rate = 48_000.0;
    let mut planner = RealFftPlanner::<f32>::new();
    let mut designer = MinPhase::new(&mut planner, 1024, rate);
    // Keep speech, take 20 dB off the lows and the top, with band-like slopes.
    let smooth = |hz: f32| {
        let rise = ((hz - 150.0) / 300.0).clamp(0.0, 1.0);
        let fall = ((6_000.0 - hz) / 2_000.0).clamp(0.0, 1.0);
        0.1 + 0.9 * rise.min(fall)
    };
    let mut taps = vec![0.0f32; 256];
    designer.design(smooth, &mut taps);

    // Its magnitude, from a long FFT of the taps.
    let fft = planner.plan_fft_forward(4096);
    let mut padded = vec![0.0f32; 4096];
    padded[..256].copy_from_slice(&taps);
    let mut spectrum = fft.make_output_vec();
    fft.process(&mut padded, &mut spectrum).unwrap();
    for (bin, value) in spectrum.iter().enumerate() {
        let hz = bin as f32 * rate / 4096.0;
        if !(100.0..20_000.0).contains(&hz) {
            continue;
        }
        let error = db(value.norm()) - db(smooth(hz));
        // 256 taps resolve about 190 Hz, so corners are rounded a little.
        assert!(error.abs() < 2.5, "{hz:.0} Hz is off by {error:.1} dB");
    }

    // Energy-weighted delay of the filter.
    let energy: f32 = taps.iter().map(|t| t * t).sum();
    let centre: f32 = taps
        .iter()
        .enumerate()
        .map(|(i, t)| i as f32 * t * t)
        .sum::<f32>()
        / energy;
    assert!(
        centre < 0.001 * rate,
        "centre at {:.2} ms",
        centre / rate * 1000.0
    );
}

#[test]
fn analysis_resampling_keeps_a_tone() {
    for rate in [16_000.0, 44_100.0, 88_200.0, 96_000.0, 192_000.0] {
        let mut converter = RateConverter::new(rate);
        let mut converted = Vec::new();
        let mut out = [0.0f32; MAX_CONVERTED];
        for i in 0..rate as usize {
            let sample = (2.0 * PI * 1_000.0 * i as f64 / rate).sin() as f32;
            let produced = converter.push(sample, &mut out);
            converted.extend_from_slice(&out[..produced]);
        }
        let len = converted.len() as f64;
        assert!((len - ANALYSIS_RATE).abs() < 4.0, "{rate}: {len} samples");
        let settled = &converted[4_800..];
        let crossings = settled
            .windows(2)
            .filter(|pair| pair[0] < 0.0 && pair[1] >= 0.0)
            .count() as f64;
        let seconds = settled.len() as f64 / ANALYSIS_RATE;
        assert!(
            (crossings / seconds - 1_000.0).abs() < 3.0,
            "{rate}: {crossings}"
        );
        let peak = settled.iter().fold(0.0f32, |a, &b| a.max(b.abs()));
        assert!((0.97..1.03).contains(&peak), "{rate}: peak {peak}");
    }
}

#[test]
fn stereo_sides_share_the_gains() {
    let mut suppressor = Suppressor::new(48_000);
    suppressor.set_range_db(-100.0);
    let noise = fan_noise(48_000 * 2, 0.05);
    let mut left = noise.clone();
    let mut right: Vec<f64> = noise.iter().map(|v| v * 0.5).collect();
    for (l, r) in left.chunks_mut(256).zip(right.chunks_mut(256)) {
        suppressor.process(l, r);
    }
    // Same filter on both sides: the right side stays half the left.
    for (l, r) in left.iter().zip(&right).skip(48_000) {
        assert!((l * 0.5 - r).abs() < 1e-6);
    }
}

/// The port must give the same gains as `nnnoiseless` 0.5.2, which these
/// were taken from (2 s of the noise below, 10 ms frames).
#[test]
fn rnnoise_port_matches_the_original() {
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut low = 0.0f64;
    let input: Vec<f32> = (0..48_000 * 2)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let white = (state >> 40) as f64 / (1u64 << 24) as f64 * 2.0 - 1.0;
            low = 0.9 * low + 0.1 * white;
            (0.05 * (low + 0.3 * white)) as f32
        })
        .collect();
    let mut analyzer = Analyzer::new();
    let mut gains = [0.0f32; NB_BANDS];
    let mut frame = [0.0f32; FRAME_SIZE];
    for chunk in input.as_chunks::<FRAME_SIZE>().0 {
        for (out, sample) in frame.iter_mut().zip(chunk) {
            *out = sample * 32768.0;
        }
        analyzer.analyze(&frame, &mut gains);
    }
    let original = [
        -8.2, -11.1, -11.7, -11.3, -12.9, -8.3, -8.4, -8.1, -7.3, -6.3, -5.6, -5.4, -4.0, -2.8,
        -1.9, -1.5, -1.4, -1.5, -1.3, -1.3, -3.5, -7.3,
    ];
    for (band, (&gain, &expected)) in gains.iter().zip(&original).enumerate() {
        assert!(
            (db(gain) - expected).abs() < 0.1,
            "band {band}: {:.2} dB",
            db(gain)
        );
    }
}

/// A voice-like test signal: a 120-200 Hz glide with falling harmonics,
/// shaped by two formants, in 300 ms words with 300 ms gaps (the first
/// 300 ms are a gap).
fn words(rate: u32, seconds: usize, level: f64) -> Vec<f64> {
    let rate_f = f64::from(rate);
    let mut phase = 0.0f64;
    (0..rate as usize * seconds)
        .map(|i| {
            let t = i as f64 / rate_f;
            let f0 = 120.0 + 80.0 * ((t * 1.7).sin() * 0.5 + 0.5);
            phase += 2.0 * PI * f0 / rate_f;
            if ((t / 0.3) as usize).is_multiple_of(2) {
                return 0.0;
            }
            let mut sample = 0.0;
            for harmonic in 1..30 {
                let hz = f0 * f64::from(harmonic);
                if hz > 0.45 * rate_f {
                    break;
                }
                let formant = (-((hz - 700.0) / 300.0).powi(2)).exp()
                    + 0.6 * (-((hz - 1_800.0) / 500.0).powi(2)).exp()
                    + 0.05;
                sample += formant * (f64::from(harmonic) * phase).sin() / f64::from(harmonic);
            }
            sample * level
        })
        .collect()
}

#[test]
fn inline_mode_delays_the_voice_by_the_reported_latency() {
    assert_eq!(inline_delay_samples(48_000), 960, "20 ms at 48 kHz");
    for rate in [44_100u32, 48_000, 96_000] {
        let delay = inline_delay_samples(rate) as usize;
        let ms = delay as f64 * 1000.0 / f64::from(rate);
        assert!((20.0..21.0).contains(&ms), "{rate} Hz: {ms:.2} ms");

        let mut suppressor = Suppressor::new(rate);
        suppressor.set_range_db(0.0);
        suppressor.set_inline(true);
        assert!(suppressor.is_inline());
        let input = fan_noise(rate as usize / 2, 0.05);
        let output = run(&mut suppressor, &input);
        assert!(
            output[..delay].iter().all(|v| v.abs() < 1e-6),
            "{rate} Hz: silence first"
        );
        for (a, b) in input.iter().zip(&output[delay..]) {
            assert!(
                (a - b).abs() < 1e-5,
                "{rate} Hz: the voice, {delay} samples later"
            );
        }
    }
}

/// Noise left in the gaps between words, in dB below the noise that went
/// in, and how much the first 30 ms of each word lost, in dB.
fn gaps_and_word_starts(inline: bool) -> (f64, f64) {
    let rate = 48_000u32;
    let voice = words(rate, 8, 0.3);
    let noise = fan_noise(voice.len(), 0.05);
    let input: Vec<f64> = voice.iter().zip(&noise).map(|(v, n)| v + n).collect();
    let mut suppressor = Suppressor::new(rate);
    suppressor.set_range_db(-100.0);
    suppressor.set_inline(inline);
    let output = run(&mut suppressor, &input);
    // Line the output up with the input.
    let output = &output[if inline {
        inline_delay_samples(rate) as usize
    } else {
        0
    }..];

    let word = rate as usize * 3 / 10;
    let start = rate as usize * 30 / 1000;
    let (mut gap_in, mut gap_out, mut start_in, mut start_out) = (0.0, 0.0, 0.0, 0.0);
    // Skip the first two seconds, while RNNoise settles.
    for i in 2 * rate as usize..output.len() {
        let at = i % (2 * word);
        if at < word {
            gap_in += noise[i] * noise[i];
            gap_out += output[i] * output[i];
        } else if at < word + start {
            start_in += input[i] * input[i];
            start_out += output[i] * output[i];
        }
    }
    (
        10.0 * (gap_in / gap_out).log10(),
        10.0 * (start_in / start_out).log10(),
    )
}

#[test]
fn inline_mode_removes_more_around_words_and_keeps_word_starts() {
    let (fast_gaps, fast_starts) = gaps_and_word_starts(false);
    let (inline_gaps, inline_starts) = gaps_and_word_starts(true);
    // Measured: 10.9 dB and 13.5 dB in the gaps; word starts lose 1.4 dB
    // and 0.1 dB.
    assert!(
        inline_gaps > fast_gaps + 2.0,
        "gaps: inline {inline_gaps:.1} dB, no delay {fast_gaps:.1} dB"
    );
    assert!(
        inline_starts < 0.5,
        "inline word starts lose {inline_starts:.1} dB"
    );
    assert!(
        inline_starts < fast_starts,
        "{inline_starts:.1} vs {fast_starts:.1} dB"
    );
}

#[test]
fn switching_inline_mode_keeps_suppressing() {
    let rate = 48_000;
    let mut suppressor = Suppressor::new(rate);
    suppressor.set_range_db(-100.0);
    let input = fan_noise(rate as usize * 6, 0.05);
    let mut left = input.clone();
    let mut right = input.clone();
    for (index, (l, r)) in left.chunks_mut(480).zip(right.chunks_mut(480)).enumerate() {
        // Switch every second, after the first two.
        if index >= 200 && index % 100 == 0 {
            suppressor.set_inline(!suppressor.is_inline());
        }
        suppressor.process(l, r);
    }
    assert!(left.iter().all(|v| v.is_finite() && v.abs() < 1.0));
    // Each second after the switches keeps the noise down.
    for second in 2..6 {
        let range = second * rate as usize + rate as usize / 2..(second + 1) * rate as usize;
        let reduction = 20.0 * (rms(&input[range.clone()]) / rms(&left[range])).log10();
        assert!(reduction > 12.0, "second {second}: {reduction:.1} dB");
    }
}
