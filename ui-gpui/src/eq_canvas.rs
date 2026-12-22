//! Pro-Q-inspired 120 FPS GPU Parametric EQ canvas:
//! - Live FFT spectrum analyzer overlay (from `yap-engine` shared memory)
//! - Individual colored shaded fill for the selected band
//! - Dual-pass bloom + sharp composite response stroke
//! - Draggable colored band nodes with musical pitch note lookup

use std::f64::consts::{FRAC_1_SQRT_2, PI};

use gpui::{
    Bounds, Hsla, PathBuilder, Pixels, Point, Window, canvas, fill, point, prelude::*, px, rgba,
    size,
};

use crate::chain_types::{EqBand, EqShape};
use crate::theme::{Palette, ThemeMode};

pub const MIN_FREQ: f64 = 20.0;
pub const MAX_FREQ: f64 = 20_000.0;
pub const RANGE_DB: f64 = 18.0;
const SAMPLE_RATE: f64 = 48_000.0;

pub const BAND_COLORS: [u32; 8] = [
    0xFF6B6B, // 1 coral
    0xFFA94D, // 2 amber
    0xFFD43B, // 3 gold
    0x69DB7C, // 4 mint
    0x4DABF7, // 5 sky
    0xB197FC, // 6 violet
    0xF783AC, // 7 pink
    0x66D9E8, // 8 cyan
];

pub fn freq_to_note(freq: f32) -> String {
    if freq < 16.0 {
        return String::new();
    }
    let midi = (69.0 + 12.0 * (freq / 440.0).log2()).round() as i32;
    let names = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    let name = names[midi.rem_euclid(12) as usize];
    let octave = midi.div_euclid(12) - 1;
    format!("{name}{octave}")
}

pub fn format_freq(freq: f32) -> String {
    if freq >= 1000.0 {
        format!("{:.1} kHz", freq / 1000.0)
    } else {
        format!("{:.0} Hz", freq)
    }
}

pub fn freq_to_x(freq: f64, bounds: Bounds<Pixels>) -> Pixels {
    let t = (freq.clamp(MIN_FREQ, MAX_FREQ).ln() - MIN_FREQ.ln()) / (MAX_FREQ.ln() - MIN_FREQ.ln());
    bounds.origin.x + bounds.size.width * t as f32
}

pub fn x_to_freq(x: Pixels, bounds: Bounds<Pixels>) -> f32 {
    let w = f32::from(bounds.size.width).max(1.0);
    let t = ((f32::from(x - bounds.origin.x)) / w).clamp(0.0, 1.0) as f64;
    (MIN_FREQ.ln() + t * (MAX_FREQ.ln() - MIN_FREQ.ln())).exp() as f32
}

pub fn db_to_y(db: f64, bounds: Bounds<Pixels>) -> Pixels {
    let t = (RANGE_DB - db.clamp(-RANGE_DB, RANGE_DB)) / (2.0 * RANGE_DB);
    bounds.origin.y + bounds.size.height * t as f32
}

pub fn y_to_db(y: Pixels, bounds: Bounds<Pixels>) -> f32 {
    let h = f32::from(bounds.size.height).max(1.0);
    let t = ((f32::from(y - bounds.origin.y)) / h).clamp(0.0, 1.0) as f64;
    (RANGE_DB - t * 2.0 * RANGE_DB) as f32
}

#[derive(Clone, Copy)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl Biquad {
    fn magnitude_sq(&self, freq: f64) -> f64 {
        let w = 2.0 * PI * freq / SAMPLE_RATE;
        let cw = w.cos();
        let c2w = (2.0 * w).cos();
        let sw = w.sin();
        let s2w = (2.0 * w).sin();
        let nr = self.b0 + self.b1 * cw + self.b2 * c2w;
        let ni = -(self.b1 * sw + self.b2 * s2w);
        let dr = 1.0 + self.a1 * cw + self.a2 * c2w;
        let di = -(self.a1 * sw + self.a2 * s2w);
        let num = nr * nr + ni * ni;
        let den = (dr * dr + di * di).max(1e-24);
        (num / den).max(1e-18)
    }
}

