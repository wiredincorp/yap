//! The editor of a parametric EQ, laid out like a small instrument: a display
//! with the graph and the selected band's values, a key for each band, a key
//! for each shape, and a knob for each value.

use std::time::{Duration, Instant};

use gpui::{
    Bounds, ClickEvent, Context, Div, FontWeight, Hsla, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, ScrollEvent, Window, div, prelude::*, relative, size,
};
use serde::Deserialize;
use serde_json::json;

use crate::app::{ChainTarget, Drag, EditTarget, YapApp};
use crate::chain_types::{EffectConfig, EqBand, EqShape, Placement};
use crate::eq_canvas::{
    DEPTHS, EqGraph, GRID_HZ, MARGIN, MAX_FREQ, MIN_FREQ, NODE, Peak, Plot, RANGES, format_freq,
    freq_to_note, peaks, render_eq_canvas, response_db_at, tilted,
};
use crate::icons::icon;
use crate::menu::{Action, Item, MenuKind, item};
use crate::scale::{dp, px};
use crate::theme::Palette;
use crate::ui::{Tip, hover_button, icon_button, id, quiet, text};
use crate::values::{BandParam, Param, ValueId};

pub const SHAPES: [(EqShape, &str, &str); 8] = [
    (EqShape::LowCut, "Low cut", "icons/eq-low-cut.svg"),
    (EqShape::LowShelf, "Low shelf", "icons/eq-low-shelf.svg"),
    (EqShape::Bell, "Bell", "icons/eq-bell.svg"),
    (EqShape::Notch, "Notch", "icons/eq-notch.svg"),
    (EqShape::BandPass, "Band pass", "icons/eq-band-pass.svg"),
    (EqShape::TiltShelf, "Tilt", "icons/eq-tilt.svg"),
    (EqShape::HighShelf, "High shelf", "icons/eq-high-shelf.svg"),
    (EqShape::HighCut, "High cut", "icons/eq-high-cut.svg"),
];
const PLACES: [(Placement, &str); 5] = [
    (Placement::Stereo, "Both"),
    (Placement::Left, "Left"),
    (Placement::Right, "Right"),
    (Placement::Mid, "Mid"),
    (Placement::Side, "Side"),
];
pub const SLOPES: [f32; 8] = yap_eq_design::CUT_SLOPES;
pub const MAX_BANDS: usize = 16;
/// The height of a label in the graph.
const LABEL: f32 = 14.0;
/// The room beside the graph for its levels, and under it for frequencies.
const GUTTER: f32 = 34.0;
const RULER: f32 = 20.0;
/// The editor is laid out side by side from this width on, and with everything
/// in full size from the next.
const WIDE: f32 = 600.0;
const ROOMY: f32 = 800.0;
/// What a band's gain follows until it is chosen: how far it moves.
const NEW_RANGE: f32 = -6.0;

/// The rate the curves are drawn for until the engine knows the real one.
const USUAL_RATE: f64 = 48_000.0;
/// How often the engine is asked what the EQ does.
const ASK: Duration = Duration::from_millis(25);
/// How near the pointer must be to a peak or the curve to take it.
const REACH: f32 = 14.0;

/// What the engine tells of one EQ: levels in tenths of a dB.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EqReading {
    sample_rate: f64,
    before: Vec<i32>,
    after: Vec<i32>,
    bands: Vec<i32>,
}

/// The EQ on screen, and what is done with it.
pub struct EqView {
    /// Which one is drawn, and when it last was.
    shown: Option<(ChainTarget, usize)>,
    shown_at: Instant,
    asked_at: Instant,
    /// Whose sound `before` and `after` are.
    heard: Option<(ChainTarget, usize)>,
    rate: f64,
    before: Vec<f32>,
    after: Vec<f32>,
    /// How far each band's gain is moved now.
    moved: Vec<f32>,
    /// The spectra keep their highest levels.
    pub frozen: bool,
    /// Bands selected besides the one whose controls show.
    pub group: Vec<usize>,
    /// Where the pointer is in the graph.
    pointer: Option<Point<Pixels>>,
}

impl Default for EqView {
    fn default() -> Self {
        Self {
            shown: None,
            shown_at: Instant::now(),
            asked_at: Instant::now(),
            heard: None,
            rate: USUAL_RATE,
            before: Vec::new(),
            after: Vec::new(),
            moved: Vec::new(),
            frozen: false,
            group: Vec::new(),
            pointer: None,
        }
    }
}

/// Bands moved with the mouse.
pub struct BandDrag {
    target: ChainTarget,
    index: usize,
    at: Point<Pixels>,
    /// How far they went: across in octaves, up in dB and up in pixels.
    octaves: f32,
    db: f32,
    rise: f32,
    /// How far the pointer went, whichever way the bands may go.
    travel: (f32, f32),
    /// The bands as they were.
    from: Vec<(usize, EqBand)>,
    /// The range of the graph, which only grows while they move.
    range: f32,
}

/// What a press in the graph does once the mouse moves.
pub enum EqDrag {
    Bands(BandDrag),
    /// Pulls a new band out of the curve or a peak of the spectrum.
    New {
        target: ChainTarget,
        index: usize,
        hz: f32,
        q: f32,
        at: Point<Pixels>,
    },
    /// Selects the bands in a rectangle.
    Lasso {
        target: ChainTarget,
        index: usize,
        from: Point<Pixels>,
        to: Point<Pixels>,
    },
}

/// A change to bands from their menu.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EqEdit {
    Toggle,
    Dynamic(bool),
    Invert,
    Shape(EqShape),
    Place(Placement),
    Remove,
}

