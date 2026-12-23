//! How the footer shows the levels going in and out: as bars, as a sound wave
//! that runs by, or as the spectrum old music players had in their display.

use std::collections::VecDeque;

use gpui::{Bounds, Hsla, Window, canvas, fill, point, prelude::*, size};

use crate::ipc::SPECTRUM_BINS;
use crate::scale::{dp, px};
use crate::theme::Palette;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LevelStyle {
    #[default]
    Bars,
    Waves,
    Classic,
}

impl LevelStyle {
    pub const ALL: [Self; 3] = [Self::Bars, Self::Waves, Self::Classic];

    pub fn label(self) -> &'static str {
        match self {
            Self::Bars => "Bars",
            Self::Waves => "Waves",
            Self::Classic => "Classic",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Self::Bars => "How loud it is",
            Self::Waves => "The last few seconds",
            Self::Classic => "The spectrum, with falling peaks",
        }
    }

    pub fn from_label(label: Option<&str>) -> Self {
        Self::ALL
            .into_iter()
            .find(|style| Some(style.label()) == label)
            .unwrap_or_default()
    }
}

/// Seconds between two bars of the wave.
const BEAT: f32 = 0.055;
/// More than the widest wave has room for.
const KEPT: usize = 160;
const BANDS: usize = 24;
/// The bins the bands share: about 45 Hz to 14 kHz.
const FIRST_BIN: usize = 30;
const LAST_BIN: usize = 242;
/// The quietest and loudest the spectrum shows, in dB.
const QUIET_DB: f32 = -78.0;
const LOUD_DB: f32 = -18.0;

/// What one side of the levels did lately.
#[derive(Debug, Clone, Default)]
pub struct Trace {
    /// Meter positions, the newest last.
    wave: VecDeque<f32>,
    /// The loudest since the last one was added.
    top: f32,
    since: f32,
    bands: [f32; BANDS],
    peaks: [f32; BANDS],
    falling: [f32; BANDS],
}

impl Trace {
    pub fn advance(&mut self, level: f32, spectrum: Option<&[f32]>, dt: f32) {
        self.top = self.top.max(level.clamp(0.0, 1.0));
        self.since += dt;
        while self.since >= BEAT {
            self.since -= BEAT;
            self.wave.push_back(self.top);
            self.top = 0.0;
            if self.wave.len() > KEPT {
                self.wave.pop_front();
            }
        }

        let wanted = spectrum.map(bands).unwrap_or_default();
        let toward = |time: f32| 1.0 - (-dt / time).exp();
        for (band, to) in wanted.into_iter().enumerate() {
            let at = &mut self.bands[band];
            *at += (to - *at) * toward(if to > *at { 0.025 } else { 0.11 });
            if to <= 0.0 && *at < 0.004 {
                *at = 0.0;
            }
            // A peak drops like something let go of.
            let (peak, speed) = (&mut self.peaks[band], &mut self.falling[band]);
            *speed += 1.5 * dt;
            *peak -= *speed * dt;
            if *peak <= *at {
                (*peak, *speed) = (*at, 0.0);
            }
        }
    }

    /// Nothing left to see or to move.
    pub fn is_resting(&self) -> bool {
        self.top <= 0.0
            && self.wave.iter().all(|level| *level <= 0.0)
            && self.peaks.iter().all(|peak| *peak <= 0.0)
    }
}

/// The loudest of each band, 0 to 1.
fn bands(spectrum: &[f32]) -> [f32; BANDS] {
    let mut bands = [0.0; BANDS];
    if spectrum.len() < SPECTRUM_BINS {
        return bands;
    }
    let step = (LAST_BIN - FIRST_BIN) as f32 / BANDS as f32;
    for (index, band) in bands.iter_mut().enumerate() {
        let from = FIRST_BIN + (index as f32 * step) as usize;
        let to = FIRST_BIN + ((index + 1) as f32 * step) as usize;
        let db = spectrum[from..to]
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max);
        *band = ((db - QUIET_DB) / (LOUD_DB - QUIET_DB)).clamp(0.0, 1.0);
    }
    bands
}

/// The accent, or a warning where it gets loud.
fn heat(at: f32, p: Palette) -> Hsla {
    match at {
        at if at > 0.95 => p.red,
        at if at > 0.82 => p.amber,
        _ => p.accent,
    }
}

