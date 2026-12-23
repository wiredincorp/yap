//! The editor of a parametric EQ: the graph and what the mouse does in it,
//! the bands as chips, and the controls of the selected band.

use std::time::{Duration, Instant};

use gpui::{
    Bounds, ClickEvent, Context, Div, Hsla, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    Pixels, Point, ScrollEvent, Window, div, prelude::*, relative, rgba, size,
};
use serde::Deserialize;
use serde_json::json;

use crate::app::{ChainTarget, Drag, YapApp};
use crate::chain_types::{EffectConfig, EqBand, EqShape, Placement};
use crate::eq_canvas::{
    BAND_COLORS, CORNER, DEPTHS, EqGraph, GRID_HZ, MARGIN, MAX_FREQ, MIN_FREQ, Peak, Plot, RANGES,
    format_freq, freq_to_note, peaks, render_eq_canvas, response_db_at, tilted,
};
use crate::icons::icon;
use crate::menu::{Action, Item, MenuKind, item};
use crate::scale::{dp, px};
use crate::theme::Palette;
use crate::ui::{icon_button, id, quiet, text};
use crate::values::{BandParam, Param, ValueId};

pub const SHAPES: [(EqShape, &str); 8] = [
    (EqShape::LowCut, "Low cut"),
    (EqShape::LowShelf, "Low shelf"),
    (EqShape::Bell, "Bell"),
    (EqShape::Notch, "Notch"),
    (EqShape::BandPass, "Band pass"),
    (EqShape::TiltShelf, "Tilt"),
    (EqShape::HighShelf, "High shelf"),
    (EqShape::HighCut, "High cut"),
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
/// What a band's gain follows until it is chosen: how far it moves.
const NEW_RANGE: f32 = -6.0;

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
            rate: 48_000.0,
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

pub fn band_color(index: usize) -> Hsla {
    rgba((BAND_COLORS[index % BAND_COLORS.len()] << 8) | 0xFF).into()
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

    pub fn take_eq(&mut self, reading: &EqReading) {
        // The curve leaves out the EQ level, so the spectrum after it does too.
        // Otherwise a cut would seem to be where the curve shows a boost.
        let level = self.eq.shown.as_ref().and_then(|(target, index)| {
            let effect = self.chain(target).effects.get(*index)?;
            Some(effect.output_db)
        });
        let level = level.unwrap_or(0.0);
        let eq = &mut self.eq;
        if eq.heard != eq.shown {
            eq.heard = eq.shown.clone();
            eq.before.clear();
            eq.after.clear();
        }
        if reading.sample_rate >= 8000.0 {
            eq.rate = reading.sample_rate;
        }
        let db = |tenths: &i32| *tenths as f32 / 10.0;
        eq.moved = reading.bands.iter().map(db).collect();
        // A grabbed peak must stay where it was taken.
        if matches!(self.drag, Some(Drag::Eq(EqDrag::New { .. }))) {
            return;
        }
        for (shown, new, level) in [
            (&mut eq.before, &reading.before, 0.0),
            (&mut eq.after, &reading.after, level),
        ] {
            let db = |tenths| db(tenths) - level;
            if eq.frozen && shown.len() == new.len() {
                for (shown, new) in shown.iter_mut().zip(new) {
                    *shown = shown.max(db(new));
                }
            } else {
                *shown = new.iter().map(db).collect();
            }
        }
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
        items.extend(SHAPES.map(|(shape, name)| {
            item("Shape", name, edit(EqEdit::Shape(shape))).checked(shape == band.shape)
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
        let compact = self.compact;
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
            let place = (f64::from(hz) / MIN_FREQ).ln() / (MAX_FREQ / MIN_FREQ).ln();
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
        let graph = EqGraph {
            bands,
            selected,
            group,
            range,
            rate: self.eq.rate,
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
        let corner = |key: &'static str, label: String| {
            quiet(key, p)
                .h(px(22.0))
                .px_2()
                .occlude()
                .relative()
                .child(self.track(key))
                .child(text(label, 11.0, p.text_secondary))
        };
        div()
            .id("eq-graph")
            .flex_1()
            .min_h(px(if compact { 190.0 } else { 150.0 }))
            .rounded(px(CORNER))
            .bg(p.track_bg)
            .relative()
            .overflow_hidden()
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
            .child(render_eq_canvas(graph, p, move |bounds| {
                anchors.borrow_mut().insert("eq".into(), bounds);
            }))
            .child(
                // The same area as the canvas uses for its levels.
                div()
                    .absolute()
                    .top(px(MARGIN))
                    .bottom(px(MARGIN))
                    .left_0()
                    .right_0()
                    .children(
                        [-1.0, -2.0 / 3.0, -1.0 / 3.0, 0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0].map(
                            |share: f32| {
                                let db = (range * share).round();
                                let label = if db == 0.0 {
                                    "0".into()
                                } else {
                                    format!("{db:+.0}").replace('-', "−")
                                };
                                axis_label(label, p)
                                    .left_2()
                                    .top(relative((1.0 - share) / 2.0))
                                    .mt(px(-LABEL / 2.0))
                            },
                        ),
                    )
                    // The scale of the spectra, which is another one. Its top
                    // is under the buttons.
                    .children((1..=5).map(|step| {
                        let share = step as f32 / 6.0;
                        axis_label(format!("−{:.0}", depth * share), p)
                            .right_2()
                            .top(relative(share))
                            .mt(px(-LABEL / 2.0))
                            .opacity(0.75)
                    })),
            )
            .children(GRID_HZ.map(|(hz, label)| {
                let share = (hz / MIN_FREQ).ln() / (MAX_FREQ / MIN_FREQ).ln();
                axis_label(label.into(), p)
                    .left(relative(share as f32))
                    .ml(px(4.0))
                    .bottom(px(3.0))
            }))
            .children(readout.map(|says| {
                div()
                    .absolute()
                    .top(px(5.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        text(says, 11.0, p.text_primary)
                            .px_2()
                            .rounded(px(6.0))
                            .bg(p.track_bg),
                    )
            }))
            .child(
                div()
                    .absolute()
                    .top(px(3.0))
                    .right(px(4.0))
                    .flex()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        corner("eq-range", format!("±{range:.0} dB")).on_click(cx.listener(
                            |this, _, window, cx| {
                                this.open_menu(MenuKind::EqRange, "eq-range", window);
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        corner(
                            "eq-view",
                            if self.eq.frozen {
                                "Frozen".into()
                            } else {
                                "Spectrum".into()
                            },
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_menu(MenuKind::EqView, "eq-view", window);
                            cx.notify();
                        })),
                    ),
            )
    }

    fn render_eq_chips(
        &self,
        target: &ChainTarget,
        index: usize,
        bands: &[EqBand],
        current: usize,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Div {
        let mut chips = div().flex().flex_none().flex_wrap().items_center().gap_1();
        for (i, band) in bands.iter().enumerate() {
            let owner = target.clone();
            let on = i == current || self.eq.group.len() > 1 && self.eq.group.contains(&i);
            chips = chips.child(
                quiet(id(format!("band {i}")), p)
                    .h(px(30.0))
                    .px_2()
                    .gap_2()
                    .when(on, |el| el.bg(p.card_selected_bg))
                    .child(
                        div()
                            .size(px(9.0))
                            .rounded_full()
                            .bg(band_color(i))
                            .opacity(if band.enabled { 1.0 } else { 0.35 }),
                    )
                    .child(text(format_freq(band.frequency_hz), 12.0, p.text_primary))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        this.select_band(i);
                        // A second click turns the band off or on.
                        if event.click_count() >= 2 {
                            this.edit_eq(&owner, index, i, EqEdit::Toggle);
                        }
                        cx.notify();
                    })),
            );
        }
        if bands.len() < MAX_BANDS {
            let owner = target.clone();
            chips = chips.child(
                quiet("add-band", p)
                    .h(px(30.0))
                    .px_2()
                    .gap_1()
                    .child(icon("icons/plus.svg", px(12.0), p.accent))
                    .child(text("Band", 12.0, p.accent))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.add_band(&owner, index, EqBand::default());
                        cx.notify();
                    })),
            );
        }
        chips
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
        let chips = self.render_eq_chips(target, index, &bands, current, cx, p);
        div()
            .id("eq")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .child(graph)
            .child(chips)
            .when_some(bands.get(current).copied(), |view, band| {
                view.children(self.render_eq_band(target, index, current, band, cx, p))
            })
    }

    /// The rows that change the selected band.
    fn render_eq_band(
        &mut self,
        target: &ChainTarget,
        index: usize,
        current: usize,
        band: EqBand,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Vec<Div> {
        let compact = self.compact;
        let edit = move |app: &mut Self, target: &ChainTarget, edit| {
            app.edit_eq(target, index, app.selected_band, edit);
        };
        let owner = target.clone();
        let active = SHAPES.iter().position(|(shape, _)| *shape == band.shape);
        let shapes = self.choices(
            "shape",
            &SHAPES.map(|(_, name)| name),
            active,
            cx,
            p,
            move |this, choice| edit(this, &owner, EqEdit::Shape(SHAPES[choice].0)),
        );
        // A microphone is the same on both sides.
        let places = (*target != ChainTarget::Mic).then(|| {
            let owner = target.clone();
            let active = PLACES.iter().position(|(at, _)| *at == band.placement);
            self.choices(
                "place",
                &PLACES.map(|(_, name)| name),
                active,
                cx,
                p,
                move |this, choice| edit(this, &owner, EqEdit::Place(PLACES[choice].0)),
            )
        });
        let owner = target.clone();
        let slopes = band.shape.is_cut().then(|| {
            let names = SLOPES.map(|slope| format!("{slope:.0}"));
            let active = SLOPES.iter().position(|slope| *slope == band.slope_db);
            let choices = self.choices("band-slope", &names, active, cx, p, move |this, choice| {
                let selected = this.selected_band;
                this.update_effect(&owner, index, |e| {
                    if let Some(band) = e.bands.as_mut().and_then(|b| b.get_mut(selected)) {
                        band.slope_db = SLOPES[choice];
                    }
                });
            });
            div()
                .flex_none()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(text("Slope, dB per octave", 12.0, p.text_secondary))
                .child(choices)
        });
        let owner = target.clone();
        let top = div()
            .flex_none()
            .flex()
            .items_start()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(shapes)
                    .children(places),
            )
            .child(
                icon_button("remove-band", "icons/trash.svg", p.text_secondary, p)
                    .flex_none()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.remove_band(&owner, index, current);
                        cx.notify();
                    })),
            );

        let color = band_color(current);
        let value = |param| ValueId::Band(target.clone(), index, current, param);
        let mut knobs = vec![(value(BandParam::Frequency), "Frequency", color)];
        if band.shape.has_gain() {
            knobs.push((value(BandParam::Gain), "Gain", color));
        }
        knobs.push((value(BandParam::Q), "Width (Q)", color));
        if band.shape.can_be_dynamic() {
            knobs.push((value(BandParam::Range), "Dynamic", color));
            if band.is_dynamic() {
                knobs.push((value(BandParam::Threshold), "Threshold", color));
            }
        }
        let output = ValueId::Effect(target.clone(), index, Param::Output);
        knobs.push((output, "EQ level", p.accent));
        let size = if compact { 60.0 } else { 74.0 };
        // Even places over the whole width.
        let mut row = div()
            .flex_none()
            .w_full()
            .flex()
            .flex_wrap()
            .items_start()
            .gap_y(px(8.0));
        for (value, label, color) in knobs {
            row = row.child(
                div()
                    .flex_1()
                    .min_w(px(size + 12.0))
                    .flex()
                    .justify_center()
                    .child(self.knob(value, label, size, color, cx, p)),
            );
        }
        let mut rows = vec![top];
        rows.extend(slopes);
        rows.push(row);
        rows
    }
}

/// How much the spectra can be tilted, in dB per octave.
const TILTS: [f32; 4] = [0.0, 3.0, 4.5, 6.0];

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