/// How the graph shows things.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EqSetting {
    Range(f32),
    Before(bool),
    After(bool),
    Freeze(bool),
    Depth(f32),
    Speed(&'static str),
    Detail(&'static str),
    Tilt(f32),
}

/// Where a new band goes: the middle of the widest gap between the others,
/// from 60 Hz to 12 kHz, or 1 kHz when there are none.
fn free_spot(bands: &[EqBand]) -> f32 {
    if bands.is_empty() {
        return 1000.0;
    }
    let (low, high) = (60f32, 12_000f32);
    let mut taken: Vec<f32> = bands
        .iter()
        .map(|band| band.frequency_hz.clamp(low, high))
        .chain([low, high])
        .collect();
    taken.sort_by(f32::total_cmp);
    let widest = taken
        .windows(2)
        .max_by(|a, b| (a[1] / a[0]).total_cmp(&(b[1] / b[0])));
    let hz = widest.map_or(1000.0, |gap| (gap[0] * gap[1]).sqrt());
    // Two digits are enough for a start.
    let step = 10f32.powf(hz.log10().floor() - 1.0);
    (hz / step).round() * step
}

/// A frequency as short as a key has room for: "60", "1.2k", "12k".
fn short_freq(hz: f32) -> String {
    match hz {
        hz if hz < 999.5 => format!("{hz:.0}"),
        hz if hz < 9950.0 => format!("{:.1}k", hz / 1000.0),
        hz => format!("{:.0}k", hz / 1000.0),
    }
}

/// The smallest range that holds every band, and at least `wanted`.
fn range_for(bands: &[EqBand], wanted: f32) -> f32 {
    let reach = |band: &EqBand| {
        let moved = if band.is_dynamic() {
            band.gain_db + band.range_db
        } else {
            0.0
        };
        band.gain_db.abs().max(moved.abs())
    };
    let most = bands
        .iter()
        .filter(|band| band.shape.has_gain())
        .map(reach)
        .fold(wanted, f32::max);
    let fits = RANGES.into_iter().find(|range| *range >= most - 0.01);
    fits.unwrap_or(RANGES[RANGES.len() - 1])
}

/// Moves a band as it was by what the mouse did.
fn moved_band(was: &EqBand, octaves: f32, db: f32) -> EqBand {
    let hz = was.frequency_hz * 2f32.powf(octaves);
    let mut band = EqBand {
        frequency_hz: hz.clamp(MIN_FREQ as f32, MAX_FREQ as f32),
        ..*was
    };
    if band.shape.has_gain() && db != 0.0 {
        let gain = (was.gain_db + db).clamp(-30.0, 30.0);
        band.gain_db = if gain.abs() < 0.2 { 0.0 } else { gain };
    }
    band
}

impl YapApp {
    // ---- What the engine tells ----

    /// Asks what the EQ on screen does, while there is one.
    pub fn ask_about_eq(&mut self) {
        let eq = &mut self.eq;
        let Some((target, index)) = eq.shown.clone() else {
            return;
        };
        if eq.shown_at.elapsed() > Duration::from_millis(500) {
            eq.shown = None;
            eq.pointer = None;
            return;
        }
        if eq.asked_at.elapsed() < ASK {
            return;
        }
        eq.asked_at = Instant::now();
        let chain = match &target {
            ChainTarget::Mic => "mic",
            ChainTarget::Headphones => "headphones",
            ChainTarget::Channel(id) => id,
        };
        let params = json!({
            "chain": chain,
            "index": index,
            "detail": self.prefs.text("EqDetail").unwrap_or("high"),
            "speed": self.prefs.text("EqSpeed").unwrap_or("medium"),
        });
        self.engine.request("eq", "eq.scope", params);
    }

    /// Takes what the engine says of an EQ, and tells whether that is new.
    pub fn take_eq(&mut self, reading: &EqReading) -> bool {
        // The curve leaves out the EQ level, so the spectrum after it does too.
        // Otherwise a cut would seem to be where the curve shows a boost.
        let level = self.eq.shown.as_ref().and_then(|(target, index)| {
            let effect = self.chain(target).effects.get(*index)?;
            Some(effect.output_db)
        });
        let level = level.unwrap_or(0.0);
        let eq = &mut self.eq;
        let mut new_here = eq.heard != eq.shown;
        if new_here {
            eq.heard = eq.shown.clone();
            eq.before.clear();
            eq.after.clear();
        }
        // It says 0 for an EQ that no sound has gone through yet.
        let rate = if reading.sample_rate >= 8000.0 {
            reading.sample_rate
        } else {
            USUAL_RATE
        };
        let db = |tenths: &i32| *tenths as f32 / 10.0;
        let moved: Vec<f32> = reading.bands.iter().map(db).collect();
        new_here |= eq.rate != rate || eq.moved != moved;
        (eq.rate, eq.moved) = (rate, moved);
        // A grabbed peak must stay where it was taken.
        if matches!(self.drag, Some(Drag::Eq(EqDrag::New { .. }))) {
            return new_here;
        }
        for (shown, new, level) in [
            (&mut eq.before, &reading.before, 0.0),
            (&mut eq.after, &reading.after, level),
        ] {
            new_here |= shown.len() != new.len();
            shown.resize(new.len(), f32::NEG_INFINITY);
            for (shown, new) in shown.iter_mut().zip(new) {
                let level = db(new) - level;
                let level = if eq.frozen { shown.max(level) } else { level };
                new_here |= *shown != level;
                *shown = level;
            }
        }
        new_here
    }

    // ---- Settings of the graph ----

    fn eq_number(&self, key: &str, offered: &[f32], usual: f32) -> f32 {
        let chosen = self.prefs.number(key).map(|n| n as f32);
        chosen.filter(|n| offered.contains(n)).unwrap_or(usual)
    }

    fn eq_shows(&self, key: &str) -> bool {
        self.prefs.get(key).and_then(|on| on.as_bool()) != Some(false)
    }

    fn eq_depth(&self) -> f32 {
        self.eq_number("EqDepth", &DEPTHS, 90.0)
    }

    fn eq_tilt(&self) -> f32 {
        self.eq_number("EqTilt", &TILTS, 4.5)
    }

    fn eq_range(&self, bands: &[EqBand]) -> f32 {
        let wanted = self.eq_number("EqRange", &RANGES, 12.0);
        let held = match &self.drag {
            Some(Drag::Eq(EqDrag::Bands(drag))) => drag.range,
            _ => 0.0,
        };
        range_for(bands, wanted.max(held))
    }

    pub fn set_eq_view(&mut self, setting: EqSetting) {
        let (key, value) = match setting {
            EqSetting::Range(db) => ("EqRange", json!(db)),
            EqSetting::Before(on) => ("EqBefore", json!(on)),
            EqSetting::After(on) => ("EqAfter", json!(on)),
            EqSetting::Depth(db) => ("EqDepth", json!(db)),
            EqSetting::Speed(speed) => ("EqSpeed", json!(speed)),
            EqSetting::Detail(detail) => ("EqDetail", json!(detail)),
            EqSetting::Tilt(db) => ("EqTilt", json!(db)),
            EqSetting::Freeze(on) => {
                self.eq.frozen = on;
                return;
            }
        };
        self.prefs.set(key, value);
    }

    pub fn eq_range_items(&self) -> Vec<Item> {
        let current = self.eq_number("EqRange", &RANGES, 12.0);
        RANGES
            .map(|range| {
                let set = Action::EqView(EqSetting::Range(range));
                item("Range", format!("±{range:.0} dB"), set).checked(range == current)
            })
            .into()
    }

    pub fn eq_view_items(&self) -> Vec<Item> {
        let view = Action::EqView;
        let (before, after) = (self.eq_shows("EqBefore"), self.eq_shows("EqAfter"));
        let mut items = vec![
            item(
                "Spectrum",
                "Before the EQ",
                view(EqSetting::Before(!before)),
            )
            .checked(before),
            item("Spectrum", "After the EQ", view(EqSetting::After(!after))).checked(after),
            item(
                "Spectrum",
                "Freeze",
                view(EqSetting::Freeze(!self.eq.frozen)),
            )
            .detail("Keeps the highest levels")
            .checked(self.eq.frozen),
        ];
        let speed = self.prefs.text("EqSpeed").unwrap_or("medium");
        items.extend(
            [("slow", "Slow"), ("medium", "Medium"), ("fast", "Fast")].map(|(id, name)| {
                item("Speed", name, view(EqSetting::Speed(id))).checked(id == speed)
            }),
        );
        let detail = self.prefs.text("EqDetail").unwrap_or("high");
        items.extend(
            [
                ("low", "Low"),
                ("medium", "Medium"),
                ("high", "High"),
                ("maximum", "Maximum"),
            ]
            .map(|(id, name)| {
                item("Detail", name, view(EqSetting::Detail(id))).checked(id == detail)
            }),
        );
        let depth = self.eq_depth();
        items.extend(DEPTHS.map(|db| {
            item("Scale", format!("{db:.0} dB"), view(EqSetting::Depth(db))).checked(db == depth)
        }));
        let tilt = self.eq_tilt();
        items.extend(TILTS.map(|db| {
            let name = if db == 0.0 {
                "None".into()
            } else {
                format!("{db} dB per octave")
            };
            item("Tilt", name, view(EqSetting::Tilt(db))).checked(db == tilt)
        }));
        items
    }

    // ---- Bands ----

    fn eq_bands(&self, target: &ChainTarget, index: usize) -> Vec<EqBand> {
        let effect = self.chain(target).effects.get(index);
        effect.and_then(|e| e.bands.clone()).unwrap_or_default()
    }

    /// The bands that change together with `band`.
    fn with_group(&self, band: usize) -> Vec<usize> {
        let mut all = self.eq.group.clone();
        if !all.contains(&self.selected_band) {
            all.push(self.selected_band);
        }
        if all.contains(&band) { all } else { vec![band] }
    }

    fn select_band(&mut self, band: usize) {
        self.selected_band = band;
        self.eq.group.clear();
    }

    /// Adds a band to the selected ones, or takes it out.
    fn toggle_in_group(&mut self, band: usize) {
        let mut group = self.with_group(self.selected_band);
        if group.contains(&band) && group.len() > 1 {
            group.retain(|b| *b != band);
        } else if !group.contains(&band) {
            group.push(band);
        }
        self.selected_band = if group.contains(&band) {
            band
        } else {
            group[0]
        };
        self.eq.group = group;
    }

    /// Removes a band, and the ones selected with it.
    pub fn remove_band(&mut self, target: &ChainTarget, index: usize, band: usize) {
        let gone = self.with_group(band);
        self.update_effect(target, index, |effect| {
            if let Some(bands) = effect.bands.as_mut() {
                let mut at = 0;
                bands.retain(|_| {
                    at += 1;
                    !gone.contains(&(at - 1))
                });
            }
        });
        let first = gone.into_iter().min().unwrap_or(0);
        self.select_band(first.saturating_sub(1));
    }

    fn add_band(&mut self, target: &ChainTarget, index: usize, band: EqBand) -> bool {
        let mut added = None;
        self.update_effect(target, index, |effect| {
            let bands = effect.bands.get_or_insert_default();
            if bands.len() < MAX_BANDS {
                bands.push(band);
                added = Some(bands.len() - 1);
            }
        });
        match added {
            Some(band) => self.select_band(band),
            None => self.say(format!("An EQ can have up to {MAX_BANDS} bands.")),
        }
        added.is_some()
    }

    /// Changes a band and the ones selected with it.
    pub fn edit_eq(&mut self, target: &ChainTarget, index: usize, band: usize, edit: EqEdit) {
        if edit == EqEdit::Remove {
            return self.remove_band(target, index, band);
        }
        let changed = self.with_group(band);
        self.update_effect(target, index, |effect| {
            let bands = effect.bands.as_deref_mut().unwrap_or_default();
            let on = bands.get(band).is_some_and(|b| b.enabled);
            for band in changed {
                let Some(band) = bands.get_mut(band) else {
                    continue;
                };
                match edit {
                    EqEdit::Toggle => band.enabled = !on,
                    EqEdit::Dynamic(true) if band.range_db == 0.0 => band.range_db = NEW_RANGE,
                    EqEdit::Dynamic(true) | EqEdit::Remove => {}
                    EqEdit::Dynamic(false) => band.range_db = 0.0,
                    EqEdit::Invert => band.gain_db = -band.gain_db,
                    EqEdit::Shape(shape) => band.shape = shape,
                    EqEdit::Place(placement) => band.placement = placement,
                }
            }
        });
    }

    pub fn eq_band_items(&self, target: &ChainTarget, index: usize, at: usize) -> Vec<Item> {
        let bands = self.eq_bands(target, index);
        let Some(band) = bands.get(at) else {
            return Vec::new();
        };
        let edit = |edit| Action::EqBand(target.clone(), index, at, edit);
        let count = self.with_group(at).len();
        let mut items = vec![item("Band", "On", edit(EqEdit::Toggle)).checked(band.enabled)];
        if band.shape.can_be_dynamic() {
            let on = band.is_dynamic();
            items.push(
                item("Band", "Dynamic", edit(EqEdit::Dynamic(!on)))
                    .detail("Its gain follows how loud the sound is")
                    .checked(on),
            );
        }
        if band.shape.has_gain() && band.gain_db != 0.0 {
            items.push(item(
                "Band",
                "Turn boost into cut and back",
                edit(EqEdit::Invert),
            ));
        }
        let remove = if count > 1 {
            format!("Remove {count} bands")
        } else {
            "Remove".into()
        };
        items.push(
            item("Band", remove, edit(EqEdit::Remove))
                .icon("icons/trash.svg")
                .danger(),
        );
        items.extend(SHAPES.map(|(shape, name, glyph)| {
            item("Shape", name, edit(EqEdit::Shape(shape)))
                .icon(glyph)
                .checked(shape == band.shape)
        }));
        if *target != ChainTarget::Mic {
            items.extend(PLACES.map(|(place, name)| {
                item("Works on", name, edit(EqEdit::Place(place))).checked(place == band.placement)
            }));
        }
        items
    }

    // ---- The mouse ----

    fn eq_plot(&self, bands: &[EqBand]) -> Option<Plot> {
        let bounds = self.anchors.borrow().get("eq").copied()?;
        Some(Plot {
            bounds,
            range: self.eq_range(bands),
        })
    }

    /// The spectrum peaks are taken from: after the EQ, or before it when
    /// only that one shows.
    fn eq_heard(&self) -> Option<&Vec<f32>> {
        let shown = if self.eq_shows("EqAfter") {
            &self.eq.after
        } else if self.eq_shows("EqBefore") {
            &self.eq.before
        } else {
            return None;
        };
        (shown.len() > 2 && self.eq.heard == self.eq.shown).then_some(shown)
    }

    /// The peak at `at`, for pulling a band out of it.
    fn eq_peak(&self, plot: &Plot, at: Point<Pixels>) -> Option<Peak> {
        let depth = self.eq_depth();
        let away = |peak: &Peak| {
            let y = plot.bounds.top() + plot.bounds.size.height * (-peak.level / depth);
            dp(at.x - plot.x(f64::from(peak.hz))).hypot(dp(at.y - y))
        };
        peaks(&tilted(self.eq_heard()?, self.eq_tilt()))
            .into_iter()
            .filter(|peak| away(peak) < REACH)
            .min_by(|a, b| away(a).total_cmp(&away(b)))
    }

    fn drag_bands(&mut self, target: &ChainTarget, index: usize, at: Point<Pixels>, band: usize) {
        let bands = self.eq_bands(target, index);
        let group = self.with_group(band);
        let from = group.into_iter().filter_map(|i| Some((i, *bands.get(i)?)));
        self.drag = Some(Drag::Eq(EqDrag::Bands(BandDrag {
            target: target.clone(),
            index,
            at,
            octaves: 0.0,
            db: 0.0,
            rise: 0.0,
            travel: (0.0, 0.0),
            from: from.collect(),
            range: self.eq_range(&bands),
        })));
    }

    fn press_eq(&mut self, target: &ChainTarget, index: usize, event: &MouseDownEvent) {
        let bands = self.eq_bands(target, index);
        let Some(plot) = self.eq_plot(&bands) else {
            return;
        };
        let (at, keys, twice) = (event.position, event.modifiers, event.click_count >= 2);
        if let Some(band) = plot.hit(&bands, at) {
            if keys.alt {
                self.edit_eq(target, index, band, EqEdit::Toggle);
            } else if keys.control {
                self.toggle_in_group(band);
            } else if twice {
                self.update_effect(target, index, |e| {
                    if let Some(bands) = e.bands.as_mut() {
                        bands[band].gain_db = 0.0;
                    }
                });
            } else {
                if self.with_group(band).len() > 1 {
                    self.selected_band = band;
                } else {
                    self.select_band(band);
                }
                self.drag_bands(target, index, at, band);
            }
            return;
        }
        if twice || keys.control {
            let band = EqBand {
                frequency_hz: plot.hz(at.x),
                gain_db: plot.db(at.y),
                range_db: if keys.alt { NEW_RANGE } else { 0.0 },
                ..Default::default()
            };
            if self.add_band(target, index, band) {
                self.drag_bands(target, index, at, self.selected_band);
            }
            return;
        }
        let peak = self.eq_peak(&plot, at);
        let hz = peak.map_or(plot.hz(at.x), |peak| peak.hz);
        let db = response_db_at(&bands, f64::from(hz)) as f32;
        let on_curve = dp(at.y - plot.y(f64::from(db))).abs() < REACH / 2.0;
        self.drag = Some(Drag::Eq(if peak.is_some() || on_curve {
            EqDrag::New {
                target: target.clone(),
                index,
                hz,
                q: peak.map_or(1.0, |peak| peak.q),
                at,
            }
        } else {
            self.eq.group.clear();
            EqDrag::Lasso {
                target: target.clone(),
                index,
                from: at,
                to: at,
            }
        }));
    }

    /// Follows the mouse. Shift makes it fine, Ctrl turns up and down into
    /// the width, Alt keeps to one direction.
    pub fn drag_eq(&mut self, drag: EqDrag, position: Point<Pixels>, keys: Modifiers) {
        match drag {
            EqDrag::Lasso {
                target,
                index,
                from,
                ..
            } => {
                let bands = self.eq_bands(&target, index);
                if let Some(plot) = self.eq_plot(&bands) {
                    let area = Bounds::from_corners(
                        gpui::point(from.x.min(position.x), from.y.min(position.y)),
                        gpui::point(from.x.max(position.x), from.y.max(position.y)),
                    );
                    let inside = |i: &usize| area.contains(&plot.node(&bands[*i]));
                    self.eq.group = (0..bands.len()).filter(inside).collect();
                    if let Some(first) = self.eq.group.first() {
                        self.selected_band = *first;
                    }
                }
                self.drag = Some(Drag::Eq(EqDrag::Lasso {
                    target,
                    index,
                    from,
                    to: position,
                }));
            }
            EqDrag::New {
                target,
                index,
                hz,
                q,
                at,
            } if dp(position.x - at.x).hypot(dp(position.y - at.y)) > 3.0 => {
                let band = EqBand {
                    frequency_hz: hz,
                    q,
                    ..Default::default()
                };
                self.drag = None;
                if self.add_band(&target, index, band) {
                    self.drag_bands(&target, index, at, self.selected_band);
                    if let Some(Drag::Eq(drag)) = self.drag.take() {
                        self.drag_eq(drag, position, keys);
                    }
                }
            }
            EqDrag::New { .. } => self.drag = Some(Drag::Eq(drag)),
            EqDrag::Bands(mut drag) => {
                self.move_bands(&mut drag, position, keys);
                self.drag = Some(Drag::Eq(EqDrag::Bands(drag)));
            }
        }
    }

    fn move_bands(&mut self, drag: &mut BandDrag, position: Point<Pixels>, keys: Modifiers) {
        let Some(bounds) = self.anchors.borrow().get("eq").copied() else {
            return;
        };
        let (x, y) = (dp(position.x - drag.at.x), dp(drag.at.y - position.y));
        drag.at = position;
        drag.travel = (drag.travel.0 + x.abs(), drag.travel.1 + y.abs());
        let pace = if keys.shift { 0.15 } else { 1.0 };
        let across = drag.travel.0 >= drag.travel.1;
        if !keys.alt || across {
            let octaves = (MAX_FREQ / MIN_FREQ).log2() as f32;
            drag.octaves += pace * x * octaves / dp(bounds.size.width).max(1.0);
        }
        if keys.control {
            drag.rise += pace * y;
        } else if !keys.alt || !across {
            drag.db += pace * y * 2.0 * drag.range / dp(bounds.size.height).max(1.0);
        }
        let (octaves, db, wider) = (drag.octaves, drag.db, 2f32.powf(drag.rise / 40.0));
        let from = &drag.from;
        self.update_effect(&drag.target, drag.index, |effect| {
            for (at, was) in from {
                let bands = effect.bands.as_mut();
                if let Some(band) = bands.and_then(|bands| bands.get_mut(*at)) {
                    let q = (was.q * wider).clamp(0.1, 40.0);
                    *band = EqBand {
                        q,
                        ..moved_band(was, octaves, db)
                    };
                }
            }
        });
        let bands = self.eq_bands(&drag.target, drag.index);
        drag.range = range_for(&bands, drag.range);
    }

    /// The wheel over a band changes its width; with Ctrl its gain, with Alt
    /// how far it moves by itself. A cut gets steeper or gentler.
    fn wheel_eq(&mut self, target: &ChainTarget, index: usize, event: &ScrollEvent) {
        let bands = self.eq_bands(target, index);
        let Some(plot) = self.eq_plot(&bands) else {
            return;
        };
        let at = plot
            .hit(&bands, event.position)
            .unwrap_or(self.selected_band.min(bands.len().saturating_sub(1)));
        let Some(band) = bands.get(at) else { return };
        let delta = event.delta.pixel_delta(px(1.0));
        // Windows turns the wheel sideways while Shift is down.
        let turn = dp(delta.y) + dp(delta.x);
        if turn == 0.0 {
            return;
        }
        let keys = event.modifiers;
        let way = turn.signum() * if keys.shift { 0.2 } else { 1.0 };
        let value = |param| ValueId::Band(target.clone(), index, at, param);
        if keys.control && band.shape.has_gain() {
            self.set_value(&value(BandParam::Gain), band.gain_db + way * 0.5);
        } else if keys.alt && band.shape.can_be_dynamic() {
            self.set_value(&value(BandParam::Range), band.range_db + way);
        } else if band.shape.is_cut() {
            let step = SLOPES.iter().position(|s| *s == band.slope_db).unwrap_or(1);
            let next = if turn > 0.0 {
                (step + 1).min(SLOPES.len() - 1)
            } else {
                step.saturating_sub(1)
            };
            self.update_effect(target, index, |effect| {
                if let Some(bands) = effect.bands.as_mut() {
                    bands[at].slope_db = SLOPES[next];
                }
            });
        } else {
            self.set_value(&value(BandParam::Q), band.q * 1.12f32.powf(way));
        }
    }

    fn eq_menu_at(&mut self, kind: MenuKind, at: Point<Pixels>, window: &Window) {
        let place = Bounds::new(at, size(px(0.0), px(0.0)));
        self.anchors.borrow_mut().insert("eq-menu".into(), place);
        self.menu = None;
        self.open_menu(kind, "eq-menu", window);
    }

    // ---- Drawing ----

    fn render_eq_graph(
        &mut self,
        target: &ChainTarget,
        index: usize,
        effect: &EffectConfig,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let bands = effect.bands.clone().unwrap_or_default();
        let selected = self.selected_band.min(bands.len().saturating_sub(1));
        self.eq.shown = Some((target.clone(), index));
        self.eq.shown_at = Instant::now();
        let range = self.eq_range(&bands);
        let (depth, tilt) = (self.eq_depth(), self.eq_tilt());
        let live = self.eq.heard == self.eq.shown;
        let spectrum = |key: &str, levels: &Vec<f32>| {
            (live && self.eq_shows(key) && levels.len() > 2).then(|| tilted(levels, tilt))
        };
        let before = spectrum("EqBefore", &self.eq.before);
        let after = spectrum("EqAfter", &self.eq.after);

        let pointer = self.eq.pointer.filter(|_| self.drag.is_none());
        let plot = self.eq_plot(&bands);
        let peak = plot.zip(pointer).and_then(|(plot, at)| {
            let free = plot.hit(&bands, at).is_none();
            free.then(|| self.eq_peak(&plot, at)).flatten()
        });
        let readout = plot.zip(pointer).map(|(plot, at)| {
            let hz = peak.map_or(plot.hz(at.x), |peak| peak.hz);
            let mut says = format!("{} · {}", format_freq(hz), freq_to_note(hz));
            let place = f64::from(across(hz));
            if let Some(levels) = after.as_ref().or(before.as_ref()) {
                let at = (place * (levels.len() - 1) as f64).round() as usize;
                let level = levels[at.min(levels.len() - 1)];
                if level > -120.0 {
                    says += &format!(" · {level:.0} dB").replace('-', "−");
                }
            }
            says
        });
        let lasso = match &self.drag {
            Some(Drag::Eq(EqDrag::Lasso { from, to, .. })) => Some((*from, *to)),
            _ => None,
        };
        let group = if self.eq.group.len() > 1 {
            self.eq.group.clone()
        } else {
            Vec::new()
        };
        let rate = if live { self.eq.rate } else { USUAL_RATE };
        // The numbers in the bands' marks, where the canvas draws them.
        let numbers: Vec<Div> = bands
            .iter()
            .enumerate()
            .map(|(i, band)| {
                let gain = if band.shape.has_gain() {
                    band.gain_db.clamp(-range, range)
                } else {
                    0.0
                };
                let ink = if band.enabled {
                    p.ink_on(p.band(i))
                } else {
                    p.text_primary
                };
                text(format!("{}", i + 1), 10.5, ink)
                    .absolute()
                    .left(relative(across(band.frequency_hz)))
                    .top(relative((range - gain) / (2.0 * range)))
                    .ml(px(-NODE))
                    .mt(px(-NODE))
                    .size(px(NODE * 2.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_weight(FontWeight::BOLD)
            })
            .collect();
        let graph = EqGraph {
            bands,
            selected,
            group,
            range,
            rate,
            wet: f64::from(effect.mix / 100.0).clamp(0.0, 1.0),
            moved: if live {
                self.eq.moved.clone()
            } else {
                Vec::new()
            },
            before,
            after,
            depth,
            peak,
            lasso,
        };
        let anchors = self.anchors.clone();
        let (press, wheel, menu) = (target.clone(), target.clone(), target.clone());
        // In the gutters, at the same heights as the canvas draws them.
        let gains = [-1.0, -2.0 / 3.0, -1.0 / 3.0, 0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0];
        let gains = gains.map(|share: f32| {
            let db = (range * share).round();
            let label = if db == 0.0 {
                "0".into()
            } else {
                format!("{db:+.0}").replace('-', "−")
            };
            axis_label(label, p)
                .right(px(8.0))
                .top(relative((1.0 - share) / 2.0))
                .mt(px(-LABEL / 2.0))
        });
        let levels = (0..=5).map(|step| {
            let share = step as f32 / 6.0;
            let sign = if step == 0 { "" } else { "−" };
            axis_label(format!("{sign}{:.0}", depth * share), p)
                .left(px(8.0))
                .top(relative(share))
                .mt(px(-LABEL / 2.0))
                .opacity(0.7)
        });
        let scale = |labels: Vec<Div>| {
            div()
                .w(px(GUTTER))
                .flex_none()
                .py(px(MARGIN))
                .child(div().relative().size_full().children(labels))
        };
        let rate_limit = (rate * 0.5 < 16_000.0).then(|| {
            let says = format!("nothing over {} here", short_freq((rate * 0.5) as f32));
            axis_label(says, p)
                .left(relative(across((rate * 0.5) as f32)))
                .ml(px(6.0))
                .top(px(2.0))
        });
        let plot = div()
            .id("eq-graph")
            .flex_1()
            .min_h_0()
            .flex()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.press_eq(&press, index, event);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    let bands = this.eq_bands(&menu, index);
                    let hit = this
                        .eq_plot(&bands)
                        .and_then(|plot| plot.hit(&bands, event.position));
                    let kind = match hit {
                        Some(band) => {
                            if this.with_group(band).len() == 1 {
                                this.select_band(band);
                            }
                            MenuKind::EqBand(menu.clone(), index, band)
                        }
                        None => MenuKind::EqView,
                    };
                    this.eq_menu_at(kind, event.position, window);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.eq.pointer = Some(event.position);
                cx.notify();
            }))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !inside {
                    this.eq.pointer = None;
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                this.wheel_eq(&wheel, index, event);
                cx.notify();
            }))
            .child(scale(gains.into()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .relative()
                    .child(render_eq_canvas(graph, p, move |bounds| {
                        anchors.borrow_mut().insert("eq".into(), bounds);
                    }))
                    .child(
                        div()
                            .absolute()
                            .top(px(MARGIN))
                            .bottom(px(MARGIN))
                            .left_0()
                            .right_0()
                            .children(numbers),
                    )
                    .children(rate_limit),
            )
            .child(scale(levels.collect()));
        let ruler = div()
            .h(px(RULER))
            .flex_none()
            .mx(px(GUTTER))
            .relative()
            .children(GRID_HZ.map(|(hz, label)| {
                axis_label(label.into(), p)
                    .left(relative(across(hz as f32)))
                    .ml(px(-20.0))
                    .w(px(40.0))
                    .text_center()
            }));
        div()
            .flex_1()
            .min_h(px(if self.compact { 250.0 } else { 220.0 }))
            .rounded(px(14.0))
            .bg(p.screen_bg)
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(self.render_eq_head(target, index, effect, range, readout, cx, p))
            .child(plot)
            .child(ruler)
    }

    /// How wide the editor is; its last frame knows.
    fn eq_width(&self) -> f32 {
        let anchors = self.anchors.borrow();
        let wide = anchors.get("eq").map(|b| dp(b.size.width) + 2.0 * GUTTER);
        wide.unwrap_or(if self.compact { 380.0 } else { 900.0 })
    }

    /// The top of the display: the selected band in large, what is under the
    /// pointer, and what the graph shows.
    #[allow(clippy::too_many_arguments)]
    fn render_eq_head(
        &mut self,
        target: &ChainTarget,
        index: usize,
        effect: &EffectConfig,
        range: f32,
        pointer: Option<String>,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Div {
        let bands = effect.bands.as_deref().unwrap_or_default();
        let current = self.selected_band.min(bands.len().saturating_sub(1));
        let wide = self.eq_width() >= WIDE;
        let tool = |key: &'static str, label: String| {
            quiet(key, p)
                .h(px(24.0))
                .px_2()
                .relative()
                .child(self.track(key))
                .child(text(label, 11.0, p.text_secondary).whitespace_nowrap())
        };
        let shows = if self.eq.frozen { "frozen" } else { "spectrum" };
        let tools = div()
            .flex()
            .flex_none()
            .child(
                tool("eq-range", format!("±{range:.0} dB")).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.open_menu(MenuKind::EqRange, "eq-range", window);
                        cx.notify();
                    },
                )),
            )
            .child(
                tool("eq-view", shows.into()).on_click(cx.listener(|this, _, window, cx| {
                    this.open_menu(MenuKind::EqView, "eq-view", window);
                    cx.notify();
                })),
            );
        let under = pointer.map(|says| text(says, 11.0, p.text_secondary).whitespace_nowrap());
        let head = div().flex_none().flex().justify_between().gap_3();
        let Some(band) = bands.get(current).filter(|_| wide) else {
            let left = match under {
                Some(says) => says,
                None if bands.is_empty() => {
                    text("double-click to add a band", 11.0, p.text_tertiary)
                }
                None => div(),
            };
            return head
                .items_center()
                .h(px(30.0))
                .pl(px(14.0))
                .pr(px(6.0))
                .child(left.min_w_0().truncate())
                .child(tools);
        };
        let color = if band.enabled {
            p.band(current)
        } else {
            p.text_tertiary
        };
        let glyph = SHAPES.iter().find(|(shape, ..)| *shape == band.shape);
        let mut values = div().flex().items_start().gap(px(6.0)).child(
            div()
                .mr(px(8.0))
                .size(px(42.0))
                .rounded(px(9.0))
                .bg(color)
                .flex()
                .items_center()
                .justify_center()
                .children(glyph.map(|(_, _, glyph)| icon(glyph, px(24.0), p.ink_on(color)))),
        );
        for (value, label, _) in self.eq_values(target, index, current, *band, p) {
            values = values.child(self.render_readout(value, label, cx, p));
        }
        head.items_start()
            .pt(px(12.0))
            .pb(px(2.0))
            .pl(px(14.0))
            .pr(px(6.0))
            .child(values)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(2.0))
                    .child(tools)
                    .child(div().px_2().children(under)),
            )
    }

    /// A value in the display, large. A click types another.
    fn render_readout(
        &self,
        value: ValueId,
        label: &'static str,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> gpui::Stateful<Div> {
        let shown = self.value_text(&value);
        // The unit, or the "k" of it, is small beside the number.
        let roomy = self.eq_width() >= ROOMY;
        let large = if roomy { 22.0 } else { 17.0 };
        let split = shown.find(|c: char| c == ' ' || c.is_alphabetic());
        let (number, unit) = shown.split_at(split.unwrap_or(shown.len()));
        let typing = self.typing(&EditTarget::Value(value.clone()));
        let edit = value.clone();
        div()
            .id(id(format!("readout {value:?}")))
            .min_w(px(if roomy { 72.0 } else { 54.0 }))
            .px(px(if roomy { 8.0 } else { 4.0 }))
            .rounded(px(8.0))
            .cursor_text()
            .hover(move |s| s.bg(p.quiet_hover_bg))
            .child(text(label, 10.5, p.text_tertiary).line_height(px(14.0)))
            .child(match typing {
                Some(line) => Self::typed_line(line, large - 2.0, p).h(px(28.0)),
                None => div()
                    .h(px(28.0))
                    .flex()
                    .items_baseline()
                    .gap(px(3.0))
                    .whitespace_nowrap()
                    .child(text(number.to_owned(), large, p.text_primary).line_height(px(28.0)))
                    .when(roomy, |el| {
                        el.child(text(unit.trim().to_owned(), 11.0, p.text_secondary))
                    })
                    // The "k" of a frequency is never left out.
                    .when(!roomy && unit.contains("kHz"), |el| {
                        el.child(text("k", 11.0, p.text_secondary))
                    }),
            })
            .on_mouse_down(MouseButton::Right, Self::resetting(&value, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                crate::theme::take_keyboard(window);
                this.edit_value(edit.clone());
                cx.notify();
            }))
    }

    /// What can be set of a band, with a name and a colour for each.
    fn eq_values(
        &self,
        target: &ChainTarget,
        index: usize,
        current: usize,
        band: EqBand,
        p: Palette,
    ) -> Vec<(ValueId, &'static str, Hsla)> {
        let color = p.band(current);
        let value = |param| ValueId::Band(target.clone(), index, current, param);
        let mut values = vec![(value(BandParam::Frequency), "freq", color)];
        if band.shape.has_gain() {
            values.push((value(BandParam::Gain), "gain", color));
        }
        values.push((value(BandParam::Q), "width", color));
        if band.shape.can_be_dynamic() {
            values.push((value(BandParam::Range), "dynamic", color));
            if band.is_dynamic() {
                values.push((value(BandParam::Threshold), "threshold", color));
            }
        }
        let output = ValueId::Effect(target.clone(), index, Param::Output);
        values.push((output, "level", p.text_primary));
        values
    }

    /// A key for each of the bands there can be. An empty one adds a band.
    fn render_eq_keys(
        &self,
        target: &ChainTarget,
        index: usize,
        bands: &[EqBand],
        current: usize,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Div {
        let columns = if self.eq_width() >= WIDE { 16 } else { 8 };
        // On a small window, only as many rows as there is something in.
        let rows = (bands.len() + 1).min(MAX_BANDS).div_ceil(columns);
        let mut keys = div().flex().flex_col().flex_none().gap(px(4.0));
        for row in 0..rows {
            let mut line = div().flex().gap(px(4.0));
            for i in row * columns..(row + 1) * columns {
                line = line.child(self.render_eq_key(target, index, i, bands, current, cx, p));
            }
            keys = keys.child(line);
        }
        keys
    }

    #[allow(clippy::too_many_arguments)]
    fn render_eq_key(
        &self,
        target: &ChainTarget,
        index: usize,
        i: usize,
        bands: &[EqBand],
        current: usize,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> gpui::Stateful<Div> {
        let owner = target.clone();
        let key = |fill: Hsla, hover: Hsla| {
            hover_button(id(format!("band {i}")), hover)
                .bg(fill)
                .flex_1()
                .min_w_0()
                .h(px(44.0))
                .px(px(7.0))
                .py(px(5.0))
                .flex_col()
                .items_start()
                .justify_between()
        };
        let number = |ink: Hsla| {
            text(format!("{}", i + 1), 11.0, ink)
                .line_height(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
        };
        let Some(band) = bands.get(i) else {
            let next = i == bands.len();
            return key(p.track_bg, p.button_hover_bg)
                .child(number(p.text_tertiary))
                .when(next, |el| {
                    el.child(icon("icons/plus.svg", px(12.0), p.text_secondary))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    let band = EqBand {
                        frequency_hz: free_spot(&this.eq_bands(&owner, index)),
                        ..Default::default()
                    };
                    this.add_band(&owner, index, band);
                    cx.notify();
                }));
        };
        let color = p.band(i);
        let grouped = self.eq.group.len() > 1 && self.eq.group.contains(&i);
        let (fill, hover, ink) = if i == current && band.enabled {
            (color, color.opacity(0.88), p.ink_on(color))
        } else if i == current || grouped {
            (color.opacity(0.35), color.opacity(0.45), p.text_primary)
        } else {
            (p.button_bg, p.button_hover_bg, p.text_primary)
        };
        let light = if i == current && band.enabled {
            ink
        } else {
            color
        };
        let menu = target.clone();
        key(fill, hover)
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(number(ink))
                    .child(
                        div()
                            .size(px(6.0))
                            .rounded_full()
                            .bg(light)
                            .opacity(if band.enabled { 1.0 } else { 0.3 }),
                    ),
            )
            .child(
                text(short_freq(band.frequency_hz), 12.0, ink)
                    .line_height(px(16.0))
                    .whitespace_nowrap()
                    .opacity(if band.enabled { 1.0 } else { 0.55 }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.modifiers().control {
                    this.toggle_in_group(i);
                } else {
                    this.select_band(i);
                }
                // A second click turns the band off or on.
                if event.click_count() >= 2 {
                    this.edit_eq(&owner, index, i, EqEdit::Toggle);
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if this.with_group(i).len() == 1 {
                        this.select_band(i);
                    }
                    let kind = MenuKind::EqBand(menu.clone(), index, i);
                    this.eq_menu_at(kind, event.position, window);
                    cx.notify();
                }),
            )
    }

    pub fn render_eq(
        &mut self,
        target: &ChainTarget,
        index: usize,
        effect: &EffectConfig,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let bands = effect.bands.clone().unwrap_or_default();
        let current = self.selected_band.min(bands.len().saturating_sub(1));
        let graph = self.render_eq_graph(target, index, effect, cx, p);
        let keys = self.render_eq_keys(target, index, &bands, current, cx, p);
        div()
            .id("eq")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(graph)
            .child(keys)
            .when_some(bands.get(current).copied(), |view, band| {
                view.child(self.render_eq_band(target, index, current, band, cx, p))
            })
    }

    /// The keys of the shapes: two rows of four, or one of all on a small
    /// window.
    fn render_eq_shapes(
        &self,
        target: &ChainTarget,
        index: usize,
        band: EqBand,
        wide: bool,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Div {
        let color = p.band(self.selected_band);
        let columns = if wide { 4 } else { 8 };
        let mut keys = div().flex().flex_col().gap(px(4.0));
        for shapes in SHAPES.chunks(columns) {
            let mut row = div().flex().gap(px(4.0));
            for (shape, name, glyph) in shapes.iter().copied() {
                let on = shape == band.shape;
                let owner = target.clone();
                row = row.child(
                    hover_button(id(format!("shape {name}")), p.button_hover_bg)
                        .bg(if on { p.button_hover_bg } else { p.button_bg })
                        .map(|el| {
                            if wide {
                                el.w(px(64.0))
                            } else {
                                el.flex_1().min_w_0()
                            }
                        })
                        .h(px(if wide { 54.0 } else { 38.0 }))
                        .flex_col()
                        .gap(px(3.0))
                        .child(icon(
                            glyph,
                            px(20.0),
                            if on { color } else { p.text_secondary },
                        ))
                        .when(wide, |el| {
                            let ink = if on { p.text_primary } else { p.text_secondary };
                            el.child(text(name.to_lowercase(), 10.5, ink).whitespace_nowrap())
                        })
                        .when(!wide, |el| {
                            el.tooltip(move |_, cx| cx.new(|_| Tip(name.into(), p)).into())
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.edit_eq(&owner, index, this.selected_band, EqEdit::Shape(shape));
                            cx.notify();
                        })),
                );
            }
            keys = keys.child(row);
        }
        keys
    }

    /// How steep a cut is.
    fn render_eq_slopes(
        &self,
        target: &ChainTarget,
        index: usize,
        band: EqBand,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Div {
        let color = p.band(self.selected_band);
        let mut keys = div().mx_2().flex().flex_col().items_center().gap(px(4.0));
        for slopes in SLOPES.chunks(4) {
            let mut row = div().flex().gap(px(4.0));
            for slope in slopes.iter().copied() {
                let on = slope == band.slope_db;
                let owner = target.clone();
                let ink = if on {
                    p.ink_on(color)
                } else {
                    p.text_secondary
                };
                row = row.child(
                    hover_button(
                        id(format!("slope {slope}")),
                        if on { color } else { p.button_hover_bg },
                    )
                    .bg(if on { color } else { p.button_bg })
                    .w(px(36.0))
                    .h(px(31.0))
                    .child(text(format!("{slope:.0}"), 11.5, ink))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let selected = this.selected_band;
                        this.update_effect(&owner, index, |e| {
                            if let Some(band) = e.bands.as_mut().and_then(|b| b.get_mut(selected)) {
                                band.slope_db = slope;
                            }
                        });
                        cx.notify();
                    })),
                );
            }
            keys = keys.child(row);
        }
        keys.child(text("slope, dB per octave", 11.0, p.text_secondary).pt(px(2.0)))
    }

    /// What changes the selected band.
    fn render_eq_band(
        &mut self,
        target: &ChainTarget,
        index: usize,
        current: usize,
        band: EqBand,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Div {
        let wide = self.eq_width() >= WIDE;
        let shapes = self.render_eq_shapes(target, index, band, wide, cx, p);
        // A microphone is the same on both sides.
        let places = (*target != ChainTarget::Mic).then(|| {
            let owner = target.clone();
            let active = PLACES.iter().position(|(at, _)| *at == band.placement);
            let names = PLACES.map(|(_, name)| name.to_lowercase());
            self.choices("place", &names, active, cx, p, move |this, choice| {
                let place = EqEdit::Place(PLACES[choice].0);
                this.edit_eq(&owner, index, this.selected_band, place);
            })
        });
        let owner = target.clone();
        let remove = icon_button("remove-band", "icons/trash.svg", p.text_secondary, p).on_click(
            cx.listener(move |this, _, _, cx| {
                this.remove_band(&owner, index, current);
                cx.notify();
            }),
        );
        let line = div()
            .flex()
            .items_start()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .min_w_0()
                    .h(px(34.0))
                    .flex()
                    .items_center()
                    .children(places),
            )
            .child(remove);
        let size = if (WIDE..ROOMY).contains(&self.eq_width()) {
            50.0
        } else {
            66.0
        };
        let mut knobs = div()
            .flex_1()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_y(px(8.0));
        for (value, label, color) in self.eq_values(target, index, current, band, p) {
            let knob = self.encoder(value, label, color, size, !wide, cx, p);
            knobs = knobs.child(
                div()
                    .flex_1()
                    .min_w(px(size + 6.0))
                    .flex()
                    .justify_center()
                    .child(knob),
            );
        }
        // Where the knobs would be that a cut has no use for.
        if band.shape.is_cut() {
            knobs = knobs.child(self.render_eq_slopes(target, index, band, cx, p));
        }
        let controls = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(line)
            .child(knobs);
        div()
            .flex_none()
            .flex()
            .gap(px(14.0))
            .when(!wide, |el| el.flex_col().gap(px(10.0)))
            .child(shapes)
            .child(controls)
    }
}

