mod common;
use common::*;
use yap_tune::{ALL_NOTES, Settings, State, Tuner, Version};

const A_MINOR: u16 = 0b1010_1011_0101;

fn robot() -> Settings {
    Settings {
        speed_ms: 0.0,
        ..Settings::default()
    }
}

fn tuner(rate: f64, settings: Settings) -> Tuner {
    let mut tuner = Tuner::new(rate as u32, Version::Quick);
    tuner.set(settings);
    tuner
}

#[test]
fn an_off_note_comes_out_on_the_note_at_every_rate_and_pitch() {
    for rate in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
        for sung in [40.4, 45.7, 52.35, 57.6, 64.3, 69.65, 76.4, 81.3] {
            for vowel in 0..3 {
                let voice = sing(rate, 0.7, vowel, |_| sung);
                let out = tuned(&mut tuner(rate, robot()), &voice, 64);
                let target = f64::from(sung as f32).round();
                let heard = listen(&out, rate, 0.4, target);
                assert!(
                    (heard - target).abs() < 0.06,
                    "{rate} Hz, vowel {vowel}: sang {sung}, heard {heard:.3}, not {target}"
                );
            }
        }
    }
}

#[test]
fn the_block_size_does_not_change_a_sample() {
    let voice = sing(48_000.0, 0.5, 0, |t| 57.4 + 3.0 * t);
    let whole = tuned(&mut tuner(48_000.0, robot()), &voice, 480);
    for block in [1, 7, 8, 64, 4096] {
        assert_eq!(whole, tuned(&mut tuner(48_000.0, robot()), &voice, block));
    }
}

#[test]
fn interleaved_and_planar_agree() {
    let voice = sing(48_000.0, 0.3, 0, |_| 57.4);
    let mono = tuned(&mut tuner(48_000.0, robot()), &voice, 64);
    let mut stereo: Vec<f32> = voice.iter().flat_map(|x| [*x, *x]).collect();
    tuner(48_000.0, robot()).process_interleaved(&mut stereo);
    for (mono, stereo) in mono.iter().zip(stereo.as_chunks::<2>().0) {
        assert_eq!([*mono; 2], *stereo);
    }
}

#[test]
fn notes_that_are_left_out_are_never_sung() {
    // C sharp in A minor goes to C or D; it stays with the nearer one.
    let settings = Settings {
        notes: A_MINOR,
        ..robot()
    };
    let voice = sing(48_000.0, 0.6, 0, |_| 61.2);
    let out = tuned(&mut tuner(48_000.0, settings), &voice, 8);
    let heard = listen(&out, 48_000.0, 0.4, 62.0);
    assert!((heard - 62.0).abs() < 0.06, "{heard}");
}

#[test]
fn a_note_let_through_stays_as_sung() {
    let settings = Settings {
        notes: ALL_NOTES & !(1 << 9),
        through: 1 << 9,
        ..robot()
    };
    let voice = sing(48_000.0, 0.6, 0, |_| 57.3);
    let mut tuner = tuner(48_000.0, settings);
    let out = tuned(&mut tuner, &voice, 8);
    assert_eq!(tuner.reading().state, State::Through);
    let heard = listen(&out, 48_000.0, 0.4, 57.3);
    assert!((heard - 57.3).abs() < 0.08, "{heard}");
}

#[test]
fn amount_goes_part_of_the_way_and_none_is_none() {
    let voice = sing(48_000.0, 0.6, 0, |_| 57.4);
    for (amount, expected) in [(0.0, 57.4), (0.5, 57.2), (1.0, 57.0)] {
        let settings = Settings { amount, ..robot() };
        let out = tuned(&mut tuner(48_000.0, settings), &voice, 8);
        let heard = listen(&out, 48_000.0, 0.4, 57.2);
        assert!((heard - expected).abs() < 0.06, "{amount}: {heard}");
    }
    // With no note to pull to, nothing is pulled.
    let none = Settings {
        notes: 0,
        ..robot()
    };
    let out = tuned(&mut tuner(48_000.0, none), &voice, 8);
    assert!((listen(&out, 48_000.0, 0.4, 57.4) - 57.4).abs() < 0.06);
}

#[test]
fn speed_is_how_long_it_takes() {
    let voice = sing(48_000.0, 1.0, 0, |_| 57.45);
    for speed_ms in [12.0, 60.0, 200.0] {
        let mut tuner = tuner(
            48_000.0,
            Settings {
                speed_ms,
                ..Settings::default()
            },
        );
        let mut on = None;
        let mut there = None;
        for (at, block) in voice.chunks(48).enumerate() {
            tuned(&mut tuner, block, 48);
            let reading = tuner.reading();
            if reading.state == State::Tuned {
                on.get_or_insert(at);
                if (reading.heard - 57.0).abs() < 0.07 {
                    there.get_or_insert(at);
                }
            }
        }
        let took = (there.unwrap() - on.unwrap()) as f32;
        assert!(
            (took - speed_ms).abs() < speed_ms * 0.35 + 3.0,
            "{speed_ms} ms took {took} ms"
        );
    }
}

#[test]
fn silence_breath_and_clicks_pass_with_only_the_fixed_delay() {
    let mut rng = Rng(42);
    let mut sound = vec![0.0f32; 48_000];
    // An S, then clicks in silence.
    for sample in &mut sound[4800..14_400] {
        *sample = (rng.next() * 0.2) as f32;
    }
    for at in (20_000..48_000).step_by(3000) {
        sound[at] = 0.9;
    }
    let out = tuned(&mut tuner(48_000.0, robot()), &sound, 8);
    let late = Tuner::fixed_delay(48_000, Version::Quick) as usize;
    assert!(late <= 24);
    for (i, sample) in sound[..sound.len() - late].iter().enumerate() {
        assert!((out[i + late] - sample).abs() < 1e-4, "at {i}");
    }
}

