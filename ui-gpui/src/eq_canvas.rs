//! The graph of a parametric EQ. Its curves come from the very filters the
//! engine runs, at the rate it runs them; the spectra are the sound just
//! before and just after the EQ, on a scale of their own at the right.

use gpui::{
    Bounds, Hsla, PathBuilder, Pixels, Point, Window, canvas, fill, point, prelude::*, rgba, size,
};
use yap_eq_design::{Placement, Response, Sections, Tone, sections};

use crate::chain_types::EqBand;
use crate::scale::{dp, px};
use crate::theme::{Palette, ThemeMode};

pub const MIN_FREQ: f64 = 20.0;
pub const MAX_FREQ: f64 = 20_000.0;
/// How far up and down the graph can go, in dB.
pub const RANGES: [f32; 4] = [3.0, 6.0, 12.0, 30.0];
/// How deep the scale of the spectra can go, in dB.
pub const DEPTHS: [f32; 3] = [60.0, 90.0, 120.0];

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

/// Reads a note as a frequency: "A4", "c#2", "Bb3+13" with cents.
pub fn note_to_freq(text: &str) -> Option<f32> {
    let mut chars = text.trim().chars().peekable();
    let letter = chars.next()?.to_ascii_lowercase();
    let mut semitone = match letter {
        'c' => 0,
        'd' => 2,
        'e' => 4,
        'f' => 5,
        'g' => 7,
        'a' => 9,
        'b' => 11,
        _ => return None,
    };
    match chars.peek() {
        Some('#') => semitone += 1,
        Some('b') => semitone -= 1,
        _ => {}
    }
    if matches!(chars.peek(), Some('#' | 'b')) {
        chars.next();
    }
    let rest: String = chars.collect();
    // The octave ends where the cents' sign begins.
    let cents_at = rest
        .char_indices()
        .skip(1)
        .find(|(_, c)| matches!(c, '+' | '-'))
        .map_or(rest.len(), |(at, _)| at);
    let octave: i32 = rest[..cents_at].parse().ok()?;
    let cents: f32 = match &rest[cents_at..] {
        "" => 0.0,
        cents => cents.parse().ok()?,
    };
    let from_a4 = (octave - 4) * 12 + semitone - 9;
    Some(440.0 * 2f32.powf((from_a4 as f32 + cents / 100.0) / 12.0))
}

/// Where frequencies and gains are in the graph.
#[derive(Clone, Copy)]
pub struct Plot {
    pub bounds: Bounds<Pixels>,
    /// The gain at its top; its bottom is as far below 0 dB.
    pub range: f32,
}

impl Plot {
    pub fn x(&self, hz: f64) -> Pixels {
        let t = (hz.max(1.0) / MIN_FREQ).ln() / (MAX_FREQ / MIN_FREQ).ln();
        self.bounds.left() + self.bounds.size.width * t as f32
    }

    pub fn hz(&self, x: Pixels) -> f32 {
        let t = dp(x - self.bounds.left()) / dp(self.bounds.size.width).max(1.0);
        (MIN_FREQ * (MAX_FREQ / MIN_FREQ).powf(f64::from(t.clamp(0.0, 1.0)))) as f32
    }

    pub fn y(&self, db: f64) -> Pixels {
        let t = (f64::from(self.range) - db) / f64::from(2.0 * self.range);
        self.bounds.top() + self.bounds.size.height * t as f32
    }

    pub fn db(&self, y: Pixels) -> f32 {
        let t = dp(y - self.bounds.top()) / dp(self.bounds.size.height).max(1.0);
        self.range * (1.0 - 2.0 * t.clamp(0.0, 1.0))
    }

    pub fn node(&self, band: &EqBand) -> Point<Pixels> {
        let gain = if band.shape.has_gain() {
            band.gain_db
        } else {
            0.0
        };
        let y = self.y(f64::from(gain.clamp(-self.range, self.range)));
        point(self.x(f64::from(band.frequency_hz)), y)
    }

