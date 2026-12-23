//! The filters of yap's equalizer. The engine runs them and the app draws
//! their response, so the curve on screen is what is heard, at any rate.

use std::f64::consts::{FRAC_1_SQRT_2, PI};
use std::ops::Deref;

use serde::{Deserialize, Serialize};

/// Steepness a cut can have, in dB/octave.
pub const CUT_SLOPES: [f32; 8] = [6.0, 12.0, 18.0, 24.0, 36.0, 48.0, 72.0, 96.0];

/// Most filter sections one band runs: a 96 dB/octave cut is eight biquads.
pub const MAX_SECTIONS: usize = 8;

/// Filter shape of one parametric EQ band.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EqShape {
    #[default]
    Bell,
    LowShelf,
    HighShelf,
    /// High-pass with the band's slope.
    LowCut,
    /// Low-pass with the band's slope.
    HighCut,
    Notch,
    /// Passes only the band around its frequency, at unity gain on top.
    BandPass,
    /// Tilts the spectrum around its frequency: half the gain above, the
    /// opposite half below.
    TiltShelf,
}

impl EqShape {
    /// Whether the band's gain does something.
    pub fn has_gain(self) -> bool {
        matches!(
            self,
            Self::Bell | Self::LowShelf | Self::HighShelf | Self::TiltShelf
        )
    }

    /// Whether the band's gain can follow the level.
    pub fn can_be_dynamic(self) -> bool {
        matches!(self, Self::Bell | Self::LowShelf | Self::HighShelf)
    }

    pub fn is_cut(self) -> bool {
        matches!(self, Self::LowCut | Self::HighCut)
    }
}

/// The part of a stereo signal a band works on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Placement {
    #[default]
    Stereo,
    Left,
    Right,
    /// What both sides share, such as a voice.
    Mid,
    /// What differs between them, such as the width of a room.
    Side,
}

impl Placement {
    pub fn is_stereo(&self) -> bool {
        *self == Self::Stereo
    }
}

/// One second-order filter section, normalised so that `a0` is 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Section {
    pub b: [f64; 3],
    pub a: [f64; 2],
}

/// A frequency at a sample rate, prepared for asking many filters about it.
#[derive(Debug, Clone, Copy)]
pub struct Tone {
    cos: [f64; 2],
    sin: [f64; 2],
}

impl Tone {
    pub fn new(hz: f64, rate: f64) -> Self {
        let w = 2.0 * PI * hz / rate;
        Self {
            cos: [w.cos(), (2.0 * w).cos()],
            sin: [w.sin(), (2.0 * w).sin()],
        }
    }
}

/// How a filter changes a tone: a complex factor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Response {
    pub re: f64,
    pub im: f64,
}

impl Response {
    pub const FLAT: Self = Self { re: 1.0, im: 0.0 };

    pub fn then(self, next: Self) -> Self {
        Self {
            re: self.re * next.re - self.im * next.im,
            im: self.re * next.im + self.im * next.re,
        }
    }

    /// With `wet` of 0 to 1 processed and the rest left as it was.
    pub fn blended(self, wet: f64) -> Self {
        Self {
            re: 1.0 + (self.re - 1.0) * wet,
            im: self.im * wet,
        }
    }

    pub fn db(self) -> f64 {
        10.0 * (self.re * self.re + self.im * self.im).max(1e-20).log10()
    }
}