fn rbj_section(shape: EqShape, freq: f64, gain_db: f64, q: f64) -> Biquad {
    let f = freq.clamp(10.0, SAMPLE_RATE * 0.49);
    let q = q.clamp(0.1, 20.0);
    let w0 = 2.0 * PI * f / SAMPLE_RATE;
    let cos_w0 = w0.cos();
    let sin_w0 = w0.sin();
    let alpha = sin_w0 / (2.0 * q);
    let a = 10f64.powf(gain_db / 40.0);

    let (b0, b1, b2, a0, a1, a2) = match shape {
        EqShape::Bell => (
            1.0 + alpha * a,
            -2.0 * cos_w0,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cos_w0,
            1.0 - alpha / a,
        ),
        EqShape::LowShelf => {
            let beta = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) - (a - 1.0) * cos_w0 + beta),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0),
                a * ((a + 1.0) - (a - 1.0) * cos_w0 - beta),
                (a + 1.0) + (a - 1.0) * cos_w0 + beta,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0),
                (a + 1.0) + (a - 1.0) * cos_w0 - beta,
            )
        }
        EqShape::HighShelf => {
            let beta = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) + (a - 1.0) * cos_w0 + beta),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0),
                a * ((a + 1.0) + (a - 1.0) * cos_w0 - beta),
                (a + 1.0) - (a - 1.0) * cos_w0 + beta,
                2.0 * ((a - 1.0) - (a + 1.0) * cos_w0),
                (a + 1.0) - (a - 1.0) * cos_w0 - beta,
            )
        }
        EqShape::LowCut => (
            (1.0 + cos_w0) * 0.5,
            -(1.0 + cos_w0),
            (1.0 + cos_w0) * 0.5,
            1.0 + alpha,
            -2.0 * cos_w0,
            1.0 - alpha,
        ),
        EqShape::HighCut => (
            (1.0 - cos_w0) * 0.5,
            1.0 - cos_w0,
            (1.0 - cos_w0) * 0.5,
            1.0 + alpha,
            -2.0 * cos_w0,
            1.0 - alpha,
        ),
        EqShape::Notch => (
            1.0,
            -2.0 * cos_w0,
            1.0,
            1.0 + alpha,
            -2.0 * cos_w0,
            1.0 - alpha,
        ),
        EqShape::BandPass => (alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cos_w0, 1.0 - alpha),
        EqShape::TiltShelf => {
            let half = 10f64.powf((gain_db * 0.5) / 40.0);
            let beta = 2.0 * half.sqrt() * alpha;
            (
                half * ((half + 1.0) + (half - 1.0) * cos_w0 + beta),
                -2.0 * half * ((half - 1.0) + (half + 1.0) * cos_w0),
                half * ((half + 1.0) + (half - 1.0) * cos_w0 - beta),
                (half + 1.0) - (half - 1.0) * cos_w0 + beta,
                2.0 * ((half - 1.0) - (half + 1.0) * cos_w0),
                (half + 1.0) - (half - 1.0) * cos_w0 - beta,
            )
        }
    };

    Biquad {
        b0: b0 / a0,
        b1: b1 / a0,
        b2: b2 / a0,
        a1: a1 / a0,
        a2: a2 / a0,
    }
}

fn band_mag_sq(band: &EqBand, freq: f64) -> f64 {
    if !band.enabled {
        return 1.0;
    }
    match band.shape {
        EqShape::LowCut | EqShape::HighCut => {
            let stages = ((band.slope_db / 12.0).round() as usize).clamp(1, 4);
            let q = if stages == 1 {
                f64::from(band.q).max(0.5)
            } else {
                FRAC_1_SQRT_2
            };
            let sec = rbj_section(band.shape, f64::from(band.frequency_hz), 0.0, q);
            let single = sec.magnitude_sq(freq);
            let mut acc = 1.0;
            for _ in 0..stages {
                acc *= single;
            }
            acc
        }
        _ => rbj_section(
            band.shape,
            f64::from(band.frequency_hz),
            f64::from(band.gain_db),
            f64::from(band.q),
        )
        .magnitude_sq(freq),
    }
}

pub fn response_db_at(bands: &[EqBand], freq: f64) -> f64 {
    let mut mag_sq = 1.0f64;
    for band in bands {
        mag_sq *= band_mag_sq(band, freq);
    }
    10.0 * mag_sq.max(1e-12).log10()
}

