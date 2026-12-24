use super::*;
use crate::chain::{ChainConfig, ChainProcessor, EffectConfig, EffectKind};
use std::f64::consts::TAU;

const RATE: u32 = 48_000;
const KINDS: [EffectKind; 3] = [EffectKind::Reverb, EffectKind::Delay, EffectKind::Doubler];

fn effect(kind: EffectKind, mix: f32) -> EffectConfig {
    EffectConfig {
        kind,
        mix,
        ..Default::default()
    }
}

fn reverb(config: ReverbConfig, mix: f32) -> EffectConfig {
    EffectConfig {
        reverb: Some(config),
        ..effect(EffectKind::Reverb, mix)
    }
}

fn delay(config: DelayConfig, mix: f32) -> EffectConfig {
    EffectConfig {
        delay: Some(config),
        ..effect(EffectKind::Delay, mix)
    }
}

/// A delay with nothing around the echo itself.
fn plain() -> DelayConfig {
    DelayConfig {
        time_ms: 100.0,
        feedback: 0.0,
        drive: 0.0,
        duck_db: 0.0,
        low_cut_hz: 20.0,
        high_cut_hz: 20_000.0,
        ..Default::default()
    }
}

fn chain(effects: Vec<EffectConfig>) -> ChainConfig {
    ChainConfig {
        bypassed: false,
        effects,
    }
}

fn processor(effects: Vec<EffectConfig>) -> ChainProcessor {
    ChainProcessor::new(chain(effects).prepare(RATE).unwrap(), RATE)
}

/// Runs `input` in blocks of 10 ms.
fn play(processor: &mut ChainProcessor, input: &[f32]) -> Vec<f32> {
    let mut out = input.to_vec();
    for block in out.chunks_mut(960) {
        processor.process(block);
    }
    out
}

/// Only what the effects added.
fn added(effects: Vec<EffectConfig>, input: &[f32]) -> Vec<f32> {
    let out = play(&mut processor(effects), input);
    out.iter().zip(input).map(|(o, i)| o - i).collect()
}

/// Noise that is the same on both sides, with most of its energy low, as a
/// mono voice is.
fn voice(ms: usize, db: f32) -> Vec<f32> {
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let (mut low, mut rumble) = (0.0f64, 0.0f64);
    let mono: Vec<f64> = (0..ms * 48)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let x = (state >> 11) as f64 / (1u64 << 52) as f64 - 1.0;
            low += 0.2 * (x - low);
            rumble += 0.02 * (low - rumble);
            low - rumble
        })
        .collect();
    let rms = (mono.iter().map(|x| x * x).sum::<f64>() / mono.len() as f64).sqrt();
    let gain = 10f64.powf(f64::from(db) / 20.0) / rms;
    mono.iter().flat_map(|x| [(x * gain) as f32; 2]).collect()
}

fn silence(ms: usize) -> Vec<f32> {
    vec![0.0; ms * 96]
}

fn db(x: impl Iterator<Item = f32>) -> f64 {
    let (mut sum, mut count) = (0.0, 0usize);
    for x in x {
        sum += f64::from(x) * f64::from(x);
        count += 1;
    }
    10.0 * (sum / count.max(1) as f64).max(1e-30).log10()
}

fn level(x: &[f32]) -> f64 {
    db(x.iter().copied())
}

fn side(x: &[f32], side: usize) -> impl Iterator<Item = f32> + '_ {
    x.iter().skip(side).step_by(2).copied()
}

/// How it sounds from one speaker: the mean of both sides.
fn mono(x: &[f32]) -> impl Iterator<Item = f32> + '_ {
    x.as_chunks::<2>().0.iter().map(|f| 0.5 * (f[0] + f[1]))
}

#[test]
fn the_voice_passes_untouched_and_on_time() {
    let input = voice(900, -20.0);
    for kind in KINDS {
        // At no amount, not one bit changes.
        assert_eq!(play(&mut processor(vec![effect(kind, 0.0)]), &input), input);
        // At any amount, the voice is there at once and as it was: before the
        // first echo arrives there is nothing else.
        let out = play(&mut processor(vec![effect(kind, 100.0)]), &input);
        assert_eq!(out[..96 * 3], input[..96 * 3], "{kind:?}");
        assert_ne!(out, input);
        assert_eq!(
            chain(vec![effect(kind, 100.0)]).effect_latency_samples(RATE),
            0
        );
    }
}

