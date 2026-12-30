//! The bar under every page. It is made of modules: the microphone and where
//! other apps hear it, the key of what plays, the levels, how far behind the
//! sound is, and what is used most: mute, listening to yourself, and audio on
//! or off. Each stands at the left, in the middle or at the right, and is
//! dragged to wherever it should be; the others make room. A right-click picks
//! which ones there are and how the levels look. On the Headphones page, the
//! headphones stand in the microphone's place and their volume in the levels'.

use std::collections::HashMap;

use gpui::{
    AnyElement, Bounds, Context, FontWeight, Hsla, MouseButton, MouseDownEvent, Pixels, Point, div,
    prelude::*, size,
};
use serde_json::{Value, json};

use crate::app::{Drag, MainTab, SettingsTab, YapApp};
use crate::cables;
use crate::controls::{Meter, render_studio_meter};
use crate::device_page::Part;
use crate::icons::icon;
use crate::levels::{LevelStyle, Trace, render_classic, render_wave};
use crate::menu::{Action, MenuKind};
use crate::rows::Spring;
use crate::scale::{dp, pick, px};
use crate::scenes::blend;
use crate::theme::Palette;
use crate::ui::{Tip, id, quiet, text};

const LAYOUT: &str = "FooterLayout";
/// What 1.8.0 kept: one row without places.
const ORDER: &str = "FooterOrder";
const HIDDEN: &str = "FooterHidden";
const LEVELS: &str = "FooterLevels";
/// The modules that are off until they are asked for, and were.
const ADDED: &str = "FooterAdded";
/// How far the pointer moves before a press becomes a drag.
const SLOP: f32 = 5.0;
/// From the ends of the bar to the window's.
const SIDE: f32 = 12.0;
const GAP: f32 = 8.0;
/// A window narrower than this has no room for the headphones too.
const TIGHT: f32 = 390.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Module {
    Mic,
    Headphones,
    Key,
    Levels,
    Delay,
    Mute,
    Listen,
    Power,
}

impl Module {
    pub const ALL: [Self; 8] = [
        Self::Mic,
        Self::Headphones,
        Self::Key,
        Self::Levels,
        Self::Delay,
        Self::Mute,
        Self::Listen,
        Self::Power,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mic => "Microphone",
            Self::Headphones => "Headphones",
            Self::Key => "Key",
            Self::Levels => "Levels",
            Self::Delay => "Delay",
            Self::Mute => "Mute",
            Self::Listen => "Hear yourself",
            Self::Power => "Audio on and off",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Mic => "icons/mic.svg",
            Self::Headphones => "icons/headphones.svg",
            Self::Key => "icons/pitch.svg",
            Self::Levels => "icons/wave.svg",
            Self::Delay => "icons/clock.svg",
            Self::Mute => "icons/mic-off.svg",
            Self::Listen => "icons/headphones.svg",
            Self::Power => "icons/power.svg",
        }
    }

    /// Its name in the settings file.
    pub fn name(self) -> &'static str {
        match self {
            Self::Mic => "Mic",
            Self::Headphones => "Headphones",
            Self::Key => "Key",
            Self::Levels => "Levels",
            Self::Delay => "Delay",
            Self::Mute => "Mute",
            Self::Listen => "Listen",
            Self::Power => "Power",
        }
    }

    /// Where it stands until it is moved: left, middle or right.
    fn zone(self) -> usize {
        match self {
            Self::Mic | Self::Headphones => 0,
            Self::Key | Self::Levels => 1,
            _ => 2,
        }
    }

    /// The least width it can do with, and the one it likes.
    fn widths(self) -> (f32, f32) {
        let button = pick(44.0, 38.0);
        match self {
            Self::Mic => (64.0, 300.0),
            Self::Headphones => (button, 220.0),
            Self::Key => (52.0, 96.0),
            Self::Levels => (90.0, 440.0),
            Self::Delay => (54.0, 66.0),
            Self::Mute | Self::Listen => (button, button),
            Self::Power => (button, pick(100.0, 88.0)),
        }
    }
}

/// The modules at the left, in the middle and at the right.
type Zones = [Vec<Module>; 3];

