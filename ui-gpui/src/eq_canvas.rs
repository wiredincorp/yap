//! Pro-Q-inspired 120 FPS GPU Parametric EQ canvas:
//! - Live FFT spectrum analyzer overlay (from `yap-engine` shared memory)
//! - Individual colored shaded fill for the selected band
//! - Dual-pass bloom + sharp composite response stroke
//! - Smooth curves that keep to the rounded corners
//! - Draggable colored band nodes with musical pitch note lookup

use std::f64::consts::{FRAC_1_SQRT_2, PI};

use gpui::{
    Bounds, Hsla, PathBuilder, Pixels, Point, Window, canvas, fill, point, prelude::*, rgba, size,
};

use crate::chain_types::{EqBand, EqShape};
use crate::scale::{dp, px};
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
    let w = dp(bounds.size.width).max(1.0);
    let t = ((dp(x - bounds.origin.x)) / w).clamp(0.0, 1.0) as f64;
    (MIN_FREQ.ln() + t * (MAX_FREQ.ln() - MIN_FREQ.ln())).exp() as f32
}

pub fn db_to_y(db: f64, bounds: Bounds<Pixels>) -> Pixels {
    let t = (RANGE_DB - db.clamp(-RANGE_DB, RANGE_DB)) / (2.0 * RANGE_DB);
    bounds.origin.y + bounds.size.height * t as f32
}