/// How much the spectra can be tilted, in dB per octave.
const TILTS: [f32; 4] = [0.0, 3.0, 4.5, 6.0];

/// Where a frequency is over the width of the graph, 0 to 1.
pub fn across(hz: f32) -> f32 {
    ((f64::from(hz) / MIN_FREQ).ln() / (MAX_FREQ / MIN_FREQ).ln()) as f32
}

fn axis_label(label: String, p: Palette) -> Div {
    text(label, 10.0, p.text_tertiary)
        .absolute()
        .h(px(LABEL))
        .line_height(px(LABEL))
        .whitespace_nowrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_range_grows_to_hold_every_band() {
        let band = |gain_db, range_db| EqBand {
            gain_db,
            range_db,
            ..Default::default()
        };
        assert_eq!(range_for(&[], 6.0), 6.0);
        assert_eq!(range_for(&[band(12.0, 0.0)], 6.0), 12.0);
        assert_eq!(range_for(&[band(-12.5, 0.0)], 6.0), 30.0);
        assert_eq!(range_for(&[band(-2.0, -8.0)], 6.0), 12.0);
        let cut = EqBand {
            shape: EqShape::LowCut,
            ..band(20.0, 0.0)
        };
        assert_eq!(range_for(&[cut], 3.0), 3.0);
    }

    #[test]
    fn a_new_band_goes_where_there_is_room() {
        let at = |frequency_hz| EqBand {
            frequency_hz,
            ..Default::default()
        };
        assert_eq!(free_spot(&[]), 1000.0);
        let mut bands = Vec::new();
        for _ in 0..MAX_BANDS {
            let hz = free_spot(&bands);
            assert!((60.0..=12_000.0).contains(&hz));
            assert!(bands.iter().all(|b: &EqBand| b.frequency_hz != hz));
            bands.push(at(hz));
        }
        assert_eq!(short_freq(60.0), "60");
        assert_eq!(short_freq(1234.0), "1.2k");
        assert_eq!(short_freq(9960.0), "10k");
    }

    #[test]
    fn bands_move_together_and_stay_in_range() {
        let was = EqBand {
            gain_db: 3.0,
            ..Default::default()
        };
        let moved = moved_band(&was, 1.0, -2.9);
        assert_eq!((moved.frequency_hz, moved.gain_db), (2000.0, 0.0));
        assert_eq!(moved_band(&was, 9.0, 60.0).frequency_hz, 20_000.0);
        assert_eq!(moved_band(&was, 0.0, 60.0).gain_db, 30.0);
        let notch = EqBand {
            shape: EqShape::Notch,
            ..was
        };
        assert_eq!(moved_band(&notch, 0.0, 9.0).gain_db, 3.0);
    }
}