#[test]
fn defaults_hardly_change_the_loudness() {
    let input = voice(4000, -20.0);
    let before = level(&input[96_000..]);
    for (kind, mix) in [
        (EffectKind::Reverb, 25.0),
        (EffectKind::Delay, 25.0),
        (EffectKind::Doubler, 35.0),
        (EffectKind::Saturation, 100.0),
    ] {
        let out = play(&mut processor(vec![effect(kind, mix)]), &input);
        let change = level(&out[96_000..]) - before;
        println!("{kind:?} at {mix}%: {change:+.2} dB");
        assert!(change.abs() < 1.0, "{kind:?}: {change:+.2} dB");
    }
}

#[test]
fn a_reverb_lasts_as_long_as_it_says() {
    let mut input = voice(1500, -20.0);
    input.extend(silence(3000));
    for style in [ReverbStyle::Plate, ReverbStyle::Hall, ReverbStyle::Room] {
        for decay_s in [0.8f32, 2.0, 5.0] {
            let config = ReverbConfig {
                style,
                decay_s,
                high_cut_hz: 20_000.0,
                pre_delay_ms: 0.0,
                ..Default::default()
            };
            let wet = added(vec![reverb(config, 100.0)], &input);
            // The slope over the first 25 dB or so after the voice stops.
            let window = 96 * 150;
            let from = 96 * 1600;
            let apart = (f64::from(decay_s) * 0.4 * 1000.0) as usize;
            let first = level(&wet[from..from + window]);
            let second = level(&wet[from + apart * 96..from + apart * 96 + window]);
            let measured = apart as f64 / 1000.0 * 60.0 / (first - second);
            assert!(
                (0.7..1.3).contains(&(measured / f64::from(decay_s))),
                "{style:?} at {decay_s} s lasts {measured:.2} s"
            );
        }
    }
}

#[test]
fn every_reverb_is_about_as_loud_as_the_voice_at_full_amount() {
    let input = voice(5000, -20.0);
    for style in [ReverbStyle::Plate, ReverbStyle::Hall, ReverbStyle::Room] {
        for decay_s in [0.6f32, 1.8, 4.0] {
            let config = ReverbConfig {
                style,
                decay_s,
                ..Default::default()
            };
            let wet = added(vec![reverb(config, 100.0)], &input);
            let change = level(&wet[96 * 3000..]) - level(&input[96 * 3000..]);
            assert!(
                change.abs() < 4.0,
                "{style:?} at {decay_s} s: {change:+.1} dB"
            );
        }
    }
}

#[test]
fn a_reverb_is_wide_and_its_lows_are_not() {
    let input = voice(3000, -20.0);
    let config = ReverbConfig {
        low_cut_hz: 20.0,
        ..Default::default()
    };
    let wet = added(vec![reverb(config, 100.0)], &input);
    let wet = &wet[96 * 1000..];
    // Sides with nothing in common lose 3 dB in mono; ones that cancel lose more.
    let lost = level(wet) - db(mono(wet));
    assert!((1.0..4.0).contains(&lost), "loses {lost:.1} dB in mono");
    // Twice, or what comes through from above decides the result.
    let mut low = [Filter::high_cut(90.0, RATE as f32); 2];
    let lows: Vec<f32> = wet
        .as_chunks::<2>()
        .0
        .iter()
        .flat_map(|frame| {
            let once = low[0].run(*frame);
            low[1].run(once)
        })
        .collect();
    println!(
        "in mono: all {lost:.2} dB, lows {:.2} dB",
        level(&lows) - db(mono(&lows))
    );
    let lost = level(&lows) - db(mono(&lows));
    assert!(lost < 0.6, "the lows lose {lost:.2} dB in mono");
}

use filter::Filter;

#[test]
fn a_tail_does_not_ring_on_a_note() {
    // The spectrum of a late tail: no line stands far above its surroundings.
    let mut input = voice(400, -20.0);
    input.extend(silence(1600));
    let config = ReverbConfig {
        decay_s: 3.0,
        high_cut_hz: 12_000.0,
        ..Default::default()
    };
    let wet = added(vec![reverb(config, 100.0)], &input);
    let tail: Vec<f32> = side(&wet[96 * 800..96 * 1800], 0).collect();
    let bins: Vec<f64> = (300..1500)
        .step_by(2)
        .map(|hz| {
            let (mut re, mut im) = (0.0, 0.0);
            for (index, x) in tail.iter().enumerate() {
                let window = 0.5 - 0.5 * (TAU * index as f64 / tail.len() as f64).cos();
                let (sin, cos) = (TAU * f64::from(hz) * index as f64 / 48_000.0).sin_cos();
                re += f64::from(*x) * window * cos;
                im += f64::from(*x) * window * sin;
            }
            re * re + im * im
        })
        .collect();
    // Against its surroundings of 200 Hz: a tail is not equally loud everywhere.
    let stands_out = (0..bins.len())
        .map(|index| {
            let near = &bins[index.saturating_sub(50)..(index + 50).min(bins.len())];
            10.0 * (bins[index] * near.len() as f64 / near.iter().sum::<f64>()).log10()
        })
        .fold(0.0, f64::max);
    println!("a note stands out by {stands_out:.1} dB");
    // Noise alone reaches about 8 to 10 dB over its mean this way.
    assert!(stands_out < 13.0, "a note stands out by {stands_out:.1} dB");
}