pub fn hit_test_band(
    bands: &[EqBand],
    bounds: Bounds<Pixels>,
    pos: Point<Pixels>,
) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for (idx, band) in bands.iter().enumerate() {
        let bx = freq_to_x(f64::from(band.frequency_hz), bounds);
        let by = db_to_y(
            match band.shape {
                EqShape::LowCut | EqShape::HighCut => 0.0,
                _ => f64::from(band.gain_db),
            },
            bounds,
        );
        let dx = f32::from(pos.x - bx);
        let dy = f32::from(pos.y - by);
        let dist = (dx * dx + dy * dy).sqrt();
        if dist <= 18.0 && best.is_none_or(|(_, d)| dist < d) {
            best = Some((idx, dist));
        }
    }
    best.map(|(i, _)| i)
}

pub fn render_eq_canvas(
    bands: Vec<EqBand>,
    selected_band: usize,
    spectrum: Option<Vec<f32>>,
    palette: Palette,
    on_bounds: impl Fn(Bounds<Pixels>) + 'static,
) -> impl IntoElement {
    canvas(
        move |bounds, _window, _cx| {
            on_bounds(bounds);
            bounds
        },
        move |bounds, _prepaint, window: &mut Window, _cx| {
            if f32::from(bounds.size.width) < 8.0 || f32::from(bounds.size.height) < 8.0 {
                return;
            }
            let light = palette.mode == ThemeMode::Light;
            let grid_line: Hsla = if light {
                rgba(0x00000012).into()
            } else {
                rgba(0xFFFFFF10).into()
            };
            let zero_line: Hsla = if light {
                rgba(0x00000028).into()
            } else {
                rgba(0xFFFFFF24).into()
            };

            // Horizontal dB lines
            for db in [-18.0, -9.0, 0.0, 9.0, 18.0] {
                let y = db_to_y(db, bounds);
                window.paint_quad(fill(
                    Bounds::new(point(bounds.origin.x, y), size(bounds.size.width, px(1.0))),
                    if db == 0.0 { zero_line } else { grid_line },
                ));
            }
            // Vertical log frequency lines
            for freq in [50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0] {
                let x = freq_to_x(freq, bounds);
                window.paint_quad(fill(
                    Bounds::new(point(x, bounds.origin.y), size(px(1.0), bounds.size.height)),
                    grid_line,
                ));
            }

            // Live FFT spectrum analyzer overlay (from yap-engine AnalysisMemory)
            if let Some(bins) = &spectrum {
                if bins.len() >= 2 {
                    let bottom_y = bounds.origin.y + bounds.size.height;
                    let mut spec_fill = PathBuilder::fill();
                    spec_fill.move_to(point(bounds.origin.x, bottom_y));
                    for (i, &db) in bins.iter().enumerate() {
                        let t = i as f32 / (bins.len() - 1) as f32;
                        let x = bounds.origin.x + bounds.size.width * t;
                        // Map -90..0 dB onto canvas height
                        let norm = ((db + 90.0) / 90.0).clamp(0.0, 1.0);
                        let y = bottom_y - bounds.size.height * norm;
                        spec_fill.line_to(point(x, y));
                    }
                    spec_fill.line_to(point(bounds.origin.x + bounds.size.width, bottom_y));
                    spec_fill.line_to(point(bounds.origin.x, bottom_y));
                    if let Ok(path) = spec_fill.build() {
                        let col: Hsla = if light {
                            rgba(0x3F730016).into()
                        } else {
                            rgba(0xA6FF0014).into()
                        };
                        window.paint_path(path, col);
                    }
                }
            }

            const SAMPLES: usize = 200;
            let zero_y = db_to_y(0.0, bounds);

            // Individual shaded curve for the currently selected band (FabFilter Pro-Q style)
            if let Some(active) = bands.get(selected_band) {
                if active.enabled {
                    let band_hex = BAND_COLORS[selected_band % BAND_COLORS.len()];
                    let mut band_fill = PathBuilder::fill();
                    let mut band_pts = Vec::with_capacity(SAMPLES);
                    band_fill.move_to(point(bounds.origin.x, zero_y));
                    for i in 0..SAMPLES {
                        let t = i as f64 / (SAMPLES - 1) as f64;
                        let freq = (MIN_FREQ.ln() + t * (MAX_FREQ.ln() - MIN_FREQ.ln())).exp();
                        let db = 10.0 * band_mag_sq(active, freq).max(1e-12).log10();
                        let pt = point(freq_to_x(freq, bounds), db_to_y(db, bounds));
                        band_pts.push(pt);
                        band_fill.line_to(pt);
                    }
                    band_fill.line_to(point(bounds.origin.x + bounds.size.width, zero_y));
                    band_fill.line_to(point(bounds.origin.x, zero_y));
                    if let Ok(path) = band_fill.build() {
                        let tint: Hsla =
                            rgba((band_hex << 8) | if light { 0x24 } else { 0x28 }).into();
                        window.paint_path(path, tint);
                    }
                    let mut band_stroke = PathBuilder::stroke(px(1.25));
                    if let Some((first, rest)) = band_pts.split_first() {
                        band_stroke.move_to(*first);
                        for p in rest {
                            band_stroke.line_to(*p);
                        }
                    }
                    if let Ok(path) = band_stroke.build() {
                        let line_col: Hsla = rgba((band_hex << 8) | 0x88).into();
                        window.paint_path(path, line_col);
                    }
                }
            }

            // Composite EQ curve points
            let mut curve_points = Vec::with_capacity(SAMPLES);
            for i in 0..SAMPLES {
                let t = i as f64 / (SAMPLES - 1) as f64;
                let freq = (MIN_FREQ.ln() + t * (MAX_FREQ.ln() - MIN_FREQ.ln())).exp();
                let db = response_db_at(&bands, freq);
                curve_points.push(point(freq_to_x(freq, bounds), db_to_y(db, bounds)));
            }

            // Soft composite fill
            let mut fill_builder = PathBuilder::fill();
            fill_builder.move_to(point(bounds.origin.x, zero_y));
            for p in &curve_points {
                fill_builder.line_to(*p);
            }
            fill_builder.line_to(point(bounds.origin.x + bounds.size.width, zero_y));
            fill_builder.line_to(point(bounds.origin.x, zero_y));
            if let Ok(path) = fill_builder.build() {
                let mut accent_fill = palette.accent;
                accent_fill.a = if light { 0.10 } else { 0.12 };
                window.paint_path(path, accent_fill);
            }

            // Soft GPU bloom pass behind the composite stroke
            if !light {
                let mut glow_builder = PathBuilder::stroke(px(6.0));
                if let Some((first, rest)) = curve_points.split_first() {
                    glow_builder.move_to(*first);
                    for p in rest {
                        glow_builder.line_to(*p);
                    }
                }
                if let Ok(path) = glow_builder.build() {
                    let mut glow = palette.accent;
                    glow.a = 0.16;
                    window.paint_path(path, glow);
                }
            }

            // Crisp 2.2px foreground composite stroke
            let mut stroke_builder = PathBuilder::stroke(px(2.2));
            if let Some((first, rest)) = curve_points.split_first() {
                stroke_builder.move_to(*first);
                for p in rest {
                    stroke_builder.line_to(*p);
                }
            }
            if let Ok(path) = stroke_builder.build() {
                window.paint_path(path, palette.accent);
            }

            // Band nodes
            for (idx, band) in bands.iter().enumerate() {
                let bx = freq_to_x(f64::from(band.frequency_hz), bounds);
                let by = db_to_y(
                    match band.shape {
                        EqShape::LowCut | EqShape::HighCut => 0.0,
                        _ => f64::from(band.gain_db),
                    },
                    bounds,
                );
                let color_hex = BAND_COLORS[idx % BAND_COLORS.len()];
                let selected = idx == selected_band;
                if selected {
                    let halo: Hsla = rgba((color_hex << 8) | 0x3A).into();
                    let hr = px(15.0);
                    window.paint_quad(
                        fill(
                            Bounds::new(point(bx - hr, by - hr), size(hr * 2.0, hr * 2.0)),
                            halo,
                        )
                        .corner_radii(hr),
                    );
                }
                let r = if selected { px(9.5) } else { px(6.5) };
                let alpha = if band.enabled { 0xFF } else { 0x55 };
                let dot: Hsla = rgba((color_hex << 8) | alpha).into();
                window.paint_quad(
                    fill(
                        Bounds::new(point(bx - r, by - r), size(r * 2.0, r * 2.0)),
                        dot,
                    )
                    .corner_radii(r),
                );
                // Crisp inner dot on selected handle
                if selected {
                    let ir = px(3.0);
                    window.paint_quad(
                        fill(
                            Bounds::new(point(bx - ir, by - ir), size(ir * 2.0, ir * 2.0)),
                            rgba(0x101410CC),
                        )
                        .corner_radii(ir),
                    );
                }
            }
        },
    )
    .size_full()
}
