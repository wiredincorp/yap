//! "Talk for 5 seconds": measures how loud the microphone is while someone
//! talks, for the app's gain hint (roadmap F2).
//!
//! Control-plane only. The controller already takes the input peak every
//! meter tick (about 50 ms) for the shared meters; a check keeps those same
//! window peaks for a few seconds and then summarizes them. Nothing is added
//! to the audio thread. The engine only measures: the app turns the result
//! into a suggestion, and nothing here changes a level.

use serde::Serialize;
use std::time::Duration;
use tokio::time::Instant;

/// How long a check listens.
pub const LEVEL_CHECK_SPAN: Duration = Duration::from_secs(5);

/// How long past the span a check waits for its last meter tick before it
/// finishes with what it has.
const LEVEL_CHECK_GRACE: Duration = Duration::from_secs(1);

/// Window peaks kept per check: 5 s at the 50 ms meter tick, with room for
/// ticks that come early. Later ones are ignored, so the buffer stays bounded.
const MAX_WINDOWS: usize = 200;

/// Quieter than this, in dBFS, is treated as no sound at all.
const SILENCE_DB: f32 = -100.0;

/// Windows above the room's own level by this much count as talking.
const VOICE_ABOVE_FLOOR_DB: f32 = 10.0;

/// Windows within this much of the loudest also count, so a check of
/// unbroken talking (no quiet floor to measure) still finds the voice.
const VOICE_BELOW_LOUDEST_DB: f32 = 15.0;

/// Nothing quieter than this is ever taken for a voice.
const VOICE_MIN_DB: f32 = -60.0;

/// At least this much talking, in windows (about half a second), before a
/// level is reported.
const MIN_VOICED_WINDOWS: usize = 10;

/// What a level check found, or how far along it is.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LevelReading {
    /// Still listening.
    pub measuring: bool,
    /// 0 to 1 while listening; 1 once done.
    pub progress: f32,
    /// Milliseconds of audio that counted as talking.
    pub voiced_ms: u32,
    /// The typical peak while talking (the median of the talking windows'
    /// peaks), in dBFS. `None` when too little talking was heard.
    pub speech_peak_db: Option<f32>,
    /// The loudest peak heard, in dBFS.
    pub loudest_db: Option<f32>,
    /// The room between words (the quietest tenth of the windows), in dBFS.
    pub floor_db: Option<f32>,
    /// Why the check ended early, such as audio stopping.
    pub error: Option<String>,
}

/// One check in progress, or the last one's result.
#[derive(Debug, Default)]
pub struct LevelCheck {
    started: Option<Instant>,
    /// Window peaks in dBFS.
    peaks: Vec<f32>,
    last: Option<LevelReading>,
}

impl LevelCheck {
    /// Starts listening again from now, dropping any earlier result.
    pub fn start(&mut self, now: Instant) {
        self.peaks.clear();
        self.peaks.reserve(MAX_WINDOWS);
        self.started = Some(now);
        self.last = None;
    }

    pub fn is_measuring(&self) -> bool {
        self.started.is_some()
    }

    /// Takes one window's input peak (linear, as the meters carry it).
    pub fn observe(&mut self, peak: f32, now: Instant) {
        let Some(started) = self.started else { return };
        if self.peaks.len() < MAX_WINDOWS {
            self.peaks.push(to_db(peak));
        }
        if now.duration_since(started) >= LEVEL_CHECK_SPAN {
            self.started = None;
            self.last = Some(summarize(&self.peaks));
        }
    }

    /// Finishes a check whose meter ticks stopped coming (a stalled stream) with
    /// what it heard, so it never stays "measuring" for good.
    pub fn expire(&mut self, now: Instant) {
        let Some(started) = self.started else { return };
        if now.duration_since(started) >= LEVEL_CHECK_SPAN + LEVEL_CHECK_GRACE {
            self.started = None;
            self.last = Some(summarize(&self.peaks));
        }
    }

    /// Ends a check that is listening, as when audio stops.
    pub fn abandon(&mut self, why: &str) {
        if self.started.take().is_some() {
            self.last = Some(LevelReading {
                error: Some(why.to_owned()),
                ..LevelReading::default()
            });
        }
    }

    /// Where the check is now.
    pub fn reading(&self, now: Instant) -> LevelReading {
        match (self.started, &self.last) {
            (Some(started), _) => LevelReading {
                measuring: true,
                progress: (now.duration_since(started).as_secs_f32()
                    / LEVEL_CHECK_SPAN.as_secs_f32())
                .min(0.99),
                ..LevelReading::default()
            },
            (None, Some(last)) => last.clone(),
            (None, None) => LevelReading::default(),
        }
    }
}

fn to_db(peak: f32) -> f32 {
    if peak.is_finite() && peak > 0.0 {
        (20.0 * peak.log10()).max(SILENCE_DB)
    } else {
        SILENCE_DB
    }
}