#[test]
fn echoes_come_when_they_should() {
    let mut input = silence(1500);
    input[0] = 1.0;
    input[1] = 1.0;
    let strongest = |wet: &[f32], from: usize, to: usize| {
        (from..to)
            .max_by(|a, b| {
                let size = |i: usize| wet[i * 2].abs().max(wet[i * 2 + 1].abs());
                size(*a).total_cmp(&size(*b))
            })
            .unwrap()
    };
    let wet = added(vec![delay(plain(), 100.0)], &input);
    assert!(strongest(&wet, 0, 72_000).abs_diff(4800) <= 2);

    // In step with a tempo.
    for (note, bpm, ms) in [
        (Note::DottedEighth, 120.0, 375.0),
        (Note::Quarter, 90.0, 666.667),
        (Note::EighthTriplet, 140.0, 142.857),
        // Three seconds do not fit, so it is halved.
        (Note::Half, 40.0, 1500.0),
    ] {
        let config = DelayConfig {
            note,
            bpm,
            ..plain()
        };
        assert!((config.echo_ms() - ms).abs() < 0.01, "{note:?}");
    }

    // Side to side: left first, then right.
    let config = DelayConfig {
        ping_pong: true,
        feedback: 60.0,
        ..plain()
    };
    let wet = added(vec![delay(config, 100.0)], &input);
    let near = |ms: usize, of: usize| {
        side(&wet[(ms - 5) * 96..(ms + 5) * 96], of).fold(0.0f32, |peak, x| peak.max(x.abs()))
    };
    assert!(near(100, 0) > near(100, 1) * 2.0);
    assert!(near(200, 1) > near(200, 0) * 2.0);
    assert!(near(300, 0) > near(300, 1) * 2.0);
}

#[test]
fn a_loop_at_its_most_never_runs_away() {
    for ping_pong in [false, true] {
        for drive in [0.0, 100.0] {
            let config = DelayConfig {
                time_ms: 50.0,
                feedback: 95.0,
                drive,
                ping_pong,
                duck_db: 0.0,
                ..Default::default()
            };
            let mut input = voice(8000, -6.0);
            input.extend(silence(8000));
            let wet = added(vec![delay(config, 100.0)], &input);
            let peak = wet.iter().fold(0.0f32, |peak, x| peak.max(x.abs()));
            assert!(peak < 16.0, "{peak}");
            let end = level(&wet[wet.len() - 9600..]);
            assert!(end < -60.0, "still {end:.0} dB after 8 s");
        }
    }
}

#[test]
fn echoes_step_back_for_the_voice_and_return_after_it() {
    let mut input = voice(2000, -16.0);
    input.extend(silence(1000));
    let wet = |duck_db| {
        let config = DelayConfig {
            duck_db,
            feedback: 70.0,
            ..plain()
        };
        added(vec![delay(config, 100.0)], &input)
    };
    let (open, ducked) = (wet(0.0), wet(12.0));
    let talking = 96 * 1000..96 * 1900;
    let change = level(&ducked[talking.clone()]) - level(&open[talking]);
    assert!((-13.0..-9.0).contains(&change), "{change:.1} dB");
    // Once the voice has been gone for a while they are as loud as without.
    let after = 96 * 2700..96 * 2900;
    let change = level(&ducked[after.clone()]) - level(&open[after]);
    assert!(change.abs() < 0.5, "{change:.1} dB");
}

#[test]
fn a_throw_echoes_only_what_is_thrown() {
    let input = voice(500, -20.0);
    let with = |throwing| {
        vec![delay(
            DelayConfig {
                throw: true,
                throwing,
                ..plain()
            },
            100.0,
        )]
    };
    let mut processor = processor(with(false));
    assert_eq!(play(&mut processor, &input), input);
    processor.replace(chain(with(true)).prepare(RATE).unwrap());
    play(&mut processor, &input);
    processor.replace(chain(with(false)).prepare(RATE).unwrap());
    // What was thrown still echoes after it closed, then it is silent again.
    let after = play(&mut processor, &silence(500));
    assert!(level(&after[..96 * 90]) > -30.0);
    assert!(level(&after[96 * 200..]) < -80.0);
}