/// The saved places. A module that is not in them, such as a new one, goes
/// behind the one it normally follows.
fn zoned(saved: Option<&Value>, order: &[String]) -> Zones {
    let find = |name: &str| Module::ALL.into_iter().find(|m| m.name() == name);
    let mut zones = Zones::default();
    if let Some(saved) = saved.and_then(Value::as_array) {
        for (zone, names) in zones.iter_mut().zip(saved) {
            let names = names.as_array().into_iter().flatten();
            zone.extend(names.filter_map(|name| find(name.as_str()?)));
        }
    } else {
        for module in order.iter().filter_map(|name| find(name)) {
            zones[module.zone()].push(module);
        }
    }
    let mut seen = Vec::new();
    for zone in &mut zones {
        zone.retain(|module| {
            let new = !seen.contains(module);
            seen.push(*module);
            new
        });
    }
    for (index, module) in Module::ALL.into_iter().enumerate() {
        if seen.contains(&module) {
            continue;
        }
        // The headphones go with the mic, wherever that was moved.
        let mic = |zone: &Vec<Module>| zone.contains(&Module::Mic);
        let with_mic = zones.iter().position(mic);
        let at = with_mic.filter(|_| module == Module::Headphones);
        let zone = &mut zones[at.unwrap_or(module.zone())];
        let earlier = |m: &Module| match module {
            Module::Headphones => *m == Module::Mic,
            _ => Module::ALL[..index].contains(m),
        };
        let at = zone.iter().rposition(earlier).map_or(0, |at| at + 1);
        zone.insert(at, module);
    }
    zones
}

/// The left edge and the width of each module in a bar this wide. All shrink
/// by the same share when there is little room. The middle ones stand in the
/// middle, as far as the others let them.
fn arrange(zones: &Zones, width: f32) -> Vec<(Module, f32, f32)> {
    let gaps = |zone: &Vec<Module>| zone.len().saturating_sub(1) as f32 * GAP;
    let filled = zones.iter().filter(|zone| !zone.is_empty()).count();
    let spaces = zones.iter().map(gaps).sum::<f32>() + filled.saturating_sub(1) as f32 * GAP;
    let (mut least, mut most) = (spaces, spaces);
    for module in zones.iter().flatten() {
        least += module.widths().0;
        most += module.widths().1;
    }
    let share = ((width - least) / (most - least).max(1.0)).clamp(0.0, 1.0);
    let wide = |module: &Module| {
        let (least, most) = module.widths();
        (least + (most - least) * share).floor()
    };
    let lengths: Vec<f32> = zones
        .iter()
        .map(|zone| zone.iter().map(wide).sum::<f32>() + gaps(zone))
        .collect();
    let after = |length: f32| if length > 0.0 { length + GAP } else { 0.0 };
    let last = width - lengths[2];
    let middle = ((width - lengths[1]) / 2.0)
        .min(width - after(lengths[2]) - lengths[1])
        .max(after(lengths[0]));
    let mut places = Vec::new();
    for (zone, start) in zones.iter().zip([0.0, middle, last]) {
        let mut x = start;
        for module in zone {
            places.push((*module, x, wide(module)));
            x += wide(module) + GAP;
        }
    }
    places
}

/// Where a module held with its middle at `middle` belongs: the place that
/// would put it nearest to there.
fn nearest(zones: &Zones, held: Module, middle: f32, width: f32) -> Zones {
    let mut rest = zones.clone();
    for zone in &mut rest {
        zone.retain(|module| *module != held);
    }
    let mut best = (f32::MAX, zones.clone());
    for zone in 0..rest.len() {
        for at in 0..=rest[zone].len() {
            let mut tried = rest.clone();
            tried[zone].insert(at, held);
            let places = arrange(&tried, width);
            let place = places.iter().find(|(module, ..)| *module == held);
            let away = place.map_or(f32::MAX, |(_, x, w)| (x + w / 2.0 - middle).abs());
            if away < best.0 - 0.5 {
                best = (away, tried);
            }
        }
    }
    best.1
}

/// Puts `shown` modules, moved among themselves, back among the hidden ones:
/// each hidden one stays behind the one it stood behind.
fn with_hidden(all: &Zones, shown: &Zones) -> Zones {
    let is_shown = |module: &Module| shown.iter().flatten().any(|m| m == module);
    let mut merged = shown.clone();
    for (index, zone) in all.iter().enumerate() {
        for (at, module) in zone.iter().enumerate() {
            if is_shown(module) {
                continue;
            }
            let into = &mut merged[index];
            let before = zone[..at].iter().rev();
            let place = before
                .filter_map(|before| into.iter().position(|m| m == before))
                .next();
            into.insert(place.map_or(0, |at| at + 1), *module);
        }
    }
    merged
}

