//! Every adjustable number in the window: its range, how it reads, and how
//! to get and set it. Knobs, sliders and faders all work on a [`ValueId`].

use serde_json::json;

use crate::app::{ChainTarget, YapApp};
use crate::chain_types::{DelayConfig, DoublerConfig, EffectConfig, EffectKind, ReverbConfig};
use crate::eq_canvas::{format_freq, freq_to_note, note_to_freq};
use crate::idle_apps::idle_app;
use crate::links::read_time;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Param {
    Gain,
    Frequency,
    Q,
    Threshold,
    Ratio,
    Attack,
    Release,
    Ceiling,
    Knee,
    Mix,
    Range,
    Hold,
    /// The level of a whole EQ.
    Output,
    Semitones,
    /// How long a reverb lasts.
    Decay,
    PreDelay,
    Size,
    /// Where the lows and highs of a wet sound end.
    LowCut,
    HighCut,
    /// How far a wet sound steps back for the voice.
    Duck,
    /// The time between echoes, or the tempo they keep.
    Time,
    Bpm,
    Feedback,
    /// How hard a delay's loop or a saturation is driven.
    Drive,
    Focus,
    Cents,
    Spacing,
    Width,
    /// How long Tune takes to pull to the note.
    Speed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BandParam {
    Frequency,
    Gain,
    Q,
    /// How far a dynamic band's gain moves, and above which level.
    Range,
    Threshold,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ValueId {
    Effect(ChainTarget, usize, Param),
    Band(ChainTarget, usize, usize, BandParam),
    /// One slider of the quick headphone EQ.
    QuickEq(usize),
    InputGain,
    HeadphoneGain,
    /// A mixer strip's level in the stream or, when true, the monitor.
    Fader(String, bool),
    BoardVolume,
    ClipVolume(String),
    /// Where the part of a sound that plays starts and ends.
    ClipStart(String),
    ClipEnd(String),
    TintStrength,
    /// How loud a channel (or "mic") is in one of the user's own mixes.
    MixLevel(String, String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Unit {
    Db,
    /// Decibels of something there is none or some of.
    Amount,
    Hz,
    Ms,
    Ratio,
    Percent,
    /// 0 to 1, shown as a percentage.
    Fraction,
    /// Milliseconds within a sound, shown as a time.
    Time,
    /// Whole steps of pitch.
    Semitones,
    /// Hundredths of one.
    Cents,
    Seconds,
    Bpm,
    Plain,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spec {
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub unit: Unit,
    /// Equal steps multiply instead of add.
    pub log: bool,
    /// The low end is the full one, as for an amount of reduction.
    pub flipped: bool,
}

const fn linear(min: f32, max: f32, default: f32, unit: Unit) -> Spec {
    Spec {
        min,
        max,
        default,
        unit,
        log: false,
        flipped: false,
    }
}

const fn log(min: f32, max: f32, default: f32, unit: Unit) -> Spec {
    Spec {
        min,
        max,
        default,
        unit,
        log: true,
        flipped: false,
    }
}

const fn bipolar(range: f32) -> Spec {
    Spec {
        min: -range,
        max: range,
        default: 0.0,
        unit: Unit::Db,
        log: false,
        flipped: false,
    }
}

impl Spec {
    pub fn norm(&self, value: f32) -> f32 {
        let value = value.clamp(self.min, self.max);
        let norm = if self.log {
            (value / self.min).ln() / (self.max / self.min).ln()
        } else {
            (value - self.min) / (self.max - self.min)
        };
        if self.flipped { 1.0 - norm } else { norm }
    }

    /// Where the control does nothing, and its fill starts: 0 dB if it is in
    /// the range, else the low end.
    pub fn rest(&self) -> f32 {
        if matches!(self.unit, Unit::Db | Unit::Semitones) && self.min < 0.0 && self.max > 0.0 {
            self.norm(0.0)
        } else {
            0.0
        }
    }

    pub fn value(&self, norm: f32) -> f32 {
        let norm = norm.clamp(0.0, 1.0);
        let norm = if self.flipped { 1.0 - norm } else { norm };
        if self.log {
            self.min * (self.max / self.min).powf(norm)
        } else {
            self.min + (self.max - self.min) * norm
        }
    }

    pub fn format(&self, value: f32) -> String {
        match self.unit {
            // Avoids "-0.0 dB".
            Unit::Db if value.abs() < 0.05 => "0.0 dB".into(),
            Unit::Db if self.max > 0.0 => format!("{value:+.1} dB"),
            Unit::Db => format!("{value:.1} dB"),
            Unit::Amount if value < 0.05 => "Off".into(),
            Unit::Amount => format!("{value:.1} dB"),
            Unit::Hz => format_freq(value),
            Unit::Ms if value >= 1000.0 => format!("{:.2} s", value / 1000.0),
            Unit::Ms if value < 10.0 => format!("{value:.1} ms"),
            Unit::Ms => format!("{value:.0} ms"),
            Unit::Time if value >= 60_000.0 => {
                // Rounded first, or 59.999 s would read as 0:60.
                let hundredths = (value / 10.0).round() as u32;
                let (minutes, rest) = (hundredths / 6000, hundredths % 6000);
                format!("{minutes}:{:05.2}", rest as f32 / 100.0)
            }
            Unit::Time => format!("{:.2} s", value / 1000.0),
            Unit::Ratio => format!("{value:.1}:1"),
            Unit::Percent => format!("{value:.0}%"),
            Unit::Fraction => format!("{:.0}%", value * 100.0),
            Unit::Semitones if value.abs() < 0.5 => "0 st".into(),
            Unit::Semitones => format!("{value:+.0} st"),
            Unit::Cents => format!("{value:.0} ct"),
            Unit::Seconds => format!("{value:.1} s"),
            Unit::Bpm => format!("{value:.0} BPM"),
            Unit::Plain => format!("{value:.2}"),
        }
    }

    /// Reads what someone typed: "3.5k", "-12 dB", "40%", "1.2 s".
    pub fn parse(&self, text: &str) -> Option<f32> {
        let text = text
            .trim()
            .to_lowercase()
            .replace('\u{2212}', "-")
            .replace(',', ".");
        if self.unit == Unit::Hz
            && let Some(hz) = note_to_freq(&text)
        {
            return Some(hz.clamp(self.min, self.max));
        }
        if self.unit == Unit::Time {
            let ms = read_time(&text)? as f32 * 1000.0;
            return Some(ms.clamp(self.min, self.max));
        }
        let split = text
            .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+')))
            .unwrap_or(text.len());
        let number: f32 = text[..split].parse().ok()?;
        let suffix = text[split..].trim();
        let value = match self.unit {
            Unit::Hz if suffix.starts_with('k') => number * 1000.0,
            Unit::Ms if suffix.starts_with('s') => number * 1000.0,
            Unit::Fraction => number / 100.0,
            Unit::Seconds if suffix.starts_with('m') => number / 1000.0,
            _ => number,
        };
        value.is_finite().then(|| value.clamp(self.min, self.max))
    }
}

pub fn effect_spec(kind: EffectKind, param: Param) -> Spec {
    match param {
        Param::Gain => match kind {
            EffectKind::Gain => Spec {
                min: -60.0,
                max: 24.0,
                default: 0.0,
                unit: Unit::Db,
                log: false,
                flipped: false,
            },
            EffectKind::Limiter | EffectKind::Compressor => linear(-12.0, 24.0, 0.0, Unit::Db),
            _ => bipolar(24.0),
        },
        Param::Frequency => log(20.0, 20_000.0, 80.0, Unit::Hz),
        Param::Q => log(0.1, 20.0, 0.707, Unit::Plain),
        Param::Threshold if kind == EffectKind::Gate => linear(-100.0, 0.0, -45.0, Unit::Db),
        Param::Threshold => linear(-60.0, 0.0, -18.0, Unit::Db),
        Param::Ratio => log(1.0, 20.0, 3.0, Unit::Ratio),
        Param::Attack => log(0.1, 200.0, 10.0, Unit::Ms),
        Param::Release => log(5.0, 2000.0, 100.0, Unit::Ms),
        Param::Ceiling => linear(-24.0, 0.0, -1.0, Unit::Db),
        Param::Knee => linear(0.0, 24.0, 6.0, Unit::Db),
        Param::Mix => {
            let usual = match kind {
                EffectKind::Reverb | EffectKind::Delay => 25.0,
                EffectKind::Doubler => 35.0,
                _ => 100.0,
            };
            linear(0.0, 100.0, usual, Unit::Percent)
        }
        Param::Range => Spec {
            flipped: true,
            ..linear(-100.0, 0.0, -100.0, Unit::Db)
        },
        Param::Hold => linear(0.0, 2000.0, 60.0, Unit::Ms),
        Param::Output => bipolar(30.0),
        Param::Semitones => linear(-24.0, 24.0, 0.0, Unit::Semitones),
        Param::Decay => log(0.2, 12.0, 1.8, Unit::Seconds),
        Param::PreDelay => linear(0.0, 200.0, 20.0, Unit::Ms),
        Param::Size => linear(0.0, 100.0, 50.0, Unit::Percent),
        Param::LowCut => {
            let usual = if kind == EffectKind::Reverb {
                180.0
            } else {
                200.0
            };
            log(20.0, 1000.0, usual, Unit::Hz)
        }
        Param::HighCut => {
            let usual = if kind == EffectKind::Reverb {
                9000.0
            } else {
                5000.0
            };
            log(1000.0, 20_000.0, usual, Unit::Hz)
        }
        Param::Duck => {
            let usual = if kind == EffectKind::Delay { 6.0 } else { 0.0 };
            linear(0.0, 24.0, usual, Unit::Amount)
        }
        Param::Time => log(10.0, 2000.0, 320.0, Unit::Ms),
        Param::Bpm => linear(40.0, 240.0, 120.0, Unit::Bpm),
        Param::Feedback => linear(0.0, 95.0, 30.0, Unit::Percent),
        Param::Drive if kind == EffectKind::Delay => linear(0.0, 100.0, 20.0, Unit::Percent),
        Param::Drive => linear(0.0, 36.0, 9.0, Unit::Amount),
        Param::Focus => log(1000.0, 10_000.0, 3500.0, Unit::Hz),
        Param::Cents => linear(0.0, 25.0, 8.0, Unit::Cents),
        Param::Spacing => linear(9.0, 40.0, 14.0, Unit::Ms),
        Param::Width => linear(0.0, 100.0, 100.0, Unit::Percent),
        Param::Speed => linear(0.0, 200.0, 12.0, Unit::Ms),
    }
}

pub fn effect_field(effect: &mut EffectConfig, param: Param) -> &mut f32 {
    match param {
        Param::Gain => &mut effect.gain_db,
        Param::Frequency => &mut effect.frequency_hz,
        Param::Q => &mut effect.q,
        Param::Threshold => &mut effect.threshold_db,
        Param::Ratio => &mut effect.ratio,
        Param::Attack => &mut effect.attack_ms,
        Param::Release => &mut effect.release_ms,
        Param::Ceiling => &mut effect.ceiling_db,
        Param::Knee => &mut effect.knee_db,
        Param::Mix => &mut effect.mix,
        Param::Range => &mut effect.range_db,
        Param::Hold => &mut effect.hold_ms,
        Param::Output => &mut effect.output_db,
        Param::Semitones => &mut effect.semitones,
        Param::Decay => &mut reverb(effect).decay_s,
        Param::PreDelay => &mut reverb(effect).pre_delay_ms,
        Param::Size => &mut reverb(effect).size,
        Param::LowCut => match effect.kind {
            EffectKind::Reverb => &mut reverb(effect).low_cut_hz,
            EffectKind::Delay => &mut delay(effect).low_cut_hz,
            _ => &mut doubler(effect).low_cut_hz,
        },
        Param::HighCut => match effect.kind {
            EffectKind::Reverb => &mut reverb(effect).high_cut_hz,
            _ => &mut delay(effect).high_cut_hz,
        },
        Param::Duck => match effect.kind {
            EffectKind::Reverb => &mut reverb(effect).duck_db,
            _ => &mut delay(effect).duck_db,
        },
        Param::Time => &mut delay(effect).time_ms,
        Param::Bpm => &mut delay(effect).bpm,
        Param::Feedback => &mut delay(effect).feedback,
        Param::Drive => match effect.kind {
            EffectKind::Delay => &mut delay(effect).drive,
            _ => &mut effect.saturation.get_or_insert_default().drive_db,
        },
        Param::Focus => &mut effect.saturation.get_or_insert_default().focus_hz,
        Param::Cents => &mut doubler(effect).cents,
        Param::Spacing => &mut doubler(effect).spacing_ms,
        Param::Width => &mut doubler(effect).width,
        Param::Speed => &mut effect.tune.get_or_insert_default().speed_ms,
    }
}

fn reverb(effect: &mut EffectConfig) -> &mut ReverbConfig {
    effect.reverb.get_or_insert_default()
}

fn delay(effect: &mut EffectConfig) -> &mut DelayConfig {
    effect.delay.get_or_insert_default()
}

fn doubler(effect: &mut EffectConfig) -> &mut DoublerConfig {
    effect.doubler.get_or_insert_default()
}

/// The quick headphone EQ's sliders: name, frequency and shape.
pub const QUICK_EQ: [(&str, f32); 5] = [
    ("Bass", 80.0),
    ("Low mid", 250.0),
    ("Mid", 1000.0),
    ("Presence", 4000.0),
    ("Air", 10_000.0),
];

impl YapApp {
    fn clip_length(&self, clip: &str) -> f32 {
        self.board.clip(clip).map_or(0.0, |c| c.duration_ms as f32)
    }

    pub fn spec(&self, id: &ValueId) -> Spec {
        match id {
            ValueId::Effect(target, index, param) => {
                let kind = self
                    .chain(target)
                    .effects
                    .get(*index)
                    .map_or(EffectKind::Gain, |e| e.kind);
                effect_spec(kind, *param)
            }
            ValueId::Band(_, _, _, BandParam::Frequency) => log(20.0, 20_000.0, 1000.0, Unit::Hz),
            ValueId::Band(_, _, _, BandParam::Gain) => bipolar(30.0),
            ValueId::Band(_, _, _, BandParam::Q) => log(0.1, 40.0, 1.0, Unit::Plain),
            ValueId::Band(_, _, _, BandParam::Range) => bipolar(30.0),
            ValueId::Band(_, _, _, BandParam::Threshold) => linear(-80.0, 0.0, -30.0, Unit::Db),
            ValueId::QuickEq(_) => bipolar(12.0),
            ValueId::InputGain | ValueId::HeadphoneGain => bipolar(24.0),
            ValueId::Fader(..) | ValueId::MixLevel(..) => linear(0.0, 1.0, 1.0, Unit::Fraction),
            ValueId::ClipVolume(_) | ValueId::BoardVolume => linear(0.0, 2.0, 1.0, Unit::Fraction),
            ValueId::TintStrength => linear(0.0, 1.0, 0.5, Unit::Fraction),
            ValueId::ClipStart(clip) => linear(0.0, self.clip_length(clip), 0.0, Unit::Time),
            ValueId::ClipEnd(clip) => {
                let length = self.clip_length(clip);
                linear(0.0, length, length, Unit::Time)
            }
        }
    }

    pub fn value(&self, id: &ValueId) -> f32 {
        match id {
            ValueId::Effect(target, index, param) => self
                .chain(target)
                .effects
                .get(*index)
                .map_or(0.0, |effect| *effect_field(&mut effect.clone(), *param)),
            ValueId::Band(target, index, band, param) => self
                .chain(target)
                .effects
                .get(*index)
                .and_then(|effect| effect.bands.as_ref()?.get(*band))
                .map_or(0.0, |band| match param {
                    BandParam::Frequency => band.frequency_hz,
                    BandParam::Gain => band.gain_db,
                    BandParam::Q => band.q,
                    BandParam::Range => band.range_db,
                    BandParam::Threshold => band.threshold_db,
                }),
            ValueId::QuickEq(band) => self
                .quick_eq_index()
                .and_then(|index| self.hp_chain.effects[index].bands.as_ref()?.get(*band))
                .map_or(0.0, |band| band.gain_db),
            ValueId::InputGain => self.audio.settings.gain_db,
            ValueId::HeadphoneGain => self.audio.settings.headphones.gain_db,
            ValueId::Fader(id, monitor) => {
                let (stream, mon) = if id == "mic" {
                    (self.channels.mic.stream, self.channels.mic.monitor)
                } else if let Some(exe) = idle_app(id) {
                    self.raising.get(exe).copied().unwrap_or_default()
                } else {
                    self.channel(id)
                        .map_or((0.0, 0.0), |c| (c.stream, c.monitor))
                };
                if *monitor { mon } else { stream }
            }
            ValueId::BoardVolume => self.board.volume,
            ValueId::ClipVolume(id) => self.board.clip(id).map_or(1.0, |c| c.volume as f32),
            ValueId::ClipStart(id) => self.board.clip(id).map_or(0.0, |c| c.start_ms as f32),
            ValueId::ClipEnd(id) => self.board.clip(id).map_or(0.0, |c| c.end() as f32),
            ValueId::TintStrength => self.tint.strength,
            ValueId::MixLevel(mix, channel) => self.mix(mix).map_or(0.0, |mix| {
                if channel == "mic" {
                    mix.mic
                } else {
                    mix.levels.get(channel).copied().unwrap_or(0.0)
                }
            }),
        }
    }

    pub fn set_value(&mut self, id: &ValueId, value: f32) {
        let spec = self.spec(id);
        let mut value = value.clamp(spec.min, spec.max);
        // Zero is easy to find on controls that turn up and down from it.
        if spec.rest() > 0.0 && value.abs() < 0.12 {
            value = 0.0;
        }
        let whole = matches!(id, ValueId::Effect(_, _, Param::Speed));
        if whole || matches!(spec.unit, Unit::Semitones | Unit::Bpm) {
            value = value.round();
        }
        match id {
            ValueId::Effect(target, index, param) => {
                if let Some(effect) = self.chain_mut(target).effects.get_mut(*index) {
                    *effect_field(effect, *param) = value;
                }
                self.chain_changed(target);
            }
            ValueId::Band(target, index, band, param) => {
                let bands = self
                    .chain_mut(target)
                    .effects
                    .get_mut(*index)
                    .and_then(|e| e.bands.as_mut());
                if let Some(band) = bands.and_then(|bands| bands.get_mut(*band)) {
                    match param {
                        BandParam::Frequency => band.frequency_hz = value,
                        BandParam::Gain => band.gain_db = value,
                        BandParam::Q => band.q = value,
                        BandParam::Range => band.range_db = value,
                        BandParam::Threshold => band.threshold_db = value,
                    }
                }
                self.chain_changed(target);
            }
            ValueId::QuickEq(band) => {
                let index = self.ensure_quick_eq();
                if let Some(bands) = self.hp_chain.effects[index].bands.as_mut() {
                    bands[*band].gain_db = value;
                }
                self.chain_changed(&ChainTarget::Headphones);
            }
            ValueId::InputGain => {
                self.audio.settings.gain_db = value;
                self.queue("audio.configure", "gain", json!({ "gainDb": value }));
            }
            ValueId::HeadphoneGain => {
                self.audio.settings.headphones.gain_db = value;
                self.queue("headphones.configure", "gain", json!({ "gainDb": value }));
            }
            ValueId::Fader(strip, monitor) if idle_app(strip).is_some() => {
                self.raise_app(strip, *monitor, value);
            }
            ValueId::Fader(channel, monitor) => {
                if channel == "mic" {
                    let mic = &mut self.channels.mic;
                    *(if *monitor {
                        &mut mic.monitor
                    } else {
                        &mut mic.stream
                    }) = value;
                } else if let Some(channel) =
                    self.channels.channels.iter_mut().find(|c| c.id == *channel)
                {
                    *(if *monitor {
                        &mut channel.monitor
                    } else {
                        &mut channel.stream
                    }) = value;
                }
                let side = if *monitor { "monitor" } else { "stream" };
                self.queue(
                    "channels.set",
                    &format!("{channel} {side}"),
                    json!({ "id": channel, side: value }),
                );
            }
            ValueId::BoardVolume => {
                self.board.volume = value;
                self.save_board = true;
                self.queue("sounds.volume", "", json!({ "volume": value }));
            }
            ValueId::ClipStart(clip) => self.trim_to(clip, false, f64::from(value)),
            ValueId::ClipEnd(clip) => self.trim_to(clip, true, f64::from(value)),
            ValueId::ClipVolume(id) => {
                if let Some(clip) = self.board.clip_mut(id) {
                    clip.volume = f64::from(value);
                }
                self.save_board = true;
            }
            ValueId::MixLevel(mix, channel) => {
                if let Some(mix) = self.channels.mixes.iter_mut().find(|m| m.id == *mix) {
                    if channel == "mic" {
                        mix.mic = value;
                    } else {
                        mix.levels.insert(channel.clone(), value);
                    }
                }
                let patch = if channel == "mic" {
                    json!({ "id": mix, "mic": value })
                } else {
                    json!({ "id": mix, "levels": { channel.as_str(): value } })
                };
                self.queue("mixes.set", &format!("{mix} {channel}"), patch);
            }
            ValueId::TintStrength => {
                self.tint.strength = value;
                self.prefs
                    .set("TintStrength", json!((value * 100.0).round() as i32));
            }
        }
    }

    /// The value as text, with the note for an EQ band's frequency.
    pub fn value_text(&self, id: &ValueId) -> String {
        let (value, spec) = (self.value(id), self.spec(id));
        match id {
            ValueId::Band(_, _, _, BandParam::Frequency) => {
                format!("{} · {}", spec.format(value), freq_to_note(value))
            }
            ValueId::Effect(_, _, Param::Range) if value <= -99.95 => "All".into(),
            ValueId::Effect(_, _, Param::Speed) if value < 0.5 => "At once".into(),
            ValueId::Effect(_, _, Param::Speed) => format!("{value:.0} ms"),
            _ => spec.format(value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_round_trip() {
        for spec in [
            log(20.0, 20_000.0, 80.0, Unit::Hz),
            linear(-60.0, 24.0, 0.0, Unit::Db),
            bipolar(12.0),
            effect_spec(EffectKind::Gate, Param::Range),
        ] {
            for norm in [0.0, 0.25, 0.5, 1.0] {
                assert!((spec.norm(spec.value(norm)) - norm).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn times_in_a_sound_read_as_they_are_typed() {
        let spec = linear(0.0, 600_000.0, 0.0, Unit::Time);
        assert_eq!(spec.format(3250.0), "3.25 s");
        assert_eq!(spec.format(83_500.0), "1:23.50");
        assert_eq!(spec.format(119_999.0), "2:00.00");
        assert_eq!(spec.parse("1:23.5"), Some(83_500.0));
        assert_eq!(spec.parse("3.25 s"), Some(3250.0));
        assert_eq!(spec.parse("11:00"), Some(600_000.0));
        assert_eq!(spec.parse("later"), None);
    }

    #[test]
    fn reads_typed_values() {
        let hz = log(20.0, 20_000.0, 80.0, Unit::Hz);
        assert_eq!(hz.parse("3.5k"), Some(3500.0));
        assert_eq!(hz.parse("5"), Some(20.0));
        assert_eq!(hz.parse("A4"), Some(440.0));
        assert_eq!(bipolar(24.0).parse("−6,5 dB"), Some(-6.5));
        assert_eq!(
            linear(0.0, 1.0, 1.0, Unit::Fraction).parse("40%"),
            Some(0.4)
        );
        let pitch = effect_spec(EffectKind::Pitch, Param::Semitones);
        assert_eq!(pitch.parse("-12 st"), Some(-12.0));
        assert_eq!(pitch.format(7.0), "+7 st");
        assert_eq!(pitch.rest(), 0.5);
        assert_eq!(hz.parse("loud"), None);
        assert_eq!(bipolar(24.0).format(-0.01), "0.0 dB");
        assert_eq!(bipolar(24.0).rest(), 0.5);
        assert_eq!(linear(-60.0, 0.0, -18.0, Unit::Db).rest(), 0.0);
    }
}