#[test]
fn a_tail_goes_on_through_edits() {
    let gain = |db| EffectConfig {
        kind: EffectKind::Gain,
        gain_db: db,
        ..Default::default()
    };
    let gate = EffectConfig {
        kind: EffectKind::NoiseSuppression,
        ..Default::default()
    };
    let config = ReverbConfig {
        decay_s: 4.0,
        ..Default::default()
    };
    let space = || {
        vec![
            reverb(config, 50.0),
            delay(
                DelayConfig {
                    feedback: 80.0,
                    ..plain()
                },
                50.0,
            ),
        ]
    };
    // A new order and a new neighbour change the layout, so the whole chain
    // fades; a new value does not.
    let mut added = space();
    added.push(gate);
    let mut value = space();
    value[0].mix = 49.0;
    let mut turned = space();
    turned.reverse();
    for edited in [added, value, turned] {
        let mut left_alone = processor(space());
        let mut changed = processor(space());
        let start = voice(1000, -20.0);
        play(&mut left_alone, &start);
        play(&mut changed, &start);
        changed.replace(chain(edited).prepare(RATE).unwrap());
        let rest = silence(100);
        let (a, b) = (play(&mut left_alone, &rest), play(&mut changed, &rest));
        // From sample to sample it moves no faster than an untouched tail.
        let jump = |x: &[f32]| {
            x.windows(3)
                .map(|w| (w[2] - w[0]).abs())
                .fold(0.0, f32::max)
        };
        assert!(
            jump(&b) < jump(&a) * 1.5,
            "{} against {}",
            jump(&b),
            jump(&a)
        );
        let (a, b) = (level(&a[..960]), level(&b[..960]));
        assert!((a - b).abs() < 1.5, "from {a:.1} to {b:.1} dB");
    }
    // The gain before it is not a part of it.
    let mut processor = processor(vec![gain(0.0), reverb(config, 50.0)]);
    play(&mut processor, &voice(1000, -20.0));
    processor.replace(
        chain(vec![gain(6.0), reverb(config, 50.0)])
            .prepare(RATE)
            .unwrap(),
    );
    assert!(level(&play(&mut processor, &silence(50))) > -45.0);
}

#[test]
fn next_to_each_other_they_can_both_hear_the_voice() {
    // An echo at 100 ms into a reverb: in a row there is a tail after the
    // echo; side by side the reverb only follows the voice.
    let mut input = voice(20, -10.0);
    input.extend(silence(600));
    let space = |parallel| {
        let mut second = reverb(
            ReverbConfig {
                decay_s: 0.2,
                pre_delay_ms: 0.0,
                ..Default::default()
            },
            100.0,
        );
        second.parallel = parallel;
        let mut off = effect(EffectKind::Gain, 100.0);
        off.enabled = false;
        // One that is off between them changes nothing.
        vec![delay(plain(), 100.0), off, second]
    };
    let after = |parallel| level(&added(space(parallel), &input)[96 * 150..96 * 200]);
    assert!(
        after(false) > after(true) + 12.0,
        "{} {}",
        after(false),
        after(true)
    );
    // And side by side the order does not matter.
    let mut first = space(true);
    first[0].parallel = true;
    let mut turned = first.clone();
    turned.swap(0, 2);
    let (a, b) = (added(first, &input), added(turned, &input));
    assert!(a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 1e-6));
}