/// A pressed module, which is dragged once the pointer moved a little.
pub struct ModuleDrag {
    module: Module,
    start: Point<Pixels>,
    pub at: Point<Pixels>,
    /// Where in the module it was taken.
    grip: f32,
    moved: bool,
    /// Escape was pressed: it goes back, and the button is still down.
    pub cancelled: bool,
}

impl ModuleDrag {
    pub fn follow(&mut self, at: Point<Pixels>) {
        self.at = at;
        self.moved |= dp(at.x - self.start.x).hypot(dp(at.y - self.start.y)) > SLOP;
    }

    fn is_held(&self) -> bool {
        self.moved && !self.cancelled
    }
}

/// How the modules move to their places.
#[derive(Default)]
pub struct FooterView {
    places: HashMap<Module, (Spring, Spring)>,
    /// The bar's width in the last frame. When it changes, all follow at once.
    width: f32,
    /// How far the held one is lifted.
    lift: Spring,
    /// How far it has turned to the headphones: 0 the mic, 1 the headphones.
    turn: Spring,
}

fn level_text(db: Option<f32>, running: bool) -> String {
    db.filter(|_| running)
        .map_or("−∞ dB".into(), |db| format!("{db:.0} dB"))
}

impl YapApp {
    fn saved_modules(&self, key: &str) -> Vec<String> {
        self.prefs
            .get(key)
            .and_then(|names| serde_json::from_value(names.clone()).ok())
            .unwrap_or_default()
    }

    pub fn module_shown(&self, module: Module) -> bool {
        let list = if module == Module::Headphones {
            ADDED
        } else {
            HIDDEN
        };
        let listed = self
            .saved_modules(list)
            .iter()
            .any(|name| name == module.name());
        listed == (list == ADDED)
    }

    fn all_zones(&self) -> Zones {
        zoned(self.prefs.get(LAYOUT), &self.saved_modules(ORDER))
    }

    fn shown_zones(&self) -> Zones {
        self.all_zones().map(|mut zone| {
            zone.retain(|module| self.module_shown(*module));
            zone
        })
    }

    /// Shows a module or takes it away. One always stays, to right-click on.
    pub fn toggle_module(&mut self, module: Module) {
        if self.module_shown(module) && self.shown_zones().iter().flatten().count() == 1 {
            return;
        }
        let list = if module == Module::Headphones {
            ADDED
        } else {
            HIDDEN
        };
        let mut names = self.saved_modules(list);
        if let Some(at) = names.iter().position(|name| name == module.name()) {
            names.remove(at);
        } else {
            names.push(module.name().to_owned());
        }
        self.prefs.set(list, json!(names));
    }

    pub fn reset_footer(&mut self) {
        for key in [LAYOUT, ORDER, HIDDEN, ADDED, LEVELS] {
            self.prefs.set(key, json!(null));
        }
    }

    pub fn level_style(&self) -> LevelStyle {
        LevelStyle::from_label(self.prefs.text(LEVELS))
    }

    pub fn set_level_style(&mut self, style: LevelStyle) {
        self.prefs.set(LEVELS, json!(style.label()));
    }

    /// Whether the bar is about the headphones: while their page shows.
    fn footer_has_phones(&self) -> bool {
        self.tab == MainTab::Headphones && !self.settings_open
    }

    /// The modules in the bar itself. A narrow window has the levels, and the
    /// delay beside them, on a line of their own.
    fn row_zones(&self) -> (Zones, Vec<Module>) {
        let phones = self.footer_has_phones();
        let mut zones = self.all_zones().map(|mut zone| {
            // These two hold what the Headphones page needs.
            let needed = |m: &Module| phones && matches!(m, Module::Mic | Module::Levels);
            zone.retain(|module| needed(module) || self.module_shown(*module));
            zone
        });
        let mut above = Vec::new();
        if phones || self.width < TIGHT {
            for zone in &mut zones {
                zone.retain(|module| *module != Module::Headphones);
            }
        }
        if self.compact && zones.iter().flatten().any(|m| *m == Module::Levels) {
            for zone in &mut zones {
                zone.retain(|module| {
                    let up = matches!(module, Module::Levels | Module::Delay);
                    if up {
                        above.push(*module);
                    }
                    !up
                });
            }
            above.sort_by_key(|module| *module as u8);
        }
        (zones, above)
    }

    /// The middle of a held module, from the left end of the bar.
    fn held_middle(drag: &ModuleDrag, wide: f32) -> f32 {
        dp(drag.at.x) - SIDE - drag.grip + wide / 2.0
    }

