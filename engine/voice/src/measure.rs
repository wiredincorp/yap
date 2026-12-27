//! Measures a recording: loudness (ITU-R BS.1770-5 / EBU R 128), true peak,
//! clipping, pitch, tone, S sounds, background noise and dynamics.
//!
//! The same samples always give the same numbers. What could not be measured
//! is `None`, and each finding says how sure it is.

use realfft::RealFftPlanner;
use serde::Serialize;

use crate::{Clip, db, tenth};

/// Below this there is nothing to measure.
const SILENCE_DB: f64 = -90.0;
const FRAME_S: f64 = 0.05;

/// The parts of the spectrum a voice is judged by, in Hz.
pub const BANDS: [(&str, f64, f64); 8] = [
    ("rumble", 20.0, 80.0),
    ("low", 80.0, 250.0),
    ("lowMid", 250.0, 500.0),
    ("mid", 500.0, 2000.0),
    ("presence", 2000.0, 5000.0),
    ("sibilance", 5000.0, 9000.0),
    ("air", 9000.0, 16_000.0),
    ("top", 16_000.0, 20_000.0),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Confidence {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Analysis {
    pub duration_s: f64,
    pub sample_rate: u32,
    /// Both sides are the same, as from one microphone.
    pub mono: bool,
    pub level: Level,
    pub clipping: Clipping,
    pub noise: Noise,
    pub dynamics: Dynamics,
    pub pitch: Pitch,
    /// Each band's level against the whole voice, in dB.
    pub tone: Vec<Band>,
    pub sibilance: Sibilance,
    /// What stands out, worst first.
    pub findings: Vec<Finding>,
    pub not_measured: &'static [&'static str],
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Level {
    /// `None` when it is silent.
    pub integrated_lufs: Option<f64>,
    pub loudest_moment_lufs: Option<f64>,
    pub loudness_range_lu: Option<f64>,
    pub true_peak_dbtp: f64,
    pub sample_peak_dbfs: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Clipping {
    /// Places where the wave is cut flat.
    pub places: usize,
    pub samples: usize,
    pub percent: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Noise {
    /// Level in the pauses.
    pub floor_dbfs: Option<f64>,
    /// How far the voice stands above it.
    pub voice_above_floor_db: Option<f64>,
    /// Low without pauses to listen to.
    pub confidence: Confidence,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dynamics {
    /// Typical level while there is a voice.
    pub voice_dbfs: Option<f64>,
    /// From the quieter to the louder moments of it.
    pub spread_db: Option<f64>,
    pub crest_db: Option<f64>,
    pub voice_percent: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pitch {
    pub median_hz: Option<f64>,
    pub low_hz: Option<f64>,
    pub high_hz: Option<f64>,
    pub note: Option<String>,
    /// Share of the voice that had a clear pitch.
    pub voiced_percent: f64,
    pub confidence: Confidence,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Band {
    pub name: &'static str,
    pub from_hz: f64,
    pub to_hz: f64,
    pub db: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sibilance {
    /// Share of the voice that is an S, SH or T.
    pub percent: f64,
    /// Those sounds against the voice around them.
    pub level_db: Option<f64>,
    /// Where they are strongest.
    pub center_hz: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub code: &'static str,
    pub text: String,
    pub confidence: Confidence,
}

impl Analysis {
    pub fn band(&self, name: &str) -> f64 {
        self.tone
            .iter()
            .find(|band| band.name == name)
            .map_or(-60.0, |band| band.db)
    }

    pub fn has(&self, code: &str) -> bool {
        self.findings.iter().any(|finding| finding.code == code)
    }
}

/// The K-weighting of BS.1770 at any rate, from its analogue prototype.
fn k_weighting(rate: f64) -> [[f64; 5]; 2] {
    let k = (std::f64::consts::PI * 1_681.974_450_955_533 / rate).tan();
    let (gain, q) = (3.999_843_853_973_347f64, 0.707_175_236_955_419_6);
    let vh = 10f64.powf(gain / 20.0);
    let vb = vh.powf(0.499_666_774_154_541_6);
    let a0 = 1.0 + k / q + k * k;
    let shelf = [
        (vh + vb * k / q + k * k) / a0,
        2.0 * (k * k - vh) / a0,
        (vh - vb * k / q + k * k) / a0,
        2.0 * (k * k - 1.0) / a0,
        (1.0 - k / q + k * k) / a0,
    ];
    let k = (std::f64::consts::PI * 38.135_470_876_024_44 / rate).tan();
    let q = 0.500_327_037_323_877_3;
    let a0 = 1.0 + k / q + k * k;
    let cut = [
        1.0,
        -2.0,
        1.0,
        2.0 * (k * k - 1.0) / a0,
        (1.0 - k / q + k * k) / a0,
    ];
    [shelf, cut]
}

/// Mean K-weighted power of every 400 ms (hop 100 ms) and 3 s (hop 1 s).
fn loudness_blocks(clip: &Clip) -> (Vec<f64>, Vec<f64>) {
    let filters = k_weighting(f64::from(clip.rate));
    let mut z = [[[0.0f64; 2]; 2]; 2];
    let hop = (clip.rate as usize / 10).max(1);
    let mut hops = Vec::with_capacity(clip.frames() / hop + 1);
    let (mut sum, mut count) = (0.0, 0);
    for frame in clip.stereo.as_chunks::<2>().0 {
        for side in 0..2 {
            let mut x = f64::from(frame[side]);
            for (c, z) in filters.iter().zip(&mut z) {
                let z = &mut z[side];
                let y = c[0] * x + z[0];
                z[0] = c[1] * x - c[3] * y + z[1];
                z[1] = c[2] * x - c[4] * y;
                x = y;
            }
            sum += x * x;
        }
        count += 1;
        if count == hop {
            hops.push(sum / hop as f64);
            (sum, count) = (0.0, 0);
        }
    }
    let over = |length: usize, step: usize| -> Vec<f64> {
        hops.windows(length)
            .step_by(step)
            .map(|w| w.iter().sum::<f64>() / length as f64)
            .collect()
    };
    (over(4, 1), over(30, 10))
}

fn lufs(power: f64) -> f64 {
    -0.691 + 10.0 * power.max(1e-12).log10()
}

fn mean(values: impl Iterator<Item = f64>) -> Option<f64> {
    let (sum, count) = values.fold((0.0, 0u32), |(sum, count), x| (sum + x, count + 1));
    (count > 0).then(|| sum / f64::from(count))
}

/// Integrated loudness with both gates of BS.1770, `None` for silence.
pub fn loudness(clip: &Clip) -> Option<f64> {
    integrated(&loudness_blocks(clip).0)
}

fn integrated(blocks: &[f64]) -> Option<f64> {
    let loud = |over: f64| blocks.iter().copied().filter(move |p| lufs(*p) > over);
    let gate = lufs(mean(loud(-70.0))?) - 10.0;
    mean(loud(gate.max(-70.0))).map(lufs)
}

/// EBU Tech 3342: the spread of the 3 s loudness, without the extremes.
fn loudness_range(blocks: &[f64]) -> Option<f64> {
    let loud: Vec<f64> = blocks
        .iter()
        .copied()
        .filter(|p| lufs(*p) > -70.0)
        .collect();
    let gate = lufs(mean(loud.iter().copied())?) - 20.0;
    let mut kept: Vec<f64> = loud.into_iter().map(lufs).filter(|l| *l > gate).collect();
    // Fewer than this say nothing about a spread.
    if kept.len() < 4 {
        return None;
    }
    kept.sort_by(f64::total_cmp);
    Some(percentile(&kept, 0.95) - percentile(&kept, 0.10))
}

fn percentile(sorted: &[f64], share: f64) -> f64 {
    let at = (sorted.len().saturating_sub(1)) as f64 * share;
    let (low, high) = (at.floor() as usize, at.ceil() as usize);
    sorted[low] + (sorted[high] - sorted[low]) * at.fract()
}

/// The highest point of the wave between the samples too, from four times as
/// many of them (BS.1770 Annex 2). Linear.
pub fn true_peak(clip: &Clip) -> f64 {
    const TAPS: usize = 24;
    let peak = sample_peak(clip);
    if peak == 0.0 {
        return 0.0;
    }
    // A windowed sinc for each quarter between two samples.
    let phases: Vec<[f64; TAPS]> = (1..4)
        .map(|phase| {
            let mut taps = [0.0; TAPS];
            let shift = f64::from(phase) / 4.0;
            for (index, tap) in taps.iter_mut().enumerate() {
                let x = index as f64 - (TAPS / 2 - 1) as f64 - shift;
                let sinc = (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x);
                let w = (x + shift + (TAPS / 2) as f64 - 0.5) / TAPS as f64;
                let window = 0.42 - 0.5 * (2.0 * std::f64::consts::PI * w).cos()
                    + 0.08 * (4.0 * std::f64::consts::PI * w).cos();
                *tap = sinc * window;
            }
            let sum: f64 = taps.iter().sum();
            taps.iter_mut().for_each(|tap| *tap /= sum);
            taps
        })
        .collect();
    let frames = clip.stereo.as_chunks::<2>().0;
    let mut highest = peak;
    for (at, window) in frames.windows(TAPS).enumerate() {
        // Only next to a sample that is nearly the highest can one be higher.
        let middle = at + TAPS / 2 - 1;
        let near = |frame: &[f32; 2]| f64::from(frame[0].abs().max(frame[1].abs()));
        if near(&frames[middle]).max(near(&frames[middle + 1])) < highest * 0.6 {
            continue;
        }
        for taps in &phases {
            for side in 0..2 {
                let y: f64 = window
                    .iter()
                    .zip(taps)
                    .map(|(frame, tap)| f64::from(frame[side]) * tap)
                    .sum();
                highest = highest.max(y.abs());
            }
        }
    }
    highest
}

fn sample_peak(clip: &Clip) -> f64 {
    f64::from(clip.stereo.iter().fold(0.0f32, |peak, x| peak.max(x.abs())))
}

/// Runs of at least three samples stuck at the top of the wave.
fn clipping(clip: &Clip, peak: f64) -> Clipping {
    let (mut places, mut samples) = (0, 0);
    // A file turned down after it clipped is still flat, at a lower level.
    if peak > 0.05 {
        let edge = (peak * 0.9995) as f32;
        for side in 0..2 {
            let mut run = 0;
            let mut last = 0.0f32;
            let mut end = |run: usize| {
                if run >= 3 {
                    places += 1;
                    samples += run;
                }
            };
            for x in clip.stereo.iter().skip(side).step_by(2) {
                if x.abs() >= edge && (run == 0 || x.signum() == last.signum()) {
                    run += 1;
                } else {
                    end(run);
                    run = usize::from(x.abs() >= edge);
                }
                last = *x;
            }
            end(run);
        }
    }
    // Both sides of a mono microphone clip together; count each place once.
    let sides = if is_mono(clip) { 2 } else { 1 };
    Clipping {
        places: places / sides,
        samples: samples / sides,
        percent: (samples as f64 / clip.stereo.len().max(1) as f64 * 1e4).round() / 100.0,
    }
}

fn is_mono(clip: &Clip) -> bool {
    clip.stereo
        .as_chunks::<2>()
        .0
        .iter()
        .all(|[l, r]| (l - r).abs() < 1e-4)
}

/// The pitch of one frame and how clear it is (0 to 1), by the cumulative mean
/// normalised difference of YIN.
fn pitch_of(frame: &[f32], rate: f64) -> Option<(f64, f64)> {
    let (shortest, longest) = ((rate / 1000.0) as usize, (rate / 65.0) as usize);
    let window = frame.len().checked_sub(longest)?;
    if window < longest || shortest < 2 {
        return None;
    }
    let mut differences = vec![1.0f64; longest + 1];
    let mut sum = 0.0;
    for lag in 1..=longest {
        let d: f64 = (0..window)
            .map(|i| {
                let d = f64::from(frame[i] - frame[i + lag]);
                d * d
            })
            .sum();
        sum += d;
        differences[lag] = if sum > 0.0 { d * lag as f64 / sum } else { 1.0 };
    }
    // The first clear dip, or else the deepest one.
    let mut lag = shortest;
    let found = loop {
        if lag >= longest {
            break (shortest..longest)
                .min_by(|a, b| differences[*a].total_cmp(&differences[*b]))?;
        }
        if differences[lag] < 0.12 {
            while lag + 1 < longest && differences[lag + 1] < differences[lag] {
                lag += 1;
            }
            break lag;
        }
        lag += 1;
    };
    let (a, b, c) = (
        differences[found - 1],
        differences[found],
        differences[(found + 1).min(longest)],
    );
    let bend = a - 2.0 * b + c;
    let shift = if bend.abs() > 1e-12 {
        (0.5 * (a - c) / bend).clamp(-0.5, 0.5)
    } else {
        0.0
    };
    Some((rate / (found as f64 + shift), (1.0 - b).clamp(0.0, 1.0)))
}

fn note_name(hz: f64) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    let midi = (69.0 + 12.0 * (hz / 440.0).log2()).round() as i32;
    format!(
        "{}{}",
        NAMES[midi.rem_euclid(12) as usize],
        midi.div_euclid(12) - 1
    )
}

/// Measures a recording. Takes about a hundredth of its length.
pub fn analyze(clip: &Clip) -> Analysis {
    let rate = f64::from(clip.rate);
    let mono = clip.mono();
    let peak = sample_peak(clip);
    let (short, long) = loudness_blocks(clip);

    // 50 ms at a time: loud enough to be the voice, or a pause.
    let step = ((rate * FRAME_S) as usize).max(1);
    let levels: Vec<f64> = mono
        .chunks_exact(step)
        .map(|part| {
            let power = part
                .iter()
                .map(|x| f64::from(*x) * f64::from(*x))
                .sum::<f64>();
            10.0 * (power / part.len() as f64).max(1e-12).log10()
        })
        .collect();
    let mut sorted = levels.clone();
    sorted.sort_by(f64::total_cmp);
    let silent = sorted.last().is_none_or(|top| *top < SILENCE_DB);
    let (top, bottom) = if silent {
        (SILENCE_DB, SILENCE_DB)
    } else {
        (percentile(&sorted, 0.95), percentile(&sorted, 0.05))
    };
    // Midway between the pauses and the voice, but never far below the voice.
    let edge = (top - 25.0).max((top + bottom) * 0.5);
    let has_pauses = !silent && top - bottom > 12.0;
    let speaks = |level: f64| !silent && (!has_pauses || level > edge);
    let voice: Vec<usize> = (0..levels.len()).filter(|i| speaks(levels[*i])).collect();

    let mut voice_levels: Vec<f64> = voice.iter().map(|i| levels[*i]).collect();
    voice_levels.sort_by(f64::total_cmp);
    let voice_db = (!voice_levels.is_empty()).then(|| percentile(&voice_levels, 0.5));
    let spread = (voice_levels.len() >= 10)
        .then(|| percentile(&voice_levels, 0.95) - percentile(&voice_levels, 0.25));

    let pauses: Vec<f64> = sorted.iter().copied().filter(|l| !speaks(*l)).collect();
    let noise = if has_pauses && !pauses.is_empty() {
        let floor = percentile(&pauses, 0.3).max(-120.0);
        Noise {
            floor_dbfs: Some(tenth(floor)),
            voice_above_floor_db: voice_db.map(|voice| tenth(voice - floor)),
            confidence: if pauses.len() >= 20 {
                Confidence::High
            } else {
                Confidence::Medium
            },
        }
    } else {
        Noise {
            floor_dbfs: None,
            voice_above_floor_db: None,
            confidence: Confidence::Low,
        }
    };

    let pitch = measure_pitch(&mono, rate, step, &voice);
    let (tone, sibilance) = measure_tone(&mono, rate, step, &voice);
    let mut analysis = Analysis {
        duration_s: tenth(clip.seconds()),
        sample_rate: clip.rate,
        mono: is_mono(clip),
        level: Level {
            integrated_lufs: integrated(&short).map(tenth),
            loudest_moment_lufs: short
                .iter()
                .copied()
                .reduce(f64::max)
                .map(lufs)
                .filter(|l| *l > -70.0)
                .map(tenth),
            loudness_range_lu: loudness_range(&long).map(tenth),
            true_peak_dbtp: tenth(db(true_peak(clip))),
            sample_peak_dbfs: tenth(db(peak)),
        },
        clipping: clipping(clip, peak),
        noise,
        dynamics: Dynamics {
            voice_dbfs: voice_db.map(tenth),
            spread_db: spread.map(tenth),
            crest_db: voice_db.map(|voice| tenth(db(peak) - voice)),
            voice_percent: tenth(voice.len() as f64 / levels.len().max(1) as f64 * 100.0),
        },
        pitch,
        tone,
        sibilance,
        findings: Vec::new(),
        not_measured: &[
            "room echo",
            "mains hum",
            "mouth clicks",
            "words",
            "who speaks",
        ],
    };
    analysis.findings = findings(&analysis);
    analysis
}

fn measure_pitch(mono: &[f32], rate: f64, step: usize, voice: &[usize]) -> Pitch {
    // A lower rate is plenty for the pitch of a voice, and far quicker.
    let every = ((rate / 12_000.0).floor() as usize).max(1);
    let low: Vec<f32> = mono
        .chunks_exact(every)
        .map(|part| part.iter().sum::<f32>() / every as f32)
        .collect();
    let rate = rate / every as f64;
    let length = (rate / 65.0) as usize * 2 + 8;
    // At most this many looks, spread over the whole recording.
    let skip = voice.len().div_ceil(600).max(1);
    let mut looks = 0;
    let mut heard: Vec<(f64, f64)> = Vec::new();
    for index in voice.iter().step_by(skip) {
        let at = index * step / every;
        let Some(frame) = low.get(at..at + length) else {
            continue;
        };
        looks += 1;
        if let Some((hz, clear)) = pitch_of(frame, rate)
            && clear > 0.7
            && (65.0..1000.0).contains(&hz)
        {
            heard.push((hz, clear));
        }
    }
    let share = heard.len() as f64 / f64::from(looks.max(1));
    let clear = mean(heard.iter().map(|h| h.1)).unwrap_or(0.0);
    let mut hz: Vec<f64> = heard.iter().map(|h| h.0).collect();
    hz.sort_by(f64::total_cmp);
    let enough = hz.len() >= 5;
    let at = |share: f64| enough.then(|| percentile(&hz, share));
    Pitch {
        median_hz: at(0.5).map(tenth),
        low_hz: at(0.1).map(tenth),
        high_hz: at(0.9).map(tenth),
        note: at(0.5).map(note_name),
        voiced_percent: tenth(share * 100.0),
        confidence: match (enough, share, clear) {
            (true, s, c) if s > 0.4 && c > 0.85 && hz.len() >= 20 => Confidence::High,
            (true, s, _) if s > 0.15 => Confidence::Medium,
            _ => Confidence::Low,
        },
    }
}

fn measure_tone(mono: &[f32], rate: f64, step: usize, voice: &[usize]) -> (Vec<Band>, Sibilance) {
    const SIZE: usize = 2048;
    let forward = RealFftPlanner::<f32>::new().plan_fft_forward(SIZE);
    let (mut input, mut output) = (forward.make_input_vec(), forward.make_output_vec());
    let hz = |bin: usize| bin as f64 * rate / SIZE as f64;
    let window: Vec<f32> = (0..SIZE)
        .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / SIZE as f32).cos())
        .collect();
    let mut total = vec![0.0f64; output.len()];
    let (mut s_power, mut s_count) = (vec![0.0f64; output.len()], 0usize);
    let (mut s_level, mut v_level, mut v_count) = (0.0, 0.0, 0usize);
    let mut looks = 0usize;
    for index in voice {
        let Some(frame) = mono.get(index * step..index * step + SIZE) else {
            continue;
        };
        looks += 1;
        for ((to, from), w) in input.iter_mut().zip(frame).zip(&window) {
            *to = from * w;
        }
        if forward.process(&mut input, &mut output).is_err() {
            continue;
        }
        let power: Vec<f64> = output.iter().map(|c| f64::from(c.norm_sqr())).collect();
        let sum = |from: f64, to: f64| -> f64 {
            power
                .iter()
                .enumerate()
                .filter(|(bin, _)| (from..to).contains(&hz(*bin)))
                .map(|(_, p)| p)
                .sum()
        };
        let (body, hiss) = (sum(100.0, 3500.0), sum(4500.0, 12_000.0));
        if hiss > body * 1.5 {
            s_count += 1;
            s_level += hiss;
            for (to, from) in s_power.iter_mut().zip(&power) {
                *to += from;
            }
        } else {
            v_count += 1;
            v_level += body;
        }
        for (to, from) in total.iter_mut().zip(&power) {
            *to += from;
        }
    }
    let all: f64 = total.iter().sum::<f64>().max(1e-18);
    let tone = BANDS
        .iter()
        .filter(|(_, from, _)| *from < rate * 0.45)
        .map(|(name, from_hz, to_hz)| {
            let part: f64 = total
                .iter()
                .enumerate()
                .filter(|(bin, _)| (*from_hz..*to_hz).contains(&hz(*bin)))
                .map(|(_, p)| p)
                .sum();
            Band {
                name,
                from_hz: *from_hz,
                to_hz: *to_hz,
                db: tenth(10.0 * (part / all).max(1e-9).log10()),
            }
        })
        .collect();
    let strongest = s_power
        .iter()
        .enumerate()
        .filter(|(bin, _)| (4500.0..12_000.0).contains(&hz(*bin)))
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map(|(bin, _)| (hz(bin) / 100.0).round() * 100.0);
    let enough = s_count >= 3 && v_count >= 3;
    let sibilance = Sibilance {
        percent: tenth(s_count as f64 / looks.max(1) as f64 * 100.0),
        level_db: enough.then(|| {
            let (s, v) = (s_level / s_count as f64, v_level / v_count as f64);
            tenth(10.0 * (s / v.max(1e-18)).max(1e-9).log10())
        }),
        center_hz: strongest.filter(|_| enough),
    };
    (tone, sibilance)
}

fn findings(a: &Analysis) -> Vec<Finding> {
    use Confidence::{High, Low, Medium};
    let mut out = Vec::new();
    let mut say = |code, confidence, text: String| {
        out.push(Finding {
            code,
            text,
            confidence,
        });
    };
    let Some(loud) = a.level.integrated_lufs else {
        say("silent", High, "There is no sound to measure.".into());
        return out;
    };
    if a.clipping.places > 0 {
        let sure = if a.level.sample_peak_dbfs > -0.5 {
            High
        } else {
            Medium
        };
        say(
            "clipping",
            sure,
            format!(
                "The wave is cut flat in {} places. No effect puts that back; record again with less input gain.",
                a.clipping.places
            ),
        );
    }
    if a.duration_s < 5.0 {
        say(
            "short",
            High,
            "Under 5 seconds: the numbers are rough. 10 to 15 seconds are better.".into(),
        );
    }
    if let Some(above) = a.noise.voice_above_floor_db {
        if above < 25.0 {
            say(
                "noisy",
                a.noise.confidence,
                format!("The background is only {above:.0} dB below the voice."),
            );
        } else if above < 40.0 {
            say(
                "someNoise",
                a.noise.confidence,
                format!("Some background noise, {above:.0} dB below the voice."),
            );
        }
    }
    if loud < -32.0 {
        say(
            "quiet",
            High,
            format!("Quiet, at {loud:.0} LUFS. More input gain is better than more gain here."),
        );
    }
    if a.level.sample_peak_dbfs > -3.0 && a.clipping.places == 0 {
        say(
            "hot",
            High,
            format!(
                "Peaks reach {:.1} dBFS, which leaves little room.",
                a.level.sample_peak_dbfs
            ),
        );
    }
    if a.band("rumble") > -16.0 {
        say(
            "rumble",
            Medium,
            "Strong rumble below 80 Hz, such as handling, wind or a fan.".into(),
        );
    }
    if a.band("lowMid") > a.band("mid") + 3.0 {
        say(
            "muddy",
            Medium,
            "Heavy between 250 and 500 Hz, which sounds boxed in.".into(),
        );
    }
    if a.band("presence") < a.band("mid") - 16.0 {
        say(
            "dull",
            Medium,
            "Little between 2 and 5 kHz, where words get their clarity.".into(),
        );
    }
    if let Some(level) = a.sibilance.level_db
        && level > -3.0
    {
        say(
            "sibilant",
            Medium,
            format!("S sounds stand out: {level:+.0} dB against the voice."),
        );
    }
    if a.dynamics.spread_db.is_some_and(|spread| spread > 14.0) {
        say(
            "uneven",
            Medium,
            "Large difference between quiet and loud words.".into(),
        );
    }
    if a.pitch.confidence == Low {
        say(
            "noPitch",
            Medium,
            "No steady pitch was found, so nothing here is based on it.".into(),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth;

    fn tone(rate: u32, hz: f64, amplitude: f64, seconds: f64) -> Clip {
        let stereo = (0..(f64::from(rate) * seconds) as usize)
            .flat_map(|i| {
                let x = amplitude * (std::f64::consts::TAU * hz * i as f64 / f64::from(rate)).sin();
                [x as f32; 2]
            })
            .collect();
        Clip { rate, stereo }
    }

    /// EBU Tech 3341: a 1 kHz stereo sine at -23 dBFS reads -23 LUFS.
    #[test]
    fn loudness_meets_the_ebu_reference_at_every_rate() {
        for rate in [44_100, 48_000, 88_200, 96_000, 192_000] {
            for level in [-23.0, -33.0] {
                let clip = tone(rate, 1000.0, 10f64.powf(level / 20.0), 20.0);
                let read = loudness(&clip).unwrap();
                assert!((read - level).abs() < 0.1, "{rate}: {read} for {level}");
            }
        }
        assert_eq!(loudness(&tone(48_000, 1000.0, 0.0, 5.0)), None);
    }

    /// EBU Tech 3341 case 15 and on: a sine at a quarter of the rate, sampled
    /// 45° off its peaks, is 3 dB higher between the samples.
    #[test]
    fn true_peak_finds_what_is_between_the_samples() {
        let stereo = (0..48_000)
            .flat_map(|i| {
                let phase =
                    std::f64::consts::FRAC_PI_2 * f64::from(i) + std::f64::consts::FRAC_PI_4;
                [(0.5 * phase.sin()) as f32; 2]
            })
            .collect();
        let clip = Clip {
            rate: 48_000,
            stereo,
        };
        assert!((db(sample_peak(&clip)) + 9.03).abs() < 0.05);
        let read = db(true_peak(&clip));
        assert!((-6.4..=-5.8).contains(&read), "{read} dBTP");
    }

    #[test]
    fn the_pitch_of_a_tone_is_its_own() {
        for hz in [82.4, 110.0, 196.0, 440.0, 659.3] {
            let mut clip = tone(48_000, hz, 0.2, 3.0);
            // Overtones, as a voice has.
            let second = tone(48_000, hz * 2.0, 0.15, 3.0);
            clip.stereo
                .iter_mut()
                .zip(second.stereo)
                .for_each(|(a, b)| *a += b);
            let pitch = analyze(&clip).pitch;
            let read = pitch.median_hz.unwrap();
            assert!((read / hz - 1.0).abs() < 0.01, "{read} for {hz}");
            assert_eq!(pitch.confidence, Confidence::High);
        }
        assert_eq!(note_name(440.0), "A4");
        assert_eq!(note_name(261.63), "C4");
    }

    #[test]
    fn noise_has_no_pitch() {
        let clip = synth::noise(48_000, 4.0, 0.1);
        let pitch = analyze(&clip).pitch;
        assert_eq!(pitch.confidence, Confidence::Low, "{pitch:?}");
    }

    #[test]
    fn clipping_is_found_also_when_turned_down_later() {
        let mut clip = synth::voice(48_000, 8.0, &synth::Voice::default());
        assert_eq!(analyze(&clip).clipping.places, 0);
        let peak = sample_peak(&clip) as f32;
        clip.stereo
            .iter_mut()
            .for_each(|x| *x = x.clamp(-peak * 0.5, peak * 0.5) / peak);
        let found = analyze(&clip);
        assert!(found.clipping.places > 5, "{:?}", found.clipping);
        assert!(found.has("clipping"));
    }

    #[test]
    fn a_noisy_room_a_dull_voice_and_sharp_s_sounds_are_told_apart() {
        let base = synth::Voice::default();
        let clean = analyze(&synth::voice(48_000, 12.0, &base));
        assert!(
            !clean.has("noisy") && !clean.has("sibilant"),
            "{:?}",
            clean.findings
        );
        let noisy = analyze(&synth::voice(
            48_000,
            12.0,
            &synth::Voice {
                noise_db: -48.0,
                ..base
            },
        ));
        assert!(noisy.has("noisy"), "{:?}", noisy.noise);
        let sharp = analyze(&synth::voice(
            48_000,
            12.0,
            &synth::Voice { s_db: 2.0, ..base },
        ));
        assert!(sharp.has("sibilant"), "{:?}", sharp.sibilance);
        assert!(sharp.sibilance.level_db > clean.sibilance.level_db);
        let centre = sharp.sibilance.center_hz.unwrap();
        assert!((5000.0..9000.0).contains(&centre), "{centre}");
    }

    #[test]
    fn silence_and_scraps_do_not_panic() {
        for frames in [0, 1, 100, 5000] {
            let clip = Clip {
                rate: 48_000,
                stereo: vec![0.0; frames * 2],
            };
            let a = analyze(&clip);
            assert_eq!(a.level.integrated_lufs, None);
            assert!(a.has("silent"));
        }
    }

    #[test]
    fn the_same_recording_measures_the_same() {
        let clip = synth::voice(48_000, 6.0, &synth::Voice::default());
        let text = |a: &Analysis| serde_json::to_string(a).unwrap();
        assert_eq!(text(&analyze(&clip)), text(&analyze(&clip)));
        // Small enough to reason over.
        assert!(text(&analyze(&clip)).len() < 2500);
    }
}