/// The last few seconds, running from right to left.
pub fn render_wave(trace: &Trace, p: Palette) -> impl IntoElement + use<> {
    let wave = trace.wave.clone();
    let shift = (trace.since / BEAT).clamp(0.0, 1.0);
    canvas(
        |_, _, _| (),
        move |bounds, _, window: &mut Window, _| {
            let (width, height) = (dp(bounds.size.width), dp(bounds.size.height));
            let (bar, pitch) = (3.0, 5.0);
            let middle = dp(bounds.origin.y) + height / 2.0;
            let count = (width / pitch) as usize;
            for back in 0..count {
                let level = wave
                    .len()
                    .checked_sub(back + 1)
                    .map_or(0.0, |index| wave[index]);
                let x = width - bar - (back as f32 + shift) * pitch;
                if x < 0.0 {
                    break;
                }
                // Comes in at the right and goes out at the left.
                let edge = (x / 28.0).min(1.0) * ((width - bar - x) / pitch).min(1.0);
                let tall = (level * level * height).max(bar);
                let color = if level > 0.02 {
                    heat(level, p).opacity(edge)
                } else {
                    p.rail
                };
                window.paint_quad(
                    fill(
                        Bounds::new(
                            point(bounds.origin.x + px(x), px(middle - tall / 2.0)),
                            size(px(bar), px(tall)),
                        ),
                        color,
                    )
                    .corner_radii(px(bar / 2.0)),
                );
            }
        },
    )
    .size_full()
}

/// Columns of small blocks, the bass at the left, each with its peak.
pub fn render_classic(trace: &Trace, p: Palette) -> impl IntoElement + use<> {
    let (bands, peaks) = (trace.bands, trace.peaks);
    canvas(
        |_, _, _| (),
        move |bounds, _, window: &mut Window, _| {
            let (width, height) = (dp(bounds.size.width), dp(bounds.size.height));
            let (block, gap) = if height < 24.0 {
                (2.0, 1.0)
            } else {
                (3.0, 1.0)
            };
            let rows = ((height + gap) / (block + gap)).floor().max(1.0);
            // Neighbouring bands share a column where there is no room for all.
            let columns = ((width / 6.0) as usize).clamp(1, BANDS);
            let pitch = (width / columns as f32).min(14.0);
            let wide = pitch - 1.5;
            let bottom = dp(bounds.origin.y) + height;
            let mut paint = |column: usize, row: f32, color: Hsla| {
                let y = bottom - (row + 1.0) * block - row * gap;
                window.paint_quad(fill(
                    Bounds::new(
                        point(bounds.origin.x + px(column as f32 * pitch), px(y)),
                        size(px(wide), px(block)),
                    ),
                    color,
                ));
            };
            for column in 0..columns {
                let shared = column * BANDS / columns..(column + 1) * BANDS / columns;
                let top =
                    |of: &[f32; BANDS]| of[shared.clone()].iter().copied().fold(0.0, f32::max);
                let lit = (top(&bands) * rows).round();
                let peak = (top(&peaks) * rows).round();
                paint(column, 0.0, p.rail);
                for row in 0..lit as usize {
                    let at = (row as f32 + 1.0) / rows;
                    paint(column, row as f32, p.accent.opacity(0.55 + 0.45 * at));
                }
                if peak > lit.max(1.0) {
                    paint(column, peak - 1.0, p.text_primary.opacity(0.8));
                }
            }
        },
    )
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_come_back_from_their_names() {
        for style in LevelStyle::ALL {
            assert_eq!(LevelStyle::from_label(Some(style.label())), style);
        }
        assert_eq!(LevelStyle::from_label(Some("Dots")), LevelStyle::Bars);
        assert_eq!(LevelStyle::from_label(None), LevelStyle::Bars);
    }

    #[test]
    fn peaks_hang_above_their_band_and_everything_comes_to_rest() {
        let mut trace = Trace::default();
        let loud = [LOUD_DB; SPECTRUM_BINS];
        for _ in 0..30 {
            trace.advance(0.8, Some(&loud), 0.016);
        }
        assert!(trace.bands.iter().all(|band| *band > 0.95));
        for _ in 0..12 {
            trace.advance(0.0, Some(&[-120.0; SPECTRUM_BINS]), 0.016);
        }
        for band in 0..BANDS {
            assert!(trace.peaks[band] > trace.bands[band] + 0.3);
        }
        assert!(!trace.is_resting());
        for _ in 0..900 {
            trace.advance(0.0, None, 0.016);
        }
        assert!(trace.is_resting());
        assert!(trace.wave.len() <= KEPT);
    }

    #[test]
    fn a_tone_lights_its_own_band() {
        let mut spectrum = [-120.0; SPECTRUM_BINS];
        spectrum[FIRST_BIN] = LOUD_DB;
        let low = bands(&spectrum);
        assert!(low[0] == 1.0 && low[1..].iter().all(|band| *band == 0.0));
        assert_eq!(bands(&[]), [0.0; BANDS]);
    }
}