    /// Lets go of a module: it stays at the place it was shown.
    pub fn drop_module(&mut self, drag: &ModuleDrag) {
        if !drag.is_held() {
            return;
        }
        let (zones, _) = self.row_zones();
        let width = self.width - 2.0 * SIDE;
        let wide = self.footer.places.get(&drag.module);
        let wide = wide.map_or(0.0, |(_, wide)| wide.at);
        let middle = Self::held_middle(drag, wide);
        let zones = nearest(&zones, drag.module, middle, width);
        // So do hidden ones, and those on the other line.
        let zones = with_hidden(&self.all_zones(), &zones);
        let names = zones.map(|zone| zone.iter().map(|m| m.name()).collect::<Vec<_>>());
        self.prefs.set(LAYOUT, json!(names));
    }

    pub fn render_footer(
        &mut self,
        cx: &mut Context<Self>,
        p: Palette,
        width: f32,
    ) -> impl IntoElement + use<> {
        let height = pick(48.0, 40.0);
        let across = width - 2.0 * SIDE;
        let (mut zones, above) = self.row_zones();
        let held = match &self.drag {
            Some(Drag::Module(drag)) if drag.is_held() => Some((drag.module, drag.grip, drag.at)),
            _ => None,
        };
        // It stays covered until the button is up, or letting go would click.
        let covered = matches!(&self.drag, Some(Drag::Module(drag)) if drag.moved);
        if let Some(Drag::Module(drag)) = &self.drag
            && drag.is_held()
        {
            let places = arrange(&zones, across);
            let wide = places.iter().find(|(module, ..)| *module == drag.module);
            let wide = wide.map_or(0.0, |(_, _, wide)| *wide);
            let middle = Self::held_middle(drag, wide);
            zones = nearest(&zones, drag.module, middle, across);
        }
        let places = arrange(&zones, across);

        // Everything glides to its place, but follows a resized window at once.
        let jump = (self.footer.width - width).abs() > 0.5;
        self.footer.width = width;
        let turned = f32::from(u8::from(self.footer_has_phones()));
        self.animating |= self.footer.turn.advance(turned, 20.0, self.dt);
        let lifted = if held.is_some() { 1.0 } else { 0.0 };
        self.animating |= self.footer.lift.advance(lifted, 26.0, self.dt);
        let shown: Vec<Module> = places.iter().map(|(module, ..)| *module).collect();
        self.footer
            .places
            .retain(|module, _| shown.contains(module));
        let mut slot = None;
        let mut row = div().relative().w_full().h(px(height));
        let mut drawn = Vec::new();
        for (module, x, wide) in places {
            let place = self
                .footer
                .places
                .entry(module)
                .or_insert((Spring::new(x), Spring::new(wide)));
            let mut moving = place.1.advance(wide, 22.0, self.dt);
            if let Some((_, grip, at)) = held.filter(|(held, ..)| *held == module) {
                // The held one is under the pointer, and its place is shown.
                place.0 = Spring::new(dp(at.x) - SIDE - grip);
                slot = Some((x, wide));
            } else {
                moving |= place.0.advance(x, 22.0, self.dt);
            }
            if jump {
                *place = (Spring::new(x), Spring::new(wide));
            }
            self.animating |= moving;
            drawn.push((module, place.0.at, place.1.at));
        }
        if let Some((x, wide)) = slot {
            row = row.child(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px((height - pick(44.0, 38.0)) / 2.0))
                    .w(px(wide))
                    .h(px(pick(44.0, 38.0)))
                    .rounded(px(12.0))
                    .bg(p.accent.opacity(0.22)),
            );
        }
        // The held one last, over the others.
        drawn.sort_by_key(|(module, ..)| held.is_some_and(|(held, ..)| held == *module));
        let lift = self.footer.lift.at;
        for (module, x, wide) in drawn {
            let is_held = held.is_some_and(|(held, ..)| held == module);
            let element = self.render_module(module, wide, cx, p);
            row = row.child(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(if is_held { -4.0 * lift } else { 0.0 }))
                    .w(px(wide))
                    .h(px(height))
                    .flex()
                    .items_center()
                    .when(is_held, |el| {
                        el.rounded(px(12.0)).bg(p.dialog_bg).shadow_lg()
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, _| {
                            this.drag = Some(Drag::Module(ModuleDrag {
                                module,
                                start: event.position,
                                at: event.position,
                                grip: dp(event.position.x) - SIDE - x,
                                moved: false,
                                cancelled: false,
                            }));
                        }),
                    )
                    .child(element),
            );
        }
        let above = (!above.is_empty()).then(|| {
            let mut line = div().w_full().flex().items_center().gap(px(GAP));
            for module in above {
                let wide = module.widths().1;
                let element = self.render_module(module, wide, cx, p);
                line = line.child(match module {
                    Module::Levels => div().flex_1().min_w_0().child(element),
                    _ => div().flex_none().w(px(wide)).child(element),
                });
            }
            line
        });
        div()
            .id("footer")
            .relative()
            .flex_none()
            .w_full()
            .bg(p.footer_bg)
            .px(px(SIDE))
            .py(px(pick(8.0, 6.0)))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    // The menu opens where the pointer is.
                    let at = Bounds::new(event.position, size(px(0.0), px(0.0)));
                    this.anchors.borrow_mut().insert("footer-menu".into(), at);
                    this.menu = None;
                    this.open_menu(MenuKind::Footer, "footer-menu", window);
                    cx.notify();
                }),
            )
            .children(above)
            .child(row)
            .when(covered, |el| {
                el.child(div().absolute().inset_0().occlude().cursor_grabbing())
            })
    }

    fn render_module(
        &mut self,
        module: Module,
        wide: f32,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> AnyElement {
        match module {
            Module::Mic => self.render_turning(module, pick(48.0, 40.0), cx, p),
            Module::Headphones => self
                .render_headphones_picker(wide, cx, p)
                .into_any_element(),
            Module::Key => self.render_footer_key(wide, cx, p).into_any_element(),
            Module::Levels => {
                // On a line of its own it is only as high as it has to be.
                let resting = match self.level_style() {
                    LevelStyle::Bars => 13.0,
                    _ => 20.0,
                };
                let high = if self.compact {
                    resting + (28.0 - resting) * self.footer.turn.at.clamp(0.0, 1.0)
                } else {
                    pick(48.0, 40.0)
                };
                self.render_turning(module, high, cx, p)
            }
            Module::Delay => self.render_delay(cx, p).into_any_element(),
            Module::Mute => self.render_mute(cx, p).into_any_element(),
            Module::Listen => self.render_listen(cx, p).into_any_element(),
            Module::Power => self.render_power(wide, cx, p).into_any_element(),
        }
    }

    /// What a module shows for the mic, and for the headphones on their page.
    /// One rolls out at the top as the other comes in from below.
    fn render_turning(
        &mut self,
        module: Module,
        high: f32,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> AnyElement {
        let turn = self.footer.turn.at.clamp(0.0, 1.0);
        let mut stack = div().relative().w_full().h(px(high)).overflow_hidden();
        for (phones, away) in [(false, -turn), (true, 1.0 - turn)] {
            let shown = 1.0 - away.abs();
            if shown < 0.01 {
                continue;
            }
            let element = match (module, phones) {
                (Module::Levels, false) => self.render_levels(p),
                (Module::Levels, true) => self.render_footer_volume(cx, p).into_any_element(),
                (_, false) => self.render_microphone(cx, p).w_full().into_any_element(),
                (_, true) => self.render_footer_phones(cx, p).into_any_element(),
            };
            stack = stack.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(away * high * 0.7))
                    .w_full()
                    .h(px(high))
                    .flex()
                    .items_center()
                    .opacity(shown)
                    .child(element),
            );
        }
        stack.into_any_element()
    }

    /// How far behind the sound is that other apps get.
    fn render_delay(&mut self, cx: &mut Context<Self>, p: Palette) -> gpui::Stateful<gpui::Div> {
        let running = self.is_running() && self.meters.latency_ms > 0.0;
        let delay = if running {
            format!("{:.0} ms", self.meters.latency_ms)
        } else {
            "—".into()
        };
        let ink = if running {
            p.text_primary
        } else {
            p.text_tertiary
        };
        quiet("delay", p)
            .h(px(pick(44.0, 38.0)))
            .w_full()
            .relative()
            .px_2()
            .flex_col()
            .items_start()
            .justify_center()
            .child(self.track("delay"))
            .child(
                text(delay, 14.0, ink)
                    .line_height(px(18.0))
                    .whitespace_nowrap()
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(text("Delay", 11.0, p.text_secondary).line_height(px(15.0)))
            // What it is made of shows over it while audio runs.
            .when(!running, |el| {
                let tip = "How long your mic takes to reach other apps";
                el.tooltip(move |_, cx| cx.new(|_| Tip(tip.into(), p)).into())
            })
            .on_hover(cx.listener(|this, over: &bool, _, cx| this.hover_delay(*over, cx)))
            .on_click(cx.listener(|this, _, window, cx| {
                this.run(Action::Settings(SettingsTab::Audio), window, cx);
            }))
    }

    fn render_levels(&self, p: Palette) -> AnyElement {
        let running = self.is_running();
        let style = self.level_style();
        let sides = [
            ("In", self.in_meter, &self.in_trace),
            ("Out", self.out_meter, &self.out_trace),
        ];
        let draw = |meter: Meter, trace: &Trace| match style {
            LevelStyle::Bars => render_studio_meter(meter.level, meter.hold, p).into_any_element(),
            LevelStyle::Waves => render_wave(trace, p).into_any_element(),
            LevelStyle::Classic => render_classic(trace, p).into_any_element(),
        };
        let all = div().w_full().flex();
        match (style, self.compact) {
            (LevelStyle::Bars, false) => {
                all.flex_col()
                    .gap(px(8.0))
                    .children(sides.map(|(label, meter, trace)| {
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(text(label, 11.5, p.text_secondary).w(px(22.0)).flex_none())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(16.0))
                                    .child(draw(meter, trace)),
                            )
                            .child(
                                text(level_text(meter.db(), running), 11.5, p.text_secondary)
                                    .w(px(44.0))
                                    .flex_none()
                                    .text_right(),
                            )
                    }))
            }
            // Lines rather than bars: input over output.
            (LevelStyle::Bars, true) => all.flex_col().gap(px(3.0)).children(
                sides.map(|(_, meter, trace)| div().h(px(5.0)).w_full().child(draw(meter, trace))),
            ),
            // Side by side, for these need height more than length.
            (_, compact) => all
                .gap(px(if compact { 12.0 } else { 16.0 }))
                .children(sides.map(|(label, meter, trace)| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_none()
                                .when(!compact, |el| el.w(px(40.0)))
                                .child(
                                    text(label, 11.5, p.text_primary)
                                        .line_height(px(15.0))
                                        .font_weight(FontWeight::SEMIBOLD),
                                )
                                .when(!compact, |el| {
                                    el.child(
                                        text(
                                            level_text(meter.db(), running),
                                            10.5,
                                            p.text_secondary,
                                        )
                                        .line_height(px(14.0)),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h(px(if compact { 20.0 } else { pick(40.0, 34.0) }))
                                .child(draw(meter, trace)),
                        )
                })),
        }
        .into_any_element()
    }

    /// The key of what plays. A click picks what it listens to.
    fn render_footer_key(
        &mut self,
        wide: f32,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> gpui::Stateful<gpui::Div> {
        let (name, _) = self.key_source_name();
        let camelot = self.prefs.text("KeyNotation") == Some("Camelot");
        let narrow = wide < 80.0;
        let found = self.key_detector.key();
        let key = match found {
            Some(key) if camelot => key.camelot(),
            Some(key) if narrow => key.short(),
            Some(key) => key.to_string(),
            None if self.key_detector.hears_sound() => "…".into(),
            None => "—".into(),
        };
        let open = self.menu.as_ref().is_some_and(|m| m.anchor == "key-source");
        let ink = if found.is_some() {
            p.text_primary
        } else {
            p.text_tertiary
        };
        quiet("key-source", p)
            .relative()
            .h(px(pick(44.0, 38.0)))
            .w_full()
            .px_2()
            .flex_col()
            .items_start()
            .justify_center()
            .when(open, |el| el.bg(p.quiet_hover_bg))
            .child(self.track("key-source"))
            .child(
                text(key, 14.0, ink)
                    .line_height(px(18.0))
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(
                div()
                    .max_w_full()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .child(
                        text(
                            if narrow { "Key".into() } else { name },
                            11.0,
                            p.text_secondary,
                        )
                        .line_height(px(15.0))
                        .min_w_0()
                        .truncate(),
                    )
                    .child(icon("icons/chevron-down.svg", px(9.0), p.text_tertiary)),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_menu(MenuKind::KeySource, "key-source", window);
                cx.notify();
            }))
    }

    /// A switch that is only its icon, which takes on `lit` while it is on.
    pub fn render_toggle(
        &mut self,
        key: &'static str,
        glyph: &'static str,
        on: bool,
        lit: Hsla,
        p: Palette,
    ) -> gpui::Stateful<gpui::Div> {
        let share = self.glide(key, f32::from(u8::from(on)));
        quiet(key, p)
            .size(px(pick(44.0, 38.0)))
            .flex_none()
            .rounded(px(12.0))
            .child(icon(glyph, px(18.0), blend(p.text_primary, lit, share)))
    }

    fn render_mute(&mut self, cx: &mut Context<Self>, p: Palette) -> gpui::Stateful<gpui::Div> {
        let muted = self.audio.settings.muted;
        let glyph = if muted {
            "icons/mic-off.svg"
        } else {
            "icons/mic.svg"
        };
        self.render_toggle("mute", glyph, muted, p.warm, p)
            .on_click(cx.listener(|this, _, _, cx| {
                this.set_muted(!this.audio.settings.muted);
                cx.notify();
            }))
    }

    fn render_listen(&mut self, cx: &mut Context<Self>, p: Palette) -> gpui::Stateful<gpui::Div> {
        let on = self.audio.settings.monitor_enabled;
        self.render_toggle("listen", "icons/headphones.svg", on, p.monitor, p)
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_monitor();
                cx.notify();
            }))
    }

    fn render_power(
        &mut self,
        wide: f32,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> gpui::Stateful<gpui::Div> {
        let running = self.is_running();
        let status = if running { "On" } else { "Start" };
        let lit = self.glide("power", f32::from(u8::from(running)));
        let ink = if running { p.on_accent } else { p.text_primary };
        div()
            .id("power")
            .relative()
            .overflow_hidden()
            .h(px(pick(44.0, 38.0)))
            .w_full()
            .rounded(px(12.0))
            .bg(p.button_bg)
            .cursor_pointer()
            .hover(move |s| s.bg(p.button_hover_bg))
            // The colour comes in over the resting button.
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(12.0))
                    .bg(p.accent.opacity(lit)),
            )
            .child(
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(icon("icons/power.svg", px(17.0), ink))
                    .when(wide >= 78.0, |el| {
                        el.child(text(status, 13.0, ink).font_weight(FontWeight::SEMIBOLD))
                    }),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_audio();
                cx.notify();
            }))
    }

    /// Which headphones yap plays to: the ones with effects on them while
    /// those are on, else where the user hears themselves.
    fn render_headphones_picker(
        &mut self,
        wide: f32,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> gpui::Stateful<gpui::Div> {
        let settings = &self.audio.settings;
        let effects = settings.headphones.enabled;
        let id = if effects {
            settings.headphones.output_device_id.as_deref()
        } else {
            settings.monitor_device_id.as_deref()
        };
        let name = self.device_name("render", id);
        let (label, device) = cables::split_name(&name);
        let detail = if device.is_empty() {
            "Headphones"
        } else {
            device
        };
        let (label, detail) = (label.to_owned(), detail.to_owned());
        let named = wide >= 110.0;
        quiet("phones", p)
            .relative()
            .h(px(pick(48.0, 40.0)))
            .w_full()
            .rounded(px(12.0))
            .gap_3()
            .when(named, |el| el.px_3())
            .child(icon("icons/headphones.svg", px(17.0), p.text_primary))
            .when(named, |el| {
                el.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            text(label, 13.0, p.text_primary)
                                .line_height(px(17.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate(),
                        )
                        .child(
                            text(detail, 11.5, p.text_secondary)
                                .line_height(px(15.0))
                                .truncate(),
                        ),
                )
                .child(icon("icons/chevron-down.svg", px(12.0), p.text_secondary))
            })
            .when(!named, |el| {
                el.tooltip(move |_, cx| cx.new(|_| Tip("Your headphones".into(), p)).into())
            })
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_devices(Part::Headphones, window);
                cx.notify();
            }))
    }

    /// The microphone, and under it the virtual one other apps pick.
    fn render_microphone(
        &mut self,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> gpui::Stateful<gpui::Div> {
        let name = self.device_name("capture", self.audio.settings.capture_device_id.as_deref());
        let (label, _) = cables::split_name(&name);
        let label = label.to_owned();
        let cable = self.cable_in_use();
        let (target, ink) = match &cable {
            Some(cable) => (cable.name.clone(), p.text_secondary),
            None => ("Choose a virtual mic".into(), p.amber),
        };
        div()
            .id(id("input"))
            .relative()
            .h(px(pick(48.0, 40.0)))
            .px_3()
            .rounded(px(12.0))
            // Part of the bar until it is touched.
            .hover(move |s| s.bg(p.quiet_hover_bg))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap_3()
            .child(icon("icons/mic.svg", px(17.0), p.text_primary))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        text(label, 13.0, p.text_primary)
                            .line_height(px(17.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate(),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(icon("icons/cable.svg", px(11.0), ink))
                            .child(
                                text(target, 11.5, ink)
                                    .line_height(px(15.0))
                                    .min_w_0()
                                    .truncate(),
                            ),
                    ),
            )
            .child(icon("icons/chevron-down.svg", px(12.0), p.text_secondary))
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_devices(Part::Mic, window);
                cx.notify();
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Module::*;

    fn usual() -> Zones {
        zoned(None, &[])
    }

    #[test]
    fn modules_keep_their_places_and_new_ones_find_one() {
        let normal: Zones = [
            vec![Mic, Headphones],
            vec![Key, Levels],
            vec![Delay, Mute, Listen, Power],
        ];
        assert_eq!(usual(), normal);
        // An order from 1.8.0, which had no delay.
        let order = ["Mic", "Levels", "Key", "Power", "Mute", "Listen"].map(str::to_owned);
        assert_eq!(
            zoned(None, &order),
            [
                vec![Mic, Headphones],
                vec![Levels, Key],
                vec![Delay, Power, Mute, Listen]
            ]
        );
        // From a file with something else in it, one twice, and some missing.
        let saved = json!([["Power", "Clock"], ["Power", "Mic"], ["Mute"]]);
        let zones = zoned(Some(&saved), &order);
        assert_eq!(zones[0], [Power]);
        assert_eq!(zones[1], [Mic, Headphones, Key, Levels]);
        assert_eq!(zones[2], [Delay, Mute, Listen]);
        assert_eq!(zoned(Some(&json!([[], [], []])), &[]), normal);
    }

    #[test]
    fn the_bar_fits_any_window() {
        for width in (306..2000).step_by(37) {
            let width = width as f32;
            let mut zones = usual();
            if width < 736.0 {
                // These have their own line then.
                zones[1].retain(|m| *m != Levels);
                zones[2].retain(|m| *m != Delay);
            }
            if width + 2.0 * SIDE < TIGHT {
                zones[0].retain(|m| *m != Headphones);
            }
            let mut places = arrange(&zones, width);
            places.sort_by(|a, b| a.1.total_cmp(&b.1));
            assert!(places[0].1 >= 0.0);
            let last = places[places.len() - 1];
            assert!((last.1 + last.2 - width).abs() < 0.1, "{width}: {places:?}");
            for pair in places.windows(2) {
                let gap = pair[1].1 - pair[0].1 - pair[0].2;
                assert!(gap >= GAP - 0.1, "{width}: {places:?}");
            }
        }
        // With room to spare, the middle is in the middle.
        let places = arrange(&usual(), 1900.0);
        let (key, levels) = (places[2], places[3]);
        assert!(((key.1 + levels.1 + levels.2) / 2.0 - 950.0).abs() < 1.0);
    }

    #[test]
    fn a_held_module_goes_where_it_is_held() {
        // Wide enough for a gap between the left ones and the middle.
        let (zones, width) = (usual(), 1700.0);
        let middle = |zones: &Zones, module: Module| {
            let places = arrange(zones, width);
            let (_, x, w) = places.iter().find(|(m, ..)| *m == module).unwrap();
            x + w / 2.0
        };
        for module in Module::ALL {
            // Where it stands, it stays.
            let stays = nearest(&zones, module, middle(&zones, module), width);
            assert_eq!(stays, zones, "{module:?}");
            assert_eq!(nearest(&zones, module, -80.0, width)[0][0], module);
            let right = &nearest(&zones, module, width + 100.0, width)[2];
            assert_eq!(right.last(), Some(&module));
        }
        // Over its neighbour it takes that place, and the neighbour moves.
        let mute = middle(&zones, Mute);
        let swapped = nearest(&zones, Listen, mute, width);
        assert_eq!(swapped[2], [Delay, Listen, Mute, Power]);
        // The same pointer keeps it there: nothing flickers.
        assert_eq!(nearest(&swapped, Listen, mute, width), swapped);
    }

    #[test]
    fn hidden_modules_keep_their_places() {
        let all = usual();
        let shown: Zones = [vec![Power, Mic], vec![Levels], vec![Mute]];
        assert_eq!(
            with_hidden(&all, &shown),
            [
                vec![Power, Mic, Headphones],
                vec![Key, Levels],
                vec![Delay, Mute, Listen]
            ]
        );
    }
}
