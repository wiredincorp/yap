//! The version others hear: 20 ms later, and surer.

mod common;
use common::*;
use yap_tune::{Settings, State, Tuner, Version};

fn tuner(rate: f64, version: Version, amount: f32) -> Tuner {
    let mut tuner = Tuner::new(rate as u32, version);
    tuner.set(Settings {
        speed_ms: 0.0,
        amount,
        ..Settings::default()
    });
    tuner
}

fn late(rate: f64) -> usize {
    Tuner::fixed_delay(rate as u32, Version::Careful) as usize
}

#[test]
fn it_is_on_the_note_at_every_rate_and_pitch() {
    for rate in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
        assert_eq!(late(rate), (rate * 0.02) as usize);
        for sung in [40.4, 52.35, 64.3, 76.4, 81.3] {
            let voice = sing(rate, 0.7, 0, |_| sung);
            let out = tuned(&mut tuner(rate, Version::Careful, 1.0), &voice, 64);
            let target = f64::from(sung as f32).round();
            let heard = listen(&out, rate, 0.4, target);
            assert!((heard - target).abs() < 0.06, "{rate}, {sung}: {heard}");
        }
    }
}

#[test]
fn the_block_size_does_not_change_a_sample() {
    let voice = sing(48_000.0, 0.5, 0, |t| 57.4 + 3.0 * t);
    let run = |block| tuned(&mut tuner(48_000.0, Version::Careful, 1.0), &voice, block);
    let whole = run(480);
    for block in [1, 7, 8, 4096] {
        assert_eq!(whole, run(block));
    }
}

#[test]
fn with_no_amount_every_sample_is_only_late() {
    for rate in [44_100.0, 48_000.0, 96_000.0] {
        let voice = sing(rate, 0.6, 1, |t| if t < 0.4 { 45.3 } else { f64::NAN });
        let out = tuned(&mut tuner(rate, Version::Careful, 0.0), &voice, 64);
        assert_eq!(out[late(rate)..], voice[..voice.len() - late(rate)]);
    }
}

/// Milliseconds of a note that play as sung or on a wrong note.
fn wrong(version: Version, note: f64) -> f64 {
    let voice = sing(48_000.0, 0.5, 0, |t| {
        if t < 0.1 { f64::NAN } else { note + 0.4 }
    });
    let mut tuner = tuner(48_000.0, version, 1.0);
    let mut wrong = 0.0;
    for (index, block) in voice.chunks(12).enumerate() {
        tuned(&mut tuner, block, 12);
        let reading = tuner.reading();
        let plays = index as f64 * 0.25 - f64::from(reading.delay_ms);
        if (100.0..400.0).contains(&plays)
            && (reading.state != State::Tuned || (f64::from(reading.heard) - note).abs() > 0.1)
        {
            wrong += 0.25;
        }
    }
    wrong
}

#[test]
fn a_note_is_right_from_its_first_cycle() {
    for note in [43.0, 48.0, 55.0, 64.0, 74.0] {
        let (quick, careful) = (wrong(Version::Quick, note), wrong(Version::Careful, note));
        assert!(careful <= 2.5, "{note}: {careful} ms");
        assert!(
            careful < quick * 0.4,
            "{note}: {careful} against {quick} ms"
        );
    }
}

#[test]
fn it_stays_within_half_a_period_of_its_delay() {
    for sung in [40.4, 57.4, 69.6] {
        let voice = sing(48_000.0, 0.6, 0, |_| sung);
        let mut tuner = tuner(48_000.0, Version::Careful, 1.0);
        let most = 500.0 / hz(sung) * 1.1 + 0.4;
        for block in voice.chunks(8) {
            tuned(&mut tuner, block, 8);
            let off = f64::from(tuner.reading().delay_ms) - 20.0;
            assert!(off.abs() <= most, "{off} ms at {sung}, allowed {most}");
        }
    }
}

#[test]
fn it_adds_no_click_to_notes_words_and_pauses() {
    for vowel in 0..3 {
        let voice = sing(48_000.0, 2.0, vowel, |t| match (t * 5.0) as usize % 4 {
            0 => 45.4,
            1 => 48.6 + (t * 34.0).sin() * 0.5,
            2 => f64::NAN,
            _ => 57.45,
        });
        let out = tuned(&mut tuner(48_000.0, Version::Careful, 1.0), &voice, 64);
        assert!(roughest(&out) < roughest(&voice) * 1.2);
    }
}

#[test]
fn nonsense_in_never_gives_nonsense_out() {
    let mut rng = Rng(11);
    let mut tuner = tuner(48_000.0, Version::Careful, 1.0);
    for round in 0..300 {
        let mut block: Vec<f32> = (0..200)
            .map(|i| match (round + i) % 97 {
                0 => f32::NAN,
                1 => f32::INFINITY,
                2 => -1e30,
                n if n < 50 => (rng.next() * 4.0) as f32,
                n => (n as f32 * 0.13).sin(),
            })
            .collect();
        tuner.process(&mut block, None);
        assert!(block.iter().all(|x| x.is_finite() && x.abs() < 1e3));
    }
}