#[test]
fn the_doubler_is_in_tune_with_itself_and_holds_in_mono() {
    let hz = 440.0;
    let tone: Vec<f32> = (0..RATE as usize * 4)
        .flat_map(|i| [(0.2 * (TAU * hz * i as f64 / f64::from(RATE)).sin()) as f32; 2])
        .collect();
    let wet = added(vec![effect(EffectKind::Doubler, 100.0)], &tone);
    // Each side counts its own cycles: one sharp, one flat, by 8 cents.
    for (of, sign) in [(0, 1.0), (1, -1.0)] {
        let samples: Vec<f32> = side(&wet[96_000..], of).collect();
        let rises: Vec<usize> = (1..samples.len())
            .filter(|i| samples[i - 1] < 0.0 && samples[*i] >= 0.0)
            .collect();
        // Splices move by whole periods, so count between them: the median.
        let mut periods: Vec<f64> = rises
            .windows(41)
            .map(|w| (w[40] - w[0]) as f64 / 40.0)
            .collect();
        periods.sort_by(f64::total_cmp);
        let measured = f64::from(RATE) / periods[periods.len() / 2];
        let cents = 1200.0 * (measured / hz).log2();
        assert!(
            (cents - sign * 8.0).abs() < 2.0,
            "side {of}: {cents:+.1} cents"
        );
    }
    // From one speaker a doubled voice is neither thinner nor much louder.
    let input = voice(4000, -20.0);
    for mix in [35.0, 60.0, 100.0] {
        let out = play(
            &mut processor(vec![effect(EffectKind::Doubler, mix)]),
            &input,
        );
        let change = db(mono(&out[96_000..])) - db(mono(&input[96_000..]));
        println!("doubler at {mix}% in mono: {change:+.2} dB");
        assert!((-0.5..3.0).contains(&change), "{change:+.2} dB at {mix}%");
    }
}

#[test]
fn a_broken_sample_does_not_stay_in_the_tail() {
    let mut effects: Vec<_> = KINDS.map(|kind| effect(kind, 50.0)).to_vec();
    effects.push(effect(EffectKind::Saturation, 100.0));
    let mut processor = processor(effects);
    let mut input = voice(100, -20.0);
    input[100] = f32::NAN;
    input[101] = f32::INFINITY;
    play(&mut processor, &input);
    let out = play(&mut processor, &voice(200, -20.0));
    assert!(out.iter().all(|x| x.is_finite() && x.abs() < 4.0));
}

#[test]
fn dragging_a_control_makes_no_clicks() {
    let tone: Vec<f32> = (0..RATE as usize)
        .flat_map(|i| [(0.2 * (TAU * 220.0 * i as f64 / f64::from(RATE)).sin()) as f32; 2])
        .collect();
    let jump = |x: &[f32]| {
        // The second difference: small for a tone, large for a corner.
        x.windows(5)
            .map(|w| (w[4] - 2.0 * w[2] + w[0]).abs())
            .fold(0.0, f32::max)
    };
    for kind in KINDS {
        let still = jump(&added(vec![effect(kind, 50.0)], &tone)[48_000..]);
        let mut processor = processor(vec![effect(kind, 50.0)]);
        let mut out = tone.clone();
        for (index, block) in out.chunks_mut(960).enumerate() {
            if index > 40 && processor.can_update() {
                let by = index as f32;
                let mut edit = effect(kind, 50.0 - by * 0.2);
                edit.reverb = Some(ReverbConfig {
                    size: 50.0 + by * 0.4,
                    decay_s: 1.0 + by * 0.02,
                    pre_delay_ms: by,
                    high_cut_hz: 4000.0 + by * 40.0,
                    ..Default::default()
                });
                edit.delay = Some(DelayConfig {
                    time_ms: 200.0 + by,
                    feedback: 30.0 + by * 0.3,
                    ping_pong: index > 70,
                    ..Default::default()
                });
                edit.doubler = Some(DoublerConfig {
                    cents: 8.0 + by * 0.1,
                    spacing_ms: 12.0 + by * 0.1,
                    ..Default::default()
                });
                processor.replace(chain(vec![edit]).prepare(RATE).unwrap());
            }
            processor.process(block);
        }
        let wet: Vec<f32> = out.iter().zip(&tone).map(|(o, i)| o - i).collect();
        let moving = jump(&wet[48_000..]);
        assert!(
            moving < still.max(0.0004) * 6.0,
            "{kind:?}: {moving} against {still}"
        );
    }
}

#[test]
fn settings_out_of_range_never_reach_the_audio() {
    for effect in [
        reverb(
            ReverbConfig {
                decay_s: 0.0,
                ..Default::default()
            },
            50.0,
        ),
        delay(
            DelayConfig {
                feedback: 120.0,
                ..Default::default()
            },
            50.0,
        ),
        delay(
            DelayConfig {
                bpm: f32::NAN,
                ..Default::default()
            },
            50.0,
        ),
    ] {
        assert!(chain(vec![effect]).prepare(RATE).is_err());
    }
    // Chains from before these existed read and write as they did.
    let old = serde_json::to_value(EffectConfig::default()).unwrap();
    for name in [
        "reverb",
        "delay",
        "doubler",
        "saturation",
        "parallel",
        "character",
    ] {
        assert!(old.get(name).is_none(), "{name}");
    }
}
