//! The graph of a parametric EQ. Its curves come from the very filters the
//! engine runs, at the rate it runs them; the spectra are the sound just
//! before and just after the EQ, on a scale of their own at the right, drawn
//! as the lit segments of a display.

use gpui::{
    Bounds, ContentMask, Hsla, PathBuilder, Pixels, Point, Window, canvas, fill, point, prelude::*,
    rgba, size,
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

/// The value between points of the spectrum, on a smooth curve through them.
pub fn spectrum_at(bins: &[f32], t: f32) -> f32 {
    let at = t.clamp(0.0, 1.0) * (bins.len() - 1) as f32;
    let (i, f) = (at as isize, at.fract());
    let bin = |i: isize| bins[i.clamp(0, bins.len() as isize - 1) as usize];
    // A little of the neighbours takes the jitter out.
    let soft = |i: isize| (bin(i - 1) + 2.0 * bin(i) + bin(i + 1)) / 4.0;
    let [a, b, c, d] = [soft(i - 1), soft(i), soft(i + 1), soft(i + 2)];
    b + 0.5 * f * (c - a + f * (2.0 * a - 5.0 * b + 4.0 * c - d + f * (3.0 * (b - c) + d - a)))
}

pub fn draw_line(points: &[Point<Pixels>], width: f32, color: Hsla, window: &mut Window) {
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

/// Fills between a curve and the level `base`.
fn fill_under(points: &[Point<Pixels>], base: Pixels, color: Hsla, window: &mut Window) {
    let ends = [points.last(), points.first()].into_iter().flatten();
    let mut outline = points.to_vec();
    outline.extend(ends.map(|at| point(at.x, base)));
    fill_shape(&outline, color, window);
}

/// Fills a closed outline.
pub fn fill_shape(points: &[Point<Pixels>], color: Hsla, window: &mut Window) {
    let Some((first, rest)) = points.split_first() else {
        return;
    };
    let mut path = PathBuilder::fill();
    path.move_to(*first);
    for at in rest {
        path.line_to(*at);
    }
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// From one column of the spectrum to the next, and how much of it is lit.
pub const COLUMN: (f32, f32) = (6.0, 4.5);
/// From one segment of a column to the next, and the gap between them.
pub const SEGMENT: (f32, f32) = (4.0, 1.0);

/// How many segments of each column a spectrum lights.
fn segments(levels: &[f32], depth: f32, width: f32, height: f32) -> Vec<usize> {
    let columns = (width / COLUMN.0).floor().max(1.0) as usize;
    let rows = height / SEGMENT.0;
    (0..columns)
        .map(|column| {
            // The loudest in a column, or a narrow peak would come and go.
            let level = (0..4)
                .map(|part| (column as f32 + (part as f32 + 0.5) / 4.0) / columns as f32)
                .map(|t| spectrum_at(levels, t))
                .fold(f32::MIN, f32::max);
            (rows * (1.0 + level / depth).clamp(0.0, 1.0)).round() as usize
        })
        .collect()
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
            if dp(graph.size.width) < 8.0 || dp(graph.size.height) < 8.0 {
                return;
            }
            let plot = Plot {
                bounds,
                range: eq.range,
            };
            // A cut runs on below the range, and lines end just outside.
            window.with_content_mask(Some(ContentMask { bounds: graph }), |window| {
                eq.paint_spectra(graph, palette, window);
                eq.paint_grid(graph, &plot, palette, window);
                eq.paint_curves(graph, &plot, palette, window);
            });
            eq.paint_bands(&plot, palette, window);
            if let Some((a, b)) = eq.lasso {
                let area = Bounds::from_corners(
                    point(a.x.min(b.x), a.y.min(b.y)),
                    point(a.x.max(b.x), a.y.max(b.y)),
                );
                window.paint_quad(fill(area.intersect(&graph), palette.accent.alpha(0.16)));
            }
        },
    )
    .size_full()
}

fn paint_dot(at: Point<Pixels>, radius: f32, color: Hsla, window: &mut Window) {
    let r = px(radius);
    let around = Bounds::new(point(at.x - r, at.y - r), size(r * 2.0, r * 2.0));
    window.paint_quad(fill(around, color).corner_radii(r));
}

/// The size of a band's mark, which has its number in it.
pub const NODE: f32 = 9.0;

impl EqGraph {
    /// The sound after the EQ as lit columns, and before it as a mark over
    /// each. The gaps between segments are drawn over whole columns.
    fn paint_spectra(&self, graph: Bounds<Pixels>, p: Palette, window: &mut Window) {
        let (width, height) = (dp(graph.size.width), dp(graph.size.height));
        let heard = |levels: &&Vec<f32>| levels.len() >= 2;
        let lit = |levels: &Vec<f32>| segments(levels, self.depth, width, height);
        let before = self.before.as_ref().filter(heard).map(lit);
        let after = self.after.as_ref().filter(heard).map(lit);
        let Some(columns) = after.as_ref().or(before.as_ref()) else {
            return;
        };
        let pitch = width / columns.len() as f32;
        let column = |index: usize, from: usize, to: usize| {
            let left = graph.left() + px(index as f32 * pitch);
            let top = graph.bottom() - px(to as f32 * SEGMENT.0);
            let tall = px((to - from) as f32 * SEGMENT.0);
            Bounds::new(point(left, top), size(px(COLUMN.1), tall))
        };
        let (body, tip) = if after.is_some() {
            (p.accent.opacity(0.30), p.accent.opacity(0.85))
        } else {
            (p.text_primary.opacity(0.16), p.text_primary.opacity(0.45))
        };
        for (index, lit) in columns.iter().enumerate().filter(|(_, lit)| **lit > 0) {
            window.paint_quad(fill(column(index, 0, lit - 1), body));
            window.paint_quad(fill(column(index, lit - 1, *lit), tip));
        }
        if let Some(before) = before.as_ref().filter(|_| after.is_some()) {
            for (index, lit) in before.iter().enumerate().filter(|(_, lit)| **lit > 0) {
                let mark = column(index, lit - 1, *lit);
                window.paint_quad(fill(mark, p.text_primary.opacity(0.30)));
            }
        }
        let tallest = columns.iter().copied().max().unwrap_or(0);
        for row in 1..=tallest {
            let y = graph.bottom() - px(row as f32 * SEGMENT.0);
            let gap = size(graph.size.width, px(SEGMENT.1));
            window.paint_quad(fill(Bounds::new(point(graph.left(), y), gap), p.screen_bg));
        }
    }

    /// Dots at round frequencies and levels, and a line at 0 dB.
    fn paint_grid(&self, graph: Bounds<Pixels>, plot: &Plot, p: Palette, window: &mut Window) {
        // What the sound cannot carry at its rate.
        let top = self.rate * 0.5;
        if top < MAX_FREQ {
            let from = point(plot.x(top), graph.top());
            let nothing = Bounds::from_corners(from, graph.bottom_right());
            window.paint_quad(fill(nothing, p.text_primary.opacity(0.05)));
        }
        let zero = Bounds::new(
            point(graph.left(), plot.y(0.0)),
            size(graph.size.width, px(1.0)),
        );
        window.paint_quad(fill(zero, p.text_primary.opacity(0.28)));
        let round = [10.0, 100.0, 1000.0, 10_000.0]
            .into_iter()
            .flat_map(|decade| (1..10).map(move |step| decade * f64::from(step)))
            .filter(|hz| (MIN_FREQ..=MAX_FREQ).contains(hz));
        for hz in round {
            let labelled = GRID_HZ.iter().any(|(label, _)| *label == hz);
            let x = plot.x(hz);
            for step in (-6..=6).filter(|step| *step != 0) {
                let y = plot.y(f64::from(self.range) * f64::from(step) / 6.0);
                let strong = labelled && step % 2 == 0;
                let ink = p.text_primary.opacity(if strong { 0.38 } else { 0.15 });
                paint_dot(point(x, y), if strong { 1.0 } else { 0.75 }, ink, window);
            }
        }
    }

    fn moved(&self, index: usize) -> f32 {
        self.moved.get(index).copied().unwrap_or(0.0)
    }

    fn paint_curves(&self, graph: Bounds<Pixels>, plot: &Plot, p: Palette, window: &mut Window) {
        let light = p.mode == ThemeMode::Light;
        let width = dp(graph.size.width);
        // Every other pixel, and exactly at each band, so that a narrow
        // band keeps its peak. The ends lie just outside.
        let mut freqs: Vec<f64> = (-2..=(width / 2.0).ceil() as i32 + 2)
            .map(|i| {
                let t = f64::from(i) * 2.0 / f64::from(width);
                MIN_FREQ * (MAX_FREQ / MIN_FREQ).powf(t)
            })
            .chain(self.bands.iter().map(|band| f64::from(band.frequency_hz)))
            .filter(|hz| *hz < self.rate * 0.499)
            .collect();
        freqs.sort_by(f64::total_cmp);
        let tones: Vec<(Pixels, Tone)> = freqs
            .iter()
            .map(|&hz| (plot.x(hz), Tone::new(hz, self.rate)))
            .collect();
        let far = f64::from(self.range) * 2.0;
        let curve = |filters: &[Sections]| -> Vec<Point<Pixels>> {
            tones
                .iter()
                .map(|(x, tone)| {
                    let db = response(filters, *tone).blended(self.wet).db();
                    point(*x, plot.y(db.clamp(-far, far)))
                })
                .collect()
        };

        // The selected band by itself, and how far it can move.
        if let Some(band) = self.bands.get(self.selected)
            && let Some(filter) = band_filter(band, self.moved(self.selected), self.rate)
        {
            let color = p.band(self.selected);
            if band.is_dynamic()
                && let Some(end) = band_filter(band, band.range_db, self.rate)
                && let Some(rest) = band_filter(band, 0.0, self.rate)
            {
                let (mut area, end) = (curve(&[rest]), curve(&[end]));
                draw_line(&end, 1.0, color.opacity(0.45), window);
                area.extend(end.into_iter().rev());
                fill_shape(&area, color.opacity(0.14), window);
            }
            let shape = curve(&[filter]);
            fill_under(&shape, plot.y(0.0), color.opacity(0.26), window);
        }

        // What the bands do together: to both sides, and to each side that
        // has bands of its own.
        let filters = |keep: &dyn Fn(Placement) -> bool| -> Vec<Sections> {
            let bands = self.bands.iter().enumerate();
            bands
                .filter(|(_, band)| keep(band.placement))
                .filter_map(|(i, band)| band_filter(band, self.moved(i), self.rate))
                .collect()
        };
        for side in [
            Placement::Left,
            Placement::Right,
            Placement::Mid,
            Placement::Side,
        ] {
            if self.bands.iter().any(|b| b.enabled && b.placement == side) {
                let shape = curve(&filters(&|p| p == side || p.is_stereo()));
                draw_line(&shape, 1.5, side_color(side, light).opacity(0.8), window);
            }
        }
        let shape = curve(&filters(&|p| p.is_stereo()));
        draw_line(&shape, 2.0, p.text_primary, window);
    }

    /// Each band on a stem from 0 dB. Its number is drawn over it.
    fn paint_bands(&self, plot: &Plot, p: Palette, window: &mut Window) {
        if let Some(peak) = self.peak {
            let y = plot.bounds.top() + plot.bounds.size.height * (-peak.level / self.depth);
            let at = point(plot.x(f64::from(peak.hz)), y);
            paint_dot(at, 7.0, p.accent.opacity(0.3), window);
            paint_dot(at, 3.5, p.accent, window);
        }
        let zero = plot.y(0.0);
        let stem = |x: Pixels, a: Pixels, b: Pixels, color: Hsla, window: &mut Window| {
            let half = px(0.75);
            let line = Bounds::from_corners(point(x - half, a.min(b)), point(x + half, a.max(b)));
            window.paint_quad(fill(line, color));
        };
        // The selected one last, over its neighbours.
        let mut order: Vec<usize> = (0..self.bands.len()).collect();
        order.sort_by_key(|index| *index == self.selected);
        for index in order {
            let band = &self.bands[index];
            let at = plot.node(band);
            let color = p.band(index);
            stem(at.x, zero, at.y, color.opacity(0.7), window);
            if band.is_dynamic() {
                // As far as its range, and where it stands now.
                let y = |db: f32| plot.y(f64::from(db.clamp(-self.range, self.range)));
                let end = y(band.gain_db + band.range_db);
                stem(at.x, at.y, end, color.opacity(0.55), window);
                paint_dot(point(at.x, end), 2.5, color.opacity(0.7), window);
                let now = point(at.x, y(band.gain_db + self.moved(index)));
                paint_dot(now, 4.0, color, window);
            }
            if index == self.selected || self.group.contains(&index) {
                paint_dot(at, NODE + 5.0, color.opacity(0.35), window);
            }
            paint_dot(at, NODE, p.screen_bg, window);
            let filled = if band.enabled {
                color
            } else {
                color.opacity(0.35)
            };
            paint_dot(at, NODE, filled, window);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph() -> Bounds<Pixels> {
        let at = |v| gpui::px(v);
        Bounds::new(point(at(10.0), at(20.0)), size(at(600.0), at(300.0)))
    }

    #[test]
    fn the_spectrum_lights_its_segments() {
        // Half way down the scale half of the segments are lit.
        assert_eq!(segments(&[-45.0; 512], 90.0, 60.0, 400.0), [50; 10]);
        assert_eq!(segments(&[-200.0; 512], 90.0, 60.0, 400.0), [0; 10]);
        assert_eq!(segments(&[20.0; 512], 90.0, 60.0, 400.0), [100; 10]);
        // A peak thinner than a column still shows.
        let mut thin = [-90.0; 512];
        thin[256] = 0.0;
        assert!(
            segments(&thin, 90.0, 600.0, 400.0)
                .iter()
                .any(|lit| *lit > 20)
        );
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