pub fn y_to_db(y: Pixels, bounds: Bounds<Pixels>) -> f32 {
    let h = dp(bounds.size.height).max(1.0);
    let t = ((dp(y - bounds.origin.y)) / h).clamp(0.0, 1.0) as f64;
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

/// A frequency, prepared for asking many filters about it.
#[derive(Clone, Copy)]
struct Tone {
    sin: [f64; 2],
    cos: [f64; 2],
}

impl Tone {
    fn new(freq: f64) -> Self {
        let w = 2.0 * PI * freq / SAMPLE_RATE;
        Self {
            sin: [w.sin(), (2.0 * w).sin()],
            cos: [w.cos(), (2.0 * w).cos()],
        }
    }
}

impl Biquad {
    fn magnitude_sq(&self, tone: Tone) -> f64 {
        let ([sw, s2w], [cw, c2w]) = (tone.sin, tone.cos);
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

/// A band as a filter, and how many times it is applied; `None` when off.
fn band_filter(band: &EqBand) -> Option<(Biquad, i32)> {
    if !band.enabled {
        return None;
    }
    let (freq, q) = (f64::from(band.frequency_hz), f64::from(band.q));
    Some(match band.shape {
        EqShape::LowCut | EqShape::HighCut => {
            let stages = ((band.slope_db / 12.0).round() as i32).clamp(1, 4);
            let q = if stages == 1 {
                q.max(0.5)
            } else {
                FRAC_1_SQRT_2
            };
            (rbj_section(band.shape, freq, 0.0, q), stages)
        }
        _ => (rbj_section(band.shape, freq, f64::from(band.gain_db), q), 1),
    })
}

fn response_db(filters: &[(Biquad, i32)], tone: Tone) -> f64 {
    let gain: f64 = filters
        .iter()
        .map(|(filter, stages)| filter.magnitude_sq(tone).powi(*stages))
        .product();
    10.0 * gain.max(1e-12).log10()
}

pub fn response_db_at(bands: &[EqBand], freq: f64) -> f64 {
    let filters: Vec<_> = bands.iter().filter_map(band_filter).collect();
    response_db(&filters, Tone::new(freq))
}

/// The rounding of the graph's corners.
pub const CORNER: f32 = 12.0;
/// The room above and below the range, so its ends are not cut off.
pub const MARGIN: f32 = 14.0;

/// Where 20 Hz to 20 kHz and the whole range of levels are in the graph.
fn plot_area(graph: Bounds<Pixels>) -> Bounds<Pixels> {
    let margin = px(MARGIN).min(graph.size.height / 4.0);
    Bounds::new(
        point(graph.origin.x, graph.origin.y + margin),
        size(graph.size.width, graph.size.height - margin * 2.0),
    )
}

/// How far a rounded corner cuts into the edge `from_side` away from the side.
fn corner_cut(from_side: Pixels, corner: Pixels) -> Pixels {
    let (at, r) = (f32::from(from_side).max(0.0), f32::from(corner));
    if at >= r {
        return gpui::px(0.0);
    }
    gpui::px(r - (r * r - (r - at) * (r - at)).max(0.0).sqrt())
}

/// Keeps a point inside the graph's rounded shape. GPUI clips drawing to the
/// rectangle alone, so a fill would show square corners.
fn inside(at: Point<Pixels>, graph: Bounds<Pixels>) -> Point<Pixels> {
    let x = at.x.max(graph.left()).min(graph.right());
    let cut = corner_cut((x - graph.left()).min(graph.right() - x), px(CORNER));
    point(x, at.y.max(graph.top() + cut).min(graph.bottom() - cut))
}

/// The value between points of the spectrum, on a smooth curve through them.
fn spectrum_at(bins: &[f32], t: f32) -> f32 {
    let at = t.clamp(0.0, 1.0) * (bins.len() - 1) as f32;
    let (i, f) = (at as isize, at.fract());
    let bin = |i: isize| bins[i.clamp(0, bins.len() as isize - 1) as usize];
    // A little of the neighbours takes the jitter out.
    let soft = |i: isize| (bin(i - 1) + 2.0 * bin(i) + bin(i + 1)) / 4.0;
    let [a, b, c, d] = [soft(i - 1), soft(i), soft(i + 1), soft(i + 2)];
    b + 0.5 * f * (c - a + f * (2.0 * a - 5.0 * b + 4.0 * c - d + f * (3.0 * (b - c) + d - a)))
}

fn draw_line(points: &[Point<Pixels>], width: f32, color: Hsla, window: &mut Window) {
    let Some((first, rest)) = points.split_first() else {
        return;
    };
    let mut path = PathBuilder::stroke(px(width));
    path.move_to(*first);
    for at in rest {
        path.line_to(*at);
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// Fills between a curve and the level `base`, within the graph's shape.
fn fill_under(
    points: &[Point<Pixels>],
    base: Pixels,
    graph: Bounds<Pixels>,
    color: Hsla,
    window: &mut Window,
) {
    let Some(first) = points.first() else {
        return;
    };
    let mut path = PathBuilder::fill();
    path.move_to(inside(point(first.x, base), graph));
    for at in points {
        path.line_to(inside(*at, graph));
    }
    // Back along the base, which follows the corners when it is the bottom.
    for at in points.iter().rev() {
        path.line_to(inside(point(at.x, base), graph));
    }
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

pub const GRID_DB: [(f64, &str); 5] = [
    (18.0, "+18"),
    (9.0, "+9"),
    (0.0, "0"),
    (-9.0, "−9"),
    (-18.0, "−18"),
];
pub const GRID_HZ: [(f64, &str); 8] = [
    (50.0, "50"),
    (100.0, "100"),
    (200.0, "200"),
    (500.0, "500"),
    (1000.0, "1k"),
    (2000.0, "2k"),
    (5000.0, "5k"),
    (10_000.0, "10k"),
];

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
        let dx = dp(pos.x - bx);
        let dy = dp(pos.y - by);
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
        move |graph, _window, _cx| {
            let plot = plot_area(graph);
            on_bounds(plot);
            plot
        },
        move |graph, bounds, window: &mut Window, _cx| {
            let width = dp(graph.size.width);
            if width < 8.0 || dp(graph.size.height) < 8.0 {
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

            for (db, _) in GRID_DB {
                let y = db_to_y(db, bounds);
                window.paint_quad(fill(
                    Bounds::new(point(graph.left(), y), size(graph.size.width, px(1.0))),
                    if db == 0.0 { zero_line } else { grid_line },
                ));
            }
            for (freq, _) in GRID_HZ {
                let x = freq_to_x(freq, bounds);
                window.paint_quad(fill(
                    Bounds::new(point(x, graph.top()), size(px(1.0), graph.size.height)),
                    grid_line,
                ));
            }

            // The live spectrum, -90 to 0 dB over the height of the graph.
            if let Some(bins) = spectrum.as_ref().filter(|bins| bins.len() >= 2) {
                let steps = (width / 2.0).ceil() as usize;
                let shape: Vec<_> = (0..=steps)
                    .map(|i| {
                        let t = i as f32 / steps as f32;
                        let level = ((spectrum_at(bins, t) + 90.0) / 90.0).clamp(0.0, 1.0);
                        point(
                            graph.left() + graph.size.width * t,
                            graph.bottom() - graph.size.height * level,
                        )
                    })
                    .collect();
                let color: Hsla = if light {
                    rgba(0x3F730016).into()
                } else {
                    rgba(0xA6FF0014).into()
                };
                fill_under(&shape, graph.bottom(), graph, color, window);
            }

            // Every other pixel, and exactly at each band, so that a narrow
            // band keeps its peak. The ends lie just outside.
            let mut freqs: Vec<f64> = (-2..=(width / 2.0).ceil() as i32 + 2)
                .map(|i| {
                    let t = f64::from(i) * 2.0 / f64::from(width);
                    MIN_FREQ * (MAX_FREQ / MIN_FREQ).powf(t)
                })
                .filter(|hz| *hz < SAMPLE_RATE * 0.49)
                .chain(bands.iter().map(|band| f64::from(band.frequency_hz)))
                .collect();
            freqs.sort_by(f64::total_cmp);
            let tones: Vec<(Pixels, Tone)> = freqs
                .iter()
                .map(|&hz| {
                    let t = (hz / MIN_FREQ).ln() / (MAX_FREQ / MIN_FREQ).ln();
                    (bounds.left() + bounds.size.width * t as f32, Tone::new(hz))
                })
                .collect();
            let curve = |filters: &[(Biquad, i32)]| -> Vec<Point<Pixels>> {
                tones
                    .iter()
                    .map(|(x, tone)| {
                        // A cut runs on below the range, out of the graph.
                        let db = response_db(filters, *tone).clamp(-40.0, 40.0);
                        let t = (RANGE_DB - db) / (2.0 * RANGE_DB);
                        point(*x, bounds.top() + bounds.size.height * t as f32)
                    })
                    .collect()
            };
            let zero_y = db_to_y(0.0, bounds);

            // The selected band by itself.
            if let Some(filter) = bands.get(selected_band).and_then(band_filter) {
                let hex = BAND_COLORS[selected_band % BAND_COLORS.len()] << 8;
                let shape = curve(&[filter]);
                let tint = rgba(hex | if light { 0x24 } else { 0x28 }).into();
                fill_under(&shape, zero_y, graph, tint, window);
                draw_line(&shape, 1.25, rgba(hex | 0x88).into(), window);
            }

            // All of them together.
            let filters: Vec<_> = bands.iter().filter_map(band_filter).collect();
            let shape = curve(&filters);
            let tint = palette.accent.alpha(if light { 0.10 } else { 0.12 });
            fill_under(&shape, zero_y, graph, tint, window);
            if !light {
                draw_line(&shape, 6.0, palette.accent.alpha(0.16), window);
            }
            draw_line(&shape, 2.2, palette.accent, window);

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

#[cfg(test)]
mod tests {
    use super::*;

    fn graph() -> Bounds<Pixels> {
        let at = |v| gpui::px(v);
        Bounds::new(point(at(10.0), at(20.0)), size(at(600.0), at(300.0)))
    }

    #[test]
    fn fills_keep_to_the_rounded_corners() {
        let (graph, corner) = (graph(), gpui::px(CORNER));
        let bottom_left = inside(point(graph.left(), graph.bottom()), graph);
        assert_eq!(bottom_left.y, graph.bottom() - corner);
        let past_corner = point(graph.left() + corner, graph.bottom());
        assert_eq!(inside(past_corner, graph), past_corner);
        let outside = inside(point(gpui::px(-50.0), gpui::px(100.0)), graph);
        assert_eq!(outside.x, graph.left());
    }

    #[test]
    fn a_band_peaks_at_its_own_gain() {
        let band = EqBand {
            frequency_hz: 2300.0,
            gain_db: 6.0,
            q: 8.0,
            ..Default::default()
        };
        let filters = [band_filter(&band).unwrap()];
        assert!((response_db(&filters, Tone::new(2300.0)) - 6.0).abs() < 0.01);
        assert!(response_db(&filters, Tone::new(100.0)).abs() < 0.1);
    }

    #[test]
    fn the_spectrum_runs_smoothly_through_its_points() {
        let flat = [-30.0; 16];
        assert!((spectrum_at(&flat, 0.37) + 30.0).abs() < 1e-4);
        let ramp: Vec<f32> = (0..16).map(|i| i as f32).collect();
        assert!((spectrum_at(&ramp, 0.5) - 7.5).abs() < 1e-4);
        assert!(spectrum_at(&ramp, 1.0).is_finite() && spectrum_at(&ramp, 0.0) >= 0.0);
    }

    #[test]
    fn the_plot_leaves_room_for_its_ends() {
        let (graph, plot) = (graph(), plot_area(graph()));
        assert!(db_to_y(18.0, plot) > graph.top() && db_to_y(-18.0, plot) < graph.bottom());
        assert_eq!(plot.size.width, graph.size.width);
    }
}
