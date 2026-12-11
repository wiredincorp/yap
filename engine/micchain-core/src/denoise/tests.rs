use super::*;

/// Repeatable pink noise (Paul Kellet's filter), like a fan.
pub(crate) fn fan_noise(frames: usize, level: f64) -> Vec<f64> {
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

/// Repeatable white noise in -1 to 1.
fn white_noise(frames: usize, seed: u64) -> Vec<f64> {
    let mut state = seed | 1;
    (0..frames)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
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

/// A sung vowel at 48 kHz: glottal pulses at `pitch_hz` with a little
/// vibrato, through three formant resonators, peaking at `peak`. "Ah" is
/// (730, 1090, 2440) Hz, "ee" (270, 2290, 3010) Hz.
pub(crate) fn vowel(frames: usize, pitch_hz: f64, formants: [f64; 3], peak: f64) -> Vec<f64> {
    let rate = ANALYSIS_RATE;
    let mut phase = 0.0;
    let source: Vec<f64> = (0..frames)
        .map(|i| {
            let t = i as f64 / rate;
            phase += pitch_hz * (1.0 + 0.03 * (2.0 * PI * 5.0 * t).sin()) / rate;
            phase -= phase.floor();
            let pulse = if phase < 0.4 {
                (PI * phase / 0.4).sin()
            } else {
                0.0
            };
            pulse - 0.4
        })
        .collect();
    let mut out = vec![0.0; frames];
    for (formant, bandwidth) in formants.into_iter().zip([90.0, 110.0, 170.0]) {
        let r = (-PI * bandwidth / rate).exp();
        let theta = 2.0 * PI * formant / rate;
        let (a1, a2) = (-2.0 * r * theta.cos(), r * r);
        let (mut y1, mut y2) = (0.0, 0.0);
        for (out, &x) in out.iter_mut().zip(&source) {
            let y = x - a1 * y1 - a2 * y2;
            (y2, y1) = (y1, y);
            *out += y * (1.0 - r);
        }
    }
    let top = out.iter().fold(0.0f64, |a, b| a.max(b.abs()));
    // A 10 ms rise, like a spoken vowel.
    out.iter()
        .enumerate()
        .map(|(i, v)| v / top * peak * (i as f64 / 480.0).min(1.0))
        .collect()
}

/// A cough: a loud burst of pink noise that dies away over about 250 ms.
pub(crate) fn cough(peak: f64) -> Vec<f64> {
    fan_noise(12_000, 1.0)
        .iter()
        .enumerate()
        .map(|(i, v)| v * peak * 10.0 * (-(i as f64) / 3_840.0).exp())
        .collect()
}

/// Key clicks: 3 ms ticks of noise every 120 ms for `frames`.
pub(crate) fn key_clicks(frames: usize, peak: f64) -> Vec<f64> {
    let noise = white_noise(frames, 0x1234_5678_9ABC_DEF1);
    (0..frames)
        .map(|i| {
            let since = i % 5_760;
            if since < 150 {
                noise[i] * peak * (-(since as f64) / 30.0).exp()
            } else {
                0.0
            }
        })
        .collect()
}

/// Voice probabilities of each 10 ms frame of `signal` at 48 kHz.
fn probabilities(signal: &[f64]) -> Vec<f32> {
    let mut detector = VoiceDetector::new(48_000);
    let mut found = Vec::new();
    for &sample in signal {
        if detector.push(sample as f32) {
            found.push(detector.probability());
        }
    }
    found
}

#[test]
fn the_voice_check_tells_a_voice_from_a_cough_a_hiss_and_keys() {
    let room = fan_noise(48_000 * 2, 0.003);
    let with_room = |sound: &[f64]| -> Vec<f64> {
        let mut signal = vec![0.0; 24_000];
        signal.extend_from_slice(sound);
        signal.resize(room.len(), 0.0);
        signal.iter().zip(&room).map(|(a, b)| a + b).collect()
    };
    // Frame 50 is the first with the sound in it.
    for (pitch, formants) in [
        (120.0, [730.0, 1090.0, 2440.0]),
        (200.0, [270.0, 2290.0, 3010.0]),
    ] {
        let voice = probabilities(&with_room(&vowel(28_800, pitch, formants, 0.3)));
        let first = voice.iter().position(|&p| p >= VOICED);
        assert!(
            first.is_some_and(|frame| (50..=52).contains(&frame)),
            "{pitch} Hz vowel: voiced from frame {first:?}"
        );
        assert!(voice[55..105].iter().all(|&p| p >= VOICED), "{voice:?}");
    }
    let hiss: Vec<f64> = white_noise(12_000, 7)
        .iter()
        .enumerate()
        .map(|(i, v)| v * 0.3 * (-(i as f64) / 3_840.0).exp())
        .collect();
    for (name, sound) in [
        ("cough", cough(0.3)),
        ("hiss", hiss),
        ("keys", key_clicks(72_000, 0.4)),
    ] {
        let heard = probabilities(&with_room(&sound));
        let top = heard[5..].iter().fold(0.0f32, |a, &b| a.max(b));
        assert!(top < VOICED, "{name} sounded like a voice: {top:.2}");
    }
}

#[test]
fn the_suppressor_reports_the_voice_it_hears() {
    let mut suppressor = Suppressor::new(48_000);
    suppressor.set_range_db(-100.0);
    let mut signal = fan_noise(24_000, 0.003);
    signal.extend(vowel(24_000, 150.0, [730.0, 1090.0, 2440.0], 0.3));
    let (quiet, talking) = signal.split_at(24_000);
    run(&mut suppressor, quiet);
    assert!(suppressor.voice() < 0.5, "{}", suppressor.voice());
    run(&mut suppressor, talking);
    assert!(suppressor.voice() >= VOICED, "{}", suppressor.voice());
}

/// Vowels in half-second syllables with half-second gaps, at 48 kHz,
/// starting with a gap.
fn syllables(seconds: usize, peak: f64) -> Vec<f64> {
    let half = ANALYSIS_RATE as usize / 2;
    let ah = vowel(half, 140.0, [730.0, 1_090.0, 2_440.0], peak);
    (0..seconds * 2)
        .flat_map(|index| {
            if index % 2 == 0 {
                vec![0.0; half]
            } else {
                ah.clone()
            }
        })
        .collect()
}

/// The lag of `output` against `input`, up to `max_lag`, with the highest
/// cross-correlation over `range` of the input.
fn lag(input: &[f64], output: &[f64], range: std::ops::Range<usize>, max_lag: usize) -> usize {
    (0..max_lag)
        .max_by(|&a, &b| {
            let corr =
                |lag: usize| -> f64 { range.clone().map(|i| input[i] * output[i + lag]).sum() };
            corr(a).total_cmp(&corr(b))
        })
        .unwrap()
}

#[test]
fn high_quality_mode_adds_55_ms() {
    assert_eq!(high_quality_delay_samples(48_000), 2_640, "55 ms at 48 kHz");
    for rate in [16_000u32, 44_100, 48_000, 88_200, 96_000, 192_000] {
        let delay = high_quality_delay_samples(rate);
        let ms = f64::from(delay) * 1000.0 / f64::from(rate);
        assert!((54.9..55.1).contains(&ms), "{rate} Hz: {ms:.2} ms");
        assert!(delay > inline_delay_samples(rate), "{rate} Hz");
    }
}

#[test]
fn the_model_has_the_delay_high_quality_mode_counts_on() {
    let model = deep::load_model().expect("the embedded model loads");
    assert_eq!(model.delay(), 1_440, "30 ms at 48 kHz");
    assert_eq!(model.hop_size, 480);
    assert_eq!(model.sr, 48_000);
}

#[test]
fn the_rate_converter_keeps_timing_and_level() {
    for (rate, tolerance) in [(44_100u64, 2e-3), (96_000, 2e-3), (16_000, 5e-3)] {
        let tone = |at: u64, i: usize| (2.0 * PI * 1_000.0 * i as f64 / at as f64).sin() * 0.5;
        let input: Vec<f32> = (0..rate as usize).map(|i| tone(rate, i) as f32).collect();
        let mut down = deep::Resampler::new(rate, 48_000);
        let mut up = deep::Resampler::new(48_000, rate);
        let (mut middle, mut output) = (Vec::new(), Vec::new());
        // In uneven pieces, as blocks arrive.
        for piece in input.chunks(333) {
            down.process(piece, &mut middle);
        }
        for (index, value) in middle.iter().enumerate().skip(100).take(40_000) {
            let want = tone(48_000, index);
            assert!(
                (f64::from(*value) - want).abs() < tolerance,
                "{rate} Hz to 48 kHz, sample {index}"
            );
        }
        for piece in middle.chunks(480) {
            up.process(piece, &mut output);
        }
        // Only the kernels' reach is held back; the timing doesn't move.
        assert!(output.len() + 200 > input.len(), "{rate}: {}", output.len());
        for (index, (a, b)) in input.iter().zip(&output).enumerate().skip(200) {
            assert!(
                (a - b).abs() < 2.0 * tolerance as f32,
                "{rate} Hz round trip, sample {index}: {a} {b}"
            );
        }
    }
}

#[test]
fn the_model_stream_delays_the_voice_by_its_delay_at_any_rate() {
    let model = deep::load_model().expect("the embedded model loads");
    let voice = syllables(3, 0.3);
    for rate in [48_000u32, 44_100] {
        let input: Vec<f32> = if rate == 48_000 {
            voice.iter().map(|&v| v as f32).collect()
        } else {
            let mut converted = Vec::new();
            let samples: Vec<f32> = voice.iter().map(|&v| v as f32).collect();
            deep::Resampler::new(48_000, u64::from(rate)).process(&samples, &mut converted);
            converted
        };
        let mut stream = deep::Stream::new(model.clone(), rate);
        let mut output = Vec::new();
        for block in input.chunks(441) {
            stream.incoming.extend_from_slice(block);
            stream.run();
            output.append(&mut stream.outgoing);
        }
        let input: Vec<f64> = input.iter().map(|&v| f64::from(v)).collect();
        let output: Vec<f64> = output.iter().map(|&v| f64::from(v)).collect();
        let expected = (1_440 * u64::from(rate)).div_ceil(48_000) as usize;
        let range = rate as usize..output.len() - 2 * expected;
        let found = lag(&input, &output, range, 2 * expected);
        assert!(
            found.abs_diff(expected) <= 1,
            "{rate} Hz: {found} samples, not {expected}"
        );
    }
}

#[test]
fn a_copy_without_the_service_plays_inline_rnnoise_held_back_as_long() {
    for rate in [48_000u32, 44_100] {
        let delay = high_quality_delay_samples(rate) as usize;
        let mut live = Suppressor::new(rate);
        live.set_range_db(0.0);
        live.prepare_high_quality();
        live.set_high_quality(true);
        // A copy, as the chain keeps for its fades, never reaches the model.
        let mut suppressor = live.clone();
        drop(live);
        let input = fan_noise(rate as usize / 2, 0.05);
        let output = run(&mut suppressor, &input);
        assert!(output[..delay].iter().all(|v| v.abs() < 1e-6), "{rate} Hz");
        for (a, b) in input.iter().zip(&output[delay..]) {
            assert!((a - b).abs() < 1e-5, "{rate} Hz: the voice, {delay} later");
        }
        let path = suppressor.high_quality_path().unwrap();
        assert!(!path.model_playing());
    }
}

/// High quality mode fed in real time: syllables, then white noise. Returns
/// the output, the input and how often the service fell behind once the
/// model played.
fn high_quality_run(seconds: usize) -> (Vec<f64>, Vec<f64>, u32) {
    let rate = 48_000u32;
    let mut input = syllables(seconds, 0.3);
    input.extend(white_noise(input.len(), 3).iter().map(|v| v * 0.01));
    let mut suppressor = Suppressor::new(rate);
    suppressor.set_range_db(-100.0);
    suppressor.prepare_high_quality();
    suppressor.set_high_quality(true);

    // Hiss until the model plays, then the test signal; every 10 ms block
    // takes 10 ms, as on a device.
    let started = std::time::Instant::now();
    let block = 480;
    let warm: Vec<f64> = white_noise(block, 5).iter().map(|v| v * 0.01).collect();
    let mut clock = std::time::Instant::now();
    let pace = |clock: &mut std::time::Instant| {
        *clock += std::time::Duration::from_millis(10);
        if let Some(wait) = clock.checked_duration_since(std::time::Instant::now()) {
            std::thread::sleep(wait);
        }
    };
    while !suppressor.high_quality_path().unwrap().model_playing() {
        assert!(started.elapsed().as_secs() < 120, "the model never played");
        let (mut left, mut right) = (warm.clone(), warm.clone());
        suppressor.process(&mut left, &mut right);
        pace(&mut clock);
    }
    let before = suppressor.high_quality_path().unwrap().fell_behind();
    let (mut left, mut right) = (input.clone(), input.clone());
    for (l, r) in left.chunks_mut(block).zip(right.chunks_mut(block)) {
        suppressor.process(l, r);
        pace(&mut clock);
    }
    assert_eq!(left, right, "a mono input stays mono");
    let path = suppressor.high_quality_path().unwrap();
    assert!(!path.failed());
    (left, input, path.fell_behind() - before)
}

#[test]
fn high_quality_mode_plays_the_model_on_time_and_removes_hiss() {
    let rate = 48_000usize;
    let seconds = 3;
    let (output, input, fell_behind) = high_quality_run(seconds);
    let delay = high_quality_delay_samples(48_000) as usize;
    // A debug build runs the model about ten times slower.
    if !cfg!(debug_assertions) {
        assert_eq!(fell_behind, 0, "the service kept up");
    }
    // The voice comes out exactly the reported delay later.
    let voice = &input[..seconds * rate];
    let found = lag(voice, &output, rate..voice.len() - 2 * delay, 2 * delay);
    assert_eq!(found, delay, "{found} samples, not {delay}");
    // The model removes steady hiss: 34 dB here, where inline RNNoise
    // takes 27 dB off a recorded voice's pauses.
    let hiss = (seconds + 1) * rate..input.len() - delay;
    let removed = 20.0 * (rms(&input[hiss.clone()]) / rms(&output[hiss.start + delay..])).log10();
    eprintln!("high quality: hiss {removed:.1} dB down, {fell_behind} fall-behinds");
    assert!(removed > 30.0, "hiss: {removed:.1} dB");
}

/// Compares the modes on a recording named by `YAP_SPEECH_WAV` (48 kHz mono
/// 16-bit), with fan noise and hiss added: how far the pauses go down and
/// how the speech's level changes. Prints, does not assert.
#[test]
#[ignore]
fn compare_modes_on_a_recording() {
    let Ok(path) = std::env::var("YAP_SPEECH_WAV") else {
        return;
    };
    let bytes = std::fs::read(path).unwrap();
    let data = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
    let clean: Vec<f64> = bytes[data..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f64::from(i16::from_le_bytes(*b)) / 32768.0 * 0.5)
        .collect();
    let rate = 48_000usize;
    // Speech or pause, by the clean signal's 20 ms energy.
    let window = 960;
    let peak = clean.chunks(window).map(rms).fold(0.0f64, f64::max);
    let active: Vec<bool> = clean.chunks(window).map(|c| rms(c) > peak * 0.05).collect();
    let silent: Vec<bool> = clean
        .chunks(window)
        .map(|c| rms(c) < peak * 0.003)
        .collect();
    let model = deep::load_model().unwrap();
    for (noise_name, noise) in [
        ("none", vec![0.0; clean.len()]),
        ("fan", fan_noise(clean.len(), 0.08)),
        ("fan-q", fan_noise(clean.len(), 0.02)),
        (
            "white",
            white_noise(clean.len(), 7)
                .iter()
                .map(|v| v * 0.01)
                .collect::<Vec<_>>(),
        ),
        (
            "hiss-q",
            white_noise(clean.len(), 7)
                .iter()
                .map(|v| v * 0.002)
                .collect::<Vec<_>>(),
        ),
    ] {
        let input: Vec<f64> = clean.iter().zip(&noise).map(|(c, n)| c + n).collect();
        let report = |name: &str, output: &[f64]| {
            // The level of each 20 ms of speech against the clean voice's,
            // which leaves phase out.
            let (mut level, mut count) = (0.0, 0.0);
            let frames = output.len().min(input.len()) / window;
            for (frame, _) in active
                .iter()
                .enumerate()
                .take(frames)
                .skip(50)
                .filter(|(_, a)| **a)
            {
                let at = frame * window..(frame + 1) * window;
                level += 20.0 * (rms(&output[at.clone()]) / rms(&clean[at])).log10();
                count += 1.0;
            }
            let mut pause = (0.0, 0.0);
            for i in rate..output.len().min(input.len()) {
                if silent[i / window] {
                    pause.0 += noise[i] * noise[i];
                    pause.1 += output[i] * output[i];
                }
            }
            let pauses = if pause.0 > 0.0 {
                format!("{:5.1} dB down", 10.0 * (pause.0 / pause.1).log10())
            } else {
                "no noise".to_owned()
            };
            eprintln!(
                "{noise_name:6} {name:10}: pauses {pauses}, speech {:+5.1} dB",
                level / count
            );
        };
        for (name, inline) in [("rnnoise", false), ("inline", true)] {
            let mut suppressor = Suppressor::new(48_000);
            suppressor.set_range_db(-100.0);
            suppressor.set_inline(inline);
            let output = run(&mut suppressor, &input);
            let skip = if inline {
                inline_delay_samples(48_000) as usize
            } else {
                0
            };
            report(name, &output[skip..]);
        }
        let mut stream = deep::Stream::new(model.clone(), 48_000);
        stream.incoming.extend(input.iter().map(|&v| v as f32));
        stream.run();
        let output: Vec<f64> = stream.outgoing[1_440..]
            .iter()
            .map(|&v| f64::from(v))
            .collect();
        report("deepfilter", &output);
    }
}