#[test]
fn a_word_after_a_note_starts_on_time() {
    // A corrected note leaves the reading late; the next word must not be.
    let mut sound = sing(48_000.0, 0.5, 0, |t| if t < 0.45 { 45.4 } else { f64::NAN });
    sound.resize(28_000, 0.0);
    sound[27_000] = 0.9;
    let out = tuned(&mut tuner(48_000.0, robot()), &sound, 8);
    let late = Tuner::fixed_delay(48_000, Version::Quick) as usize;
    assert!((out[27_000 + late] - 0.9).abs() < 1e-3);
}

#[test]
fn it_is_never_later_than_a_period() {
    for sung in [40.4, 45.6, 57.4, 69.6] {
        let voice = sing(48_000.0, 1.0, 0, |_| sung);
        let mut tuner = tuner(48_000.0, robot());
        let most = 1000.0 / hz(sung) * 1.08 + 0.2;
        for block in voice.chunks(8) {
            tuned(&mut tuner, block, 8);
            let late = f64::from(tuner.reading().delay_ms);
            assert!(late <= most, "{late} ms at {sung}, a period is {most}");
        }
    }
}

#[test]
fn a_vibrato_between_two_notes_does_not_flicker() {
    // Centred on A with 60 cents either way: it crosses into both neighbours.
    let voice = sing(48_000.0, 1.5, 0, |t| {
        57.0 + 0.6 * (std::f64::consts::TAU * 5.5 * t).sin()
    });
    let mut tuner = tuner(48_000.0, robot());
    let mut notes = Vec::new();
    for block in voice.chunks(48) {
        tuned(&mut tuner, block, 48);
        let reading = tuner.reading();
        if reading.state == State::Tuned && notes.last() != Some(&reading.note) {
            notes.push(reading.note);
        }
    }
    assert_eq!(notes, [57]);
}

#[test]
fn moving_a_voice_adds_no_click() {
    for (vowel, sung) in [(0, 45.45), (1, 57.4), (2, 64.55)] {
        let voice = sing(48_000.0, 1.0, vowel, |_| sung);
        let out = tuned(&mut tuner(48_000.0, robot()), &voice, 64);
        let (before, after) = (roughest(&voice), roughest(&out));
        assert!(after < before * 1.15, "{sung}: {before} became {after}");
    }
}

#[test]
fn nonsense_in_never_gives_nonsense_out() {
    let mut rng = Rng(7);
    let mut tuner = Tuner::new(48_000, Version::Quick);
    for round in 0..400 {
        tuner.set(Settings {
            speed_ms: [f32::NAN, -5.0, 1e9, 3.0][round % 4],
            amount: [f32::INFINITY, 0.5, -1.0, 1.0][round / 4 % 4],
            notes: (rng.next() * 65_535.0) as u16,
            through: (rng.next() * 65_535.0) as u16,
            reference_hz: [440.0, f32::NAN, 0.0, 1e20][round / 16 % 4],
        });
        let mut block: Vec<f32> = (0..200)
            .map(|i| match (round + i) % 97 {
                0 => f32::NAN,
                1 => f32::INFINITY,
                2 => -1e30,
                3 => 1e-42,
                n if n < 50 => (rng.next() * 4.0) as f32,
                n => (n as f32 * 0.13).sin(),
            })
            .collect();
        tuner.process(&mut block, None);
        assert!(block.iter().all(|x| x.is_finite() && x.abs() < 1e3));
    }
}

#[test]
fn with_no_amount_every_sample_passes_as_it_was() {
    let mut rng = Rng(7);
    let voice = sing(48_000.0, 2.0, 0, |t| {
        if t % 0.4 < 0.1 { f64::NAN } else { 50.3 + t }
    });
    let sound: Vec<f32> = voice.iter().map(|s| s + 0.1 * rng.next() as f32).collect();
    let mut tuner = Tuner::new(48_000, Version::Quick);
    tuner.set(Settings {
        amount: 0.0,
        speed_ms: 0.0,
        ..Settings::default()
    });
    let mut out = sound.clone();
    for block in out.chunks_mut(480) {
        tuner.process(block, None);
    }
    let late = Tuner::fixed_delay(48_000, Version::Quick) as usize;
    let worst = out[late..]
        .iter()
        .zip(&sound)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    assert!(worst < 1e-6, "{worst}");
}

/// Takes about 15 seconds: `cargo test --release -- --ignored`.
#[test]
#[ignore]
fn an_hour_of_singing_ends_as_it_began() {
    let rate = 48_000.0;
    let voice = sing(rate, 60.0, 0, |t| {
        if t % 2.5 < 0.3 || t > 59.5 {
            f64::NAN
        } else {
            45.0 + ((t / 2.5) as i32 * 7 % 24) as f64 + 0.4 * (t * 34.0).sin()
        }
    });
    let mut tuner = tuner(rate, robot());
    let (mut first, mut worst) = (None, 0.0f32);
    for _ in 0..60 {
        let out = tuned(&mut tuner, &voice, 64);
        assert!(out.iter().all(|s| s.is_finite()));
        worst = worst.max(roughest(&out));
        first.get_or_insert(roughest(&out));
        assert!(tuner.reading().delay_ms < 1000.0 / 65.0 + 1.0);
    }
    let first = first.unwrap();
    println!(
        "sung {} first minute {first} worst {worst}",
        roughest(&voice)
    );
    assert!(worst <= first * 1.05, "{first} became {worst}");
}