impl Section {
    /// Independently implemented RBJ "Audio EQ Cookbook" equations; see docs/M2.md.
    pub fn design(shape: EqShape, hz: f32, gain_db: f32, q: f32, rate: f64) -> Self {
        let omega = 2.0 * PI * f64::from(hz).min(rate * 0.45) / rate;
        let (sin, cos) = omega.sin_cos();
        let alpha = sin / (2.0 * f64::from(q));
        let a = 10.0f64.powf(f64::from(gain_db) / 40.0);
        let shelf = 2.0 * a.sqrt() * alpha;
        let (b0, b1, b2, a0, a1, a2) = match shape {
            EqShape::Bell => (
                1.0 + alpha * a,
                -2.0 * cos,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos,
                1.0 - alpha / a,
            ),
            EqShape::LowShelf => (
                a * ((a + 1.0) - (a - 1.0) * cos + shelf),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                a * ((a + 1.0) - (a - 1.0) * cos - shelf),
                (a + 1.0) + (a - 1.0) * cos + shelf,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                (a + 1.0) + (a - 1.0) * cos - shelf,
            ),
            EqShape::HighShelf => (
                a * ((a + 1.0) + (a - 1.0) * cos + shelf),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                a * ((a + 1.0) + (a - 1.0) * cos - shelf),
                (a + 1.0) - (a - 1.0) * cos + shelf,
                2.0 * ((a - 1.0) - (a + 1.0) * cos),
                (a + 1.0) - (a - 1.0) * cos - shelf,
            ),
            EqShape::LowCut => (
                (1.0 + cos) / 2.0,
                -(1.0 + cos),
                (1.0 + cos) / 2.0,
                1.0 + alpha,
                -2.0 * cos,
                1.0 - alpha,
            ),
            EqShape::HighCut => (
                (1.0 - cos) / 2.0,
                1.0 - cos,
                (1.0 - cos) / 2.0,
                1.0 + alpha,
                -2.0 * cos,
                1.0 - alpha,
            ),
            EqShape::Notch => (1.0, -2.0 * cos, 1.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
            EqShape::BandPass => (alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
            // Two shelves; see `sections`. Alone it passes audio unchanged.
            EqShape::TiltShelf => (1.0, 0.0, 0.0, 1.0, 0.0, 0.0),
        };
        Self {
            b: [b0 / a0, b1 / a0, b2 / a0],
            a: [a1 / a0, a2 / a0],
        }
    }

    /// First-order (6 dB/octave) high- or low-pass, by the bilinear transform.
    pub fn first_order(high_pass: bool, hz: f32, rate: f64) -> Self {
        let omega = 2.0 * PI * f64::from(hz).min(rate * 0.45) / rate;
        let k = (omega / 2.0).tan();
        let (b0, b1) = if high_pass {
            (1.0 / (1.0 + k), -1.0 / (1.0 + k))
        } else {
            (k / (1.0 + k), k / (1.0 + k))
        };
        Self {
            b: [b0, b1, 0.0],
            a: [(k - 1.0) / (k + 1.0), 0.0],
        }
    }

    pub fn response(&self, tone: Tone) -> Response {
        let ([c1, c2], [s1, s2]) = (tone.cos, tone.sin);
        let [b0, b1, b2] = self.b;
        let [a1, a2] = self.a;
        let (nr, ni) = (b0 + b1 * c1 + b2 * c2, -(b1 * s1 + b2 * s2));
        let (dr, di) = (1.0 + a1 * c1 + a2 * c2, -(a1 * s1 + a2 * s2));
        let size = (dr * dr + di * di).max(1e-30);
        Response {
            re: (nr * dr + ni * di) / size,
            im: (ni * dr - nr * di) / size,
        }
    }
}

/// The filter sections of one band, which run one after another.
#[derive(Debug, Clone, Copy)]
pub struct Sections {
    list: [Section; MAX_SECTIONS],
    count: usize,
}

impl Deref for Sections {
    type Target = [Section];
    fn deref(&self) -> &[Section] {
        &self.list[..self.count]
    }
}

impl Sections {
    fn push(&mut self, section: Section) {
        self.list[self.count] = section;
        self.count += 1;
    }

    pub fn response(&self, tone: Tone) -> Response {
        self.iter().fold(Response::FLAT, |all, section| {
            all.then(section.response(tone))
        })
    }
}

/// The sections of a band. `slope_db` is the steepness of a cut, one of
/// [`CUT_SLOPES`]; other shapes ignore it.
pub fn sections(
    shape: EqShape,
    hz: f32,
    gain_db: f32,
    q: f32,
    slope_db: f32,
    rate: f64,
) -> Sections {
    let mut all = Sections {
        list: [Section {
            b: [1.0, 0.0, 0.0],
            a: [0.0, 0.0],
        }; MAX_SECTIONS],
        count: 0,
    };
    match shape {
        EqShape::LowCut | EqShape::HighCut => {
            let high_pass = shape == EqShape::LowCut;
            let order = ((slope_db / 6.0).round() as usize).clamp(1, 2 * MAX_SECTIONS);
            if order % 2 == 1 {
                all.push(Section::first_order(high_pass, hz, rate));
            }
            // Butterworth pole pairs. The band's Q sets the resonance of
            // the sharpest pair, so 0.707 is a plain Butterworth response
            // and a 12 dB/octave cut is exactly the single biquad at Q.
            let pairs = order / 2;
            for k in 0..pairs {
                let theta = if order.is_multiple_of(2) {
                    (2 * k + 1) as f64 * PI / (2 * order) as f64
                } else {
                    (k + 1) as f64 * PI / order as f64
                };
                let mut section_q = 1.0 / (2.0 * theta.cos());
                if k + 1 == pairs {
                    section_q *= f64::from(q) / FRAC_1_SQRT_2;
                }
                all.push(Section::design(shape, hz, 0.0, section_q as f32, rate));
            }
        }
        EqShape::TiltShelf => {
            let half = gain_db / 2.0;
            all.push(Section::design(EqShape::LowShelf, hz, -half, q, rate));
            all.push(Section::design(EqShape::HighShelf, hz, half, q, rate));
        }
        _ => all.push(Section::design(shape, hz, gain_db, q, rate)),
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db(shape: EqShape, gain: f32, slope: f32, hz: f64) -> f64 {
        sections(shape, 1000.0, gain, 0.707, slope, 48_000.0)
            .response(Tone::new(hz, 48_000.0))
            .db()
    }

    #[test]
    fn every_cut_is_3_db_down_at_its_frequency_and_as_steep_as_it_says() {
        for slope in CUT_SLOPES {
            for shape in [EqShape::LowCut, EqShape::HighCut] {
                let at = db(shape, 0.0, slope, 1000.0);
                assert!((at + 3.01).abs() < 0.05, "{shape:?} {slope}: {at}");
            }
            // Between two and three octaves below it. Steeper ones are at the
            // bottom of what `db` tells apart there.
            if slope <= 48.0 {
                let cut = |hz| db(EqShape::LowCut, 0.0, slope, hz);
                let fall = cut(250.0) - cut(125.0);
                assert!((fall - f64::from(slope)).abs() < 1.5, "{slope}: {fall}");
            }
        }
    }

    #[test]
    fn a_tilt_turns_the_two_ends_opposite_ways() {
        assert!((db(EqShape::TiltShelf, 6.0, 12.0, 20.0) + 3.0).abs() < 0.1);
        assert!(db(EqShape::TiltShelf, 6.0, 12.0, 1000.0).abs() < 0.1);
        assert!((db(EqShape::TiltShelf, 6.0, 12.0, 18_000.0) - 3.0).abs() < 0.1);
    }

    #[test]
    fn half_the_amount_blends_with_the_untouched_sound() {
        let half = Response { re: 3.0, im: 0.0 }.blended(0.5);
        assert_eq!(half, Response { re: 2.0, im: 0.0 });
        assert_eq!(Response { re: 0.0, im: 0.7 }.blended(0.0), Response::FLAT);
    }
}