/// Picks the talking out of a check's window peaks (in dBFS) and says how
/// loud it was.
pub fn summarize(peaks_db: &[f32]) -> LevelReading {
    let mut done = LevelReading {
        progress: 1.0,
        ..LevelReading::default()
    };
    if peaks_db.is_empty() {
        return done;
    }
    let mut sorted = peaks_db.to_vec();
    sorted.sort_by(f32::total_cmp);
    let floor = sorted[(sorted.len() - 1) / 10];
    let loudest = sorted[sorted.len() - 1];
    done.floor_db = Some(floor);
    done.loudest_db = Some(loudest);
    let threshold = (floor + VOICE_ABOVE_FLOOR_DB)
        .min(loudest - VOICE_BELOW_LOUDEST_DB)
        .max(VOICE_MIN_DB);
    let voiced = &sorted[sorted.partition_point(|&db| db < threshold)..];
    let window_ms = LEVEL_CHECK_SPAN.as_millis() as usize / peaks_db.len().max(1);
    done.voiced_ms = (voiced.len() * window_ms).min(u32::MAX as usize) as u32;
    if loudest > VOICE_MIN_DB && voiced.len() >= MIN_VOICED_WINDOWS {
        done.speech_peak_db = Some(voiced[voiced.len() / 2]);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db(value: f32) -> f32 {
        10f32.powf(value / 20.0)
    }

    /// Talking at `speech` dBFS in bursts, with `room` between words.
    fn talk(speech: f32, room: f32) -> Vec<f32> {
        (0..100)
            .map(|i| match i % 10 {
                0..=2 => room,
                3 => speech + 4.0,
                4 => speech - 4.0,
                _ => speech,
            })
            .collect()
    }

    #[test]
    fn talking_is_measured_and_the_room_between_words_is_not() {
        let reading = summarize(&talk(-24.0, -55.0));
        assert_eq!(reading.speech_peak_db, Some(-24.0));
        assert_eq!(reading.loudest_db, Some(-20.0));
        assert_eq!(reading.floor_db, Some(-55.0));
        assert_eq!(reading.voiced_ms, 3_500);
        assert!(!reading.measuring);
        assert_eq!(reading.progress, 1.0);
    }

    #[test]
    fn a_noisy_room_does_not_drag_the_level_down() {
        let reading = summarize(&talk(-12.0, -35.0));
        assert_eq!(reading.speech_peak_db, Some(-12.0));
    }

    #[test]
    fn unbroken_talking_is_still_found() {
        let peaks: Vec<f32> = (0..100).map(|i| -18.0 + (i % 5) as f32).collect();
        let reading = summarize(&peaks);
        assert_eq!(reading.speech_peak_db, Some(-16.0));
    }

    #[test]
    fn silence_or_a_single_click_is_not_a_voice() {
        assert_eq!(summarize(&[SILENCE_DB; 100]).speech_peak_db, None);
        let mut click = vec![-70.0; 100];
        click[50] = -6.0;
        click[51] = -10.0;
        let reading = summarize(&click);
        assert_eq!(reading.speech_peak_db, None);
        assert_eq!(reading.loudest_db, Some(-6.0));
        assert_eq!(summarize(&[]).speech_peak_db, None);
    }

    #[test]
    fn a_very_quiet_mic_reports_nothing_rather_than_a_guess() {
        assert_eq!(summarize(&talk(-66.0, -90.0)).speech_peak_db, None);
    }

    #[test]
    fn a_check_listens_for_five_seconds_then_holds_its_result() {
        let start = Instant::now();
        let mut check = LevelCheck::default();
        assert_eq!(check.reading(start), LevelReading::default());
        check.observe(db(-20.0), start);
        assert!(!check.is_measuring(), "nothing is kept before a start");
        check.start(start);
        let tick = Duration::from_millis(50);
        let peaks = talk(-20.0, -60.0);
        for (i, peak) in peaks.iter().enumerate() {
            let now = start + tick * (i as u32);
            let reading = check.reading(now);
            assert!(reading.measuring);
            assert!((0.0..1.0).contains(&reading.progress));
            check.observe(db(*peak), now + tick);
        }
        assert!(!check.is_measuring());
        let done = check.reading(start + LEVEL_CHECK_SPAN * 2);
        assert!(!done.measuring);
        let speech = done.speech_peak_db.unwrap();
        assert!((speech + 20.0).abs() < 0.01, "{speech}");
        // Later peaks do not change a finished result.
        check.observe(1.0, start + LEVEL_CHECK_SPAN * 3);
        assert_eq!(check.reading(start + LEVEL_CHECK_SPAN * 3), done);
    }

    #[test]
    fn stopping_audio_ends_a_check_with_a_reason() {
        let start = Instant::now();
        let mut check = LevelCheck::default();
        check.abandon("audio stopped");
        assert_eq!(check.reading(start).error, None, "nothing to end");
        check.start(start);
        check.observe(db(-20.0), start + Duration::from_millis(50));
        check.abandon("audio stopped");
        let reading = check.reading(start + Duration::from_secs(1));
        assert!(!reading.measuring);
        assert_eq!(reading.error.as_deref(), Some("audio stopped"));
        assert_eq!(reading.speech_peak_db, None);
    }

    #[test]
    fn a_check_whose_ticks_stop_still_finishes() {
        let start = Instant::now();
        let mut check = LevelCheck::default();
        check.start(start);
        for i in 0..40u32 {
            check.observe(db(-20.0), start + Duration::from_millis(50) * i);
        }
        check.expire(start + LEVEL_CHECK_SPAN);
        assert!(check.is_measuring(), "still inside the grace period");
        check.expire(start + LEVEL_CHECK_SPAN + LEVEL_CHECK_GRACE);
        assert!(!check.is_measuring());
        let reading = check.reading(start + LEVEL_CHECK_SPAN * 2);
        assert_eq!(reading.progress, 1.0);
        assert!(reading.speech_peak_db.is_some(), "{reading:?}");
    }

    #[test]
    fn the_window_buffer_is_bounded() {
        let start = Instant::now();
        let mut check = LevelCheck::default();
        check.start(start);
        for _ in 0..10_000 {
            check.observe(db(-20.0), start);
        }
        assert_eq!(check.peaks.len(), MAX_WINDOWS);
    }

    #[test]
    fn odd_peaks_read_as_silence() {
        assert_eq!(to_db(0.0), SILENCE_DB);
        assert_eq!(to_db(f32::NAN), SILENCE_DB);
        assert_eq!(to_db(-1.0), SILENCE_DB);
        assert!((to_db(1.0)).abs() < 1e-6);
    }
}