    /// The band under the pointer.
    pub fn hit(&self, bands: &[EqBand], at: Point<Pixels>) -> Option<usize> {
        let away = |band: &EqBand| {
            let node = self.node(band);
            dp(at.x - node.x).hypot(dp(at.y - node.y))
        };
        (0..bands.len())
            .map(|index| (index, away(&bands[index])))
            .filter(|(_, away)| *away <= 16.0)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(index, _)| index)
    }
}

/// The filters of a band whose gain is moved by `moved` dB; none when off.
fn band_filter(band: &EqBand, moved: f32, rate: f64) -> Option<Sections> {
    band.enabled.then(|| {
        // The engine keeps a dynamic band's gain within this.
        let gain = if moved == 0.0 {
            band.gain_db
        } else {
            (band.gain_db + moved).clamp(-36.0, 36.0)
        };
        sections(
            band.shape,
            band.frequency_hz,
            gain,
            band.q,
            band.slope_db,
            rate,
        )
    })
}

fn response(filters: &[Sections], tone: Tone) -> Response {
    filters
        .iter()
        .fold(Response::FLAT, |all, f| all.then(f.response(tone)))
}

/// What the bands do together, at the usual rate and without their dynamics.
pub fn response_db_at(bands: &[EqBand], freq: f64) -> f64 {
    const RATE: f64 = 48_000.0;
    let filters: Vec<_> = bands
        .iter()
        .filter_map(|b| band_filter(b, 0.0, RATE))
        .collect();
    response(&filters, Tone::new(freq, RATE)).db()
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

/// Fills a closed outline within the graph's shape.
fn fill_shape(points: &[Point<Pixels>], graph: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let Some(first) = points.first() else {
        return;
    };
    let mut path = PathBuilder::fill();
    path.move_to(inside(*first, graph));
    for at in points {
        path.line_to(inside(*at, graph));
    }
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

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

/// The frequency of point `index` of a spectrum with `points` points.
fn point_hz(index: usize, points: usize) -> f64 {
    MIN_FREQ * (MAX_FREQ / MIN_FREQ).powf(index as f64 / (points - 1) as f64)
}

/// A spectrum tilted around 1 kHz. Speech and music fall off with frequency;
/// tilted by about as much they lie level, so what stands out can be seen.
pub fn tilted(levels: &[f32], db_per_octave: f32) -> Vec<f32> {
    let hz = |i| point_hz(i, levels.len());
    levels
        .iter()
        .enumerate()
        .map(|(i, level)| level + db_per_octave * (hz(i) / 1000.0).log2() as f32)
        .collect()
}

/// A peak that stands out of a spectrum, and the bell that covers it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Peak {
    pub hz: f32,
    pub level: f32,
    pub q: f32,
}

/// The peaks that stand at least 5 dB above what is around them.
pub fn peaks(levels: &[f32]) -> Vec<Peak> {
    const AROUND: usize = 22;
    const STANDS_OUT: f32 = 5.0;
    let count = levels.len();
    let octaves = (MAX_FREQ / MIN_FREQ).log2() as f32 / (count.max(2) - 1) as f32;
    let mut found = Vec::new();
    for i in 1..count.saturating_sub(1) {
        let top = levels[i];
        if top <= levels[i - 1] || top < levels[i + 1] || top < -110.0 {
            continue;
        }
        let left = &levels[i.saturating_sub(AROUND)..i];
        let right = &levels[i + 1..(i + 1 + AROUND).min(count)];
        let is_top = left.iter().chain(right).all(|level| *level <= top);
        let falls = |side: &[f32]| side.iter().copied().fold(top, f32::min) <= top - STANDS_OUT;
        if !is_top || !falls(left) || !falls(right) {
            continue;
        }
        // As wide as the peak is halfway down.
        let half = |level: &&f32| **level > top - 3.0;
        let wide =
            1 + left.iter().rev().take_while(half).count() + right.iter().take_while(half).count();
        let wide = wide as f32 * octaves;
        let q = 1.0 / (2.0 * (std::f32::consts::LN_2 / 2.0 * wide).sinh());
        found.push(Peak {
            hz: point_hz(i, count) as f32,
            level: top,
            q: q.clamp(0.7, 12.0),
        });
    }
    found
}

/// Everything the graph shows.
pub struct EqGraph {
    pub bands: Vec<EqBand>,
    pub selected: usize,
    /// All bands that change together, the selected one included.
    pub group: Vec<usize>,
    pub range: f32,
    pub rate: f64,
    /// How much of the EQ is heard, 0 to 1.
    pub wet: f64,
    /// How far each band's gain is moved now.
    pub moved: Vec<f32>,
    /// The spectra, tilted.
    pub before: Option<Vec<f32>>,
    pub after: Option<Vec<f32>>,
    pub depth: f32,
    /// The peak the pointer is on.
    pub peak: Option<Peak>,
    /// Two corners of the rectangle that selects bands.
    pub lasso: Option<(Point<Pixels>, Point<Pixels>)>,
}

/// The colours of the curves of one side alone.
fn side_color(placement: Placement, light: bool) -> Hsla {
    let hex = match (placement, light) {
        (Placement::Left, false) => 0xF1F3F5,
        (Placement::Left, true) => 0x495057,
        (Placement::Right, _) => 0xFA5252,
        (Placement::Mid, _) => 0x40C057,
        _ => 0x4DABF7,
    };
    rgba((hex << 8) | 0xFF).into()
}

pub fn render_eq_canvas(
    eq: EqGraph,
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
            let ink =
                |alpha: u32| -> Hsla { rgba((if light { 0 } else { 0xFFFFFF00 }) | alpha).into() };
            let plot = Plot {
                bounds,
                range: eq.range,
            };

            for third in -3..=3 {
                let y = plot.y(f64::from(eq.range) * f64::from(third) / 3.0);
                window.paint_quad(fill(
                    Bounds::new(point(graph.left(), y), size(graph.size.width, px(1.0))),
                    ink(if third == 0 { 0x26 } else { 0x10 }),
                ));
            }
            for (freq, _) in GRID_HZ {
                let line = Bounds::new(
                    point(plot.x(freq), graph.top()),
                    size(px(1.0), graph.size.height),
                );
                window.paint_quad(fill(line, ink(0x10)));
            }

            // The sound before the EQ is an area, after it a line on top.
            let shape = |levels: &Vec<f32>| -> Vec<Point<Pixels>> {
                let steps = (width / 1.5).ceil() as usize;
                (0..=steps)
                    .map(|i| {
                        let t = i as f32 / steps as f32;
                        let down = -spectrum_at(levels, t) / eq.depth;
                        let y = bounds.top() + bounds.size.height * down.max(-0.2);
                        point(graph.left() + graph.size.width * t, y.min(graph.bottom()))
                    })
                    .collect()
            };
            let heard = |levels: &&Vec<f32>| levels.len() >= 2;
            if let Some(before) = eq.before.as_ref().filter(heard) {
                let shape = shape(before);
                let alpha = if eq.after.is_some() { 0x14 } else { 0x20 };
                fill_under(&shape, graph.bottom(), graph, ink(alpha), window);
                draw_line(&shape, 1.0, ink(0x24), window);
            }
            if let Some(after) = eq.after.as_ref().filter(heard) {
                let shape = shape(after);
                let accent = palette.accent;
                fill_under(&shape, graph.bottom(), graph, accent.alpha(0.07), window);
                draw_line(&shape, 1.25, accent.alpha(0.45), window);
            }

            // Every other pixel, and exactly at each band, so that a narrow
            // band keeps its peak. The ends lie just outside.
            let mut freqs: Vec<f64> = (-2..=(width / 2.0).ceil() as i32 + 2)
                .map(|i| {
                    let t = f64::from(i) * 2.0 / f64::from(width);
                    MIN_FREQ * (MAX_FREQ / MIN_FREQ).powf(t)
                })
                .chain(eq.bands.iter().map(|band| f64::from(band.frequency_hz)))
                .filter(|hz| *hz < eq.rate * 0.499)
                .collect();
            freqs.sort_by(f64::total_cmp);
            let tones: Vec<(Pixels, Tone)> = freqs
                .iter()
                .map(|&hz| (plot.x(hz), Tone::new(hz, eq.rate)))
                .collect();
            // A cut runs on below the range, out of the graph.
            let far = f64::from(eq.range) * 2.0;
            let curve = |filters: &[Sections]| -> Vec<Point<Pixels>> {
                tones
                    .iter()
                    .map(|(x, tone)| {
                        let db = response(filters, *tone).blended(eq.wet).db();
                        point(*x, plot.y(db.clamp(-far, far)))
                    })
                    .collect()
            };
            let zero_y = plot.y(0.0);
            let moved = |index: usize| eq.moved.get(index).copied().unwrap_or(0.0);

            // The selected band by itself, and how far it can move.
            if let Some(band) = eq.bands.get(eq.selected)
                && let Some(filter) = band_filter(band, moved(eq.selected), eq.rate)
            {
                let hex = BAND_COLORS[eq.selected % BAND_COLORS.len()] << 8;
                if band.is_dynamic()
                    && let Some(end) = band_filter(band, band.range_db, eq.rate)
                    && let Some(rest) = band_filter(band, 0.0, eq.rate)
                {
                    let (mut area, end) = (curve(&[rest]), curve(&[end]));
                    draw_line(&end, 1.0, rgba(hex | 0x55).into(), window);
                    area.extend(end.into_iter().rev());
                    fill_shape(&area, graph, rgba(hex | 0x1E).into(), window);
                }
                let shape = curve(&[filter]);
                let tint = rgba(hex | if light { 0x24 } else { 0x28 }).into();
                fill_under(&shape, zero_y, graph, tint, window);
                draw_line(&shape, 1.25, rgba(hex | 0x88).into(), window);
            }

            // What the bands do together: to both sides, and to each side
            // that has bands of its own.
            let filters = |keep: &dyn Fn(Placement) -> bool| -> Vec<Sections> {
                let bands = eq.bands.iter().enumerate();
                bands
                    .filter(|(_, band)| keep(band.placement))
                    .filter_map(|(i, band)| band_filter(band, moved(i), eq.rate))
                    .collect()
            };
            for side in [
                Placement::Left,
                Placement::Right,
                Placement::Mid,
                Placement::Side,
            ] {
                if eq.bands.iter().any(|b| b.enabled && b.placement == side) {
                    let shape = curve(&filters(&|p| p == side || p.is_stereo()));
                    draw_line(&shape, 1.5, side_color(side, light).alpha(0.8), window);
                }
            }
            let shape = curve(&filters(&|p| p.is_stereo()));
            let tint = palette.accent.alpha(if light { 0.10 } else { 0.12 });
            fill_under(&shape, zero_y, graph, tint, window);
            if !light {
                draw_line(&shape, 6.0, palette.accent.alpha(0.16), window);
            }
            draw_line(&shape, 2.2, palette.accent, window);

            let dot = |at: Point<Pixels>, radius: f32, color: Hsla, window: &mut Window| {
                let r = px(radius);
                let around = Bounds::new(point(at.x - r, at.y - r), size(r * 2.0, r * 2.0));
                window.paint_quad(fill(around, color).corner_radii(r));
            };
            if let Some(peak) = eq.peak {
                let y = bounds.top() + bounds.size.height * (-peak.level / eq.depth);
                let at = point(plot.x(f64::from(peak.hz)), y);
                dot(at, 7.0, palette.accent.alpha(0.3), window);
                dot(at, 3.5, palette.accent, window);
            }
            for (index, band) in eq.bands.iter().enumerate() {
                let at = plot.node(band);
                let hex = BAND_COLORS[index % BAND_COLORS.len()] << 8;
                let selected = index == eq.selected;
                if band.is_dynamic() {
                    // A rail as long as the range, and where it stands now.
                    let y = |db: f32| plot.y(f64::from(db.clamp(-eq.range, eq.range)));
                    let end = y(band.gain_db + band.range_db);
                    let rail = Bounds::from_corners(
                        point(at.x - px(1.0), at.y.min(end)),
                        point(at.x + px(1.0), at.y.max(end)),
                    );
                    window.paint_quad(fill(rail, rgba(hex | 0x90)));
                    dot(point(at.x, end), 2.5, rgba(hex | 0x90).into(), window);
                    let now = point(at.x, y(band.gain_db + moved(index)));
                    dot(now, 4.0, rgba(hex | 0xFF).into(), window);
                }
                if selected || eq.group.contains(&index) {
                    dot(at, 15.0, rgba(hex | 0x3A).into(), window);
                }
                let alpha = if band.enabled { 0xFF } else { 0x55 };
                let radius = if selected { 9.5 } else { 6.5 };
                dot(at, radius, rgba(hex | alpha).into(), window);
                // Crisp inner dot on selected handle
                if selected {
                    dot(at, 3.0, rgba(0x101410CC).into(), window);
                }
            }
            if let Some((a, b)) = eq.lasso {
                let area = Bounds::from_corners(
                    point(a.x.min(b.x), a.y.min(b.y)),
                    point(a.x.max(b.x), a.y.max(b.y)),
                );
                window.paint_quad(fill(area.intersect(&graph), palette.accent.alpha(0.12)));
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
        assert!((response_db_at(&[band], 2300.0) - 6.0).abs() < 0.01);
        assert!(response_db_at(&[band], 100.0).abs() < 0.1);
        // Moved by its dynamics it peaks elsewhere, and off it does nothing.
        let moved = band_filter(&band, -10.0, 96_000.0).unwrap();
        assert!((moved.response(Tone::new(2300.0, 96_000.0)).db() + 4.0).abs() < 0.01);
        let off = EqBand {
            enabled: false,
            ..band
        };
        assert_eq!(response_db_at(&[off], 2300.0), 0.0);
    }

    #[test]
    fn places_and_values_agree() {
        for range in RANGES {
            let plot = Plot {
                bounds: plot_area(graph()),
                range,
            };
            assert!((plot.hz(plot.x(440.0)) - 440.0).abs() < 0.5);
            assert!((plot.db(plot.y(-2.0)) + 2.0).abs() < 0.01);
            let band = EqBand::default();
            assert_eq!(plot.hit(&[band], plot.node(&band)), Some(0));
            assert_eq!(plot.hit(&[band], plot.bounds.origin), None);
        }
    }

    #[test]
    fn a_peak_that_stands_out_is_found_with_its_width() {
        let bump = |i: i32, at: i32, wide: f32| -20.0 * ((i - at) as f32 / wide).powi(2);
        let levels: Vec<f32> = (0..512)
            .map(|i| {
                -60.0
                    + (20.0 + bump(i, 200, 20.0))
                        .max(20.0 + bump(i, 400, 8.0))
                        .max(0.0)
            })
            .collect();
        let found = peaks(&levels);
        assert_eq!(found.len(), 2);
        assert!((f64::from(found[0].hz) - point_hz(200, 512)).abs() < 1.0);
        assert!(found[1].q > found[0].q * 1.5, "{found:?}");
        assert_eq!(peaks(&[-60.0; 512]), []);
    }

    #[test]
    fn tilting_leaves_1_khz_alone() {
        let flat = tilted(&[-40.0; 512], 4.5);
        let (low, high) = (flat[0], flat[511]);
        assert!((low + 40.0 + 4.5 * 50f32.log2()).abs() < 0.01);
        assert!((high + 40.0 - 4.5 * 20f32.log2()).abs() < 0.01);
    }

    #[test]
    fn notes_are_read_as_frequencies() {
        let near = |text: &str, hz: f32| (note_to_freq(text).unwrap() - hz).abs() < 0.05;
        assert!(near("A4", 440.0) && near("c4", 261.63) && near("Bb3", 233.08));
        assert!(near("C#2+13", 69.82) && near("c-1", 8.18));
        assert_eq!(note_to_freq("440"), None);
        assert_eq!(note_to_freq("high"), None);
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
        let (graph, bounds) = (graph(), plot_area(graph()));
        assert!(bounds.top() > graph.top() && bounds.bottom() < graph.bottom());
        assert_eq!(bounds.size.width, graph.size.width);
    }
}
