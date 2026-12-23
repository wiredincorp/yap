//! The bar under every page. It is made of modules: the microphone and where
//! other apps hear it, the key of what plays, the levels, and what is used
//! most: mute, listening to yourself, and audio on or off. A right-click picks
//! which ones it has and how it shows the levels; they are arranged by hand.

use gpui::{
    AnyElement, Bounds, Context, FontWeight, Hsla, MouseButton, MouseDownEvent, Pixels, Point, div,
    prelude::*, size,
};
use serde_json::json;

use crate::app::{Drag, YapApp};
use crate::cables;
use crate::controls::{Meter, render_studio_meter};
use crate::icons::icon;
use crate::levels::{LevelStyle, Trace, render_classic, render_wave};
use crate::menu::MenuKind;
use crate::scale::{dp, pick, px};
use crate::theme::Palette;
use crate::ui::{accent_button, hover_button, id, quiet, text};

const ORDER: &str = "FooterOrder";
const HIDDEN: &str = "FooterHidden";
const LEVELS: &str = "FooterLevels";
/// Under a window this wide, the power button is its icon and the key is short.
const NARROW: f32 = 460.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Module {
    Mic,
    Key,
    Levels,
    Mute,
    Listen,
    Power,
}

impl Module {
    pub const ALL: [Self; 6] = [
        Self::Mic,
        Self::Key,
        Self::Levels,
        Self::Mute,
        Self::Listen,
        Self::Power,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mic => "Microphone",
            Self::Key => "Key",
            Self::Levels => "Levels",
            Self::Mute => "Mute",
            Self::Listen => "Hear yourself",
            Self::Power => "Audio on and off",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Mic => "icons/mic.svg",
            Self::Key => "icons/pitch.svg",
            Self::Levels => "icons/wave.svg",
            Self::Mute => "icons/mic-off.svg",
            Self::Listen => "icons/headphones.svg",
            Self::Power => "icons/power.svg",
        }
    }

    /// Its name in the settings file.
    fn name(self) -> &'static str {
        match self {
            Self::Mic => "Mic",
            Self::Key => "Key",
            Self::Levels => "Levels",
            Self::Mute => "Mute",
            Self::Listen => "Listen",
            Self::Power => "Power",
        }
    }

    fn anchor(self) -> String {
        format!("footer {}", self.name())
    }

    /// Modules of one kind stand close together.
    fn kind(self) -> u8 {
        match self {
            Self::Mic => 0,
            Self::Key | Self::Levels => 1,
            Self::Mute | Self::Listen | Self::Power => 2,
        }
    }
}

/// The modules named in `saved`, and those it does not know behind the one
/// they normally follow.
fn ordered(saved: &[String]) -> Vec<Module> {
    let mut order: Vec<Module> = Vec::new();
    for name in saved {
        if let Some(module) = Module::ALL.into_iter().find(|m| m.name() == name)
            && !order.contains(&module)
        {
            order.push(module);
        }
    }
    for (index, module) in Module::ALL.into_iter().enumerate() {
        if !order.contains(&module) {
            let at = index
                .checked_sub(1)
                .and_then(|before| order.iter().position(|m| *m == Module::ALL[before]))
                .map_or(0, |at| at + 1);
            order.insert(at, module);
        }
    }
    order
}

/// Whether a module held at `pointer` has passed its neighbour far enough to
/// trade places with it. Places are left and right edges. Measured so that it
/// doesn't jump back right after, whichever of the two is wider.
fn trades(pointer: f32, held: (f32, f32), other: (f32, f32)) -> bool {
    let width = held.1 - held.0;
    let middle = (other.0 + other.1) / 2.0;
    if other.0 > held.0 {
        pointer > middle.max(other.1 - width)
    } else {
        pointer < middle.min(other.0 + width)
    }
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
        !self
            .saved_modules(HIDDEN)
            .iter()
            .any(|name| name == module.name())
    }

    fn shown_modules(&self) -> Vec<Module> {
        let hidden = self.saved_modules(HIDDEN);
        let mut order = ordered(&self.saved_modules(ORDER));
        order.retain(|module| !hidden.iter().any(|name| name == module.name()));
        order
    }

    /// Shows a module or takes it away. One always stays, to right-click on.
    pub fn toggle_module(&mut self, module: Module) {
        let mut hidden = self.saved_modules(HIDDEN);
        if let Some(at) = hidden.iter().position(|name| name == module.name()) {
            hidden.remove(at);
        } else if self.shown_modules().len() > 1 {
            hidden.push(module.name().to_owned());
        }
        self.prefs.set(HIDDEN, json!(hidden));
    }

    pub fn reset_footer(&mut self) {
        for key in [ORDER, HIDDEN, LEVELS] {
            self.prefs.set(key, json!(null));
        }
    }

    pub fn level_style(&self) -> LevelStyle {
        LevelStyle::from_label(self.prefs.text(LEVELS))
    }

    pub fn set_level_style(&mut self, style: LevelStyle) {
        self.prefs.set(LEVELS, json!(style.label()));
    }

    /// Follows the pointer with a held module: it trades places with the ones
    /// it passes.
    fn drag_module(&mut self, module: Module, position: Point<Pixels>) {
        let place = |module: Module| {
            let anchors = self.anchors.borrow();
            let bounds = anchors.get(&module.anchor())?;
            Some((dp(bounds.left()), dp(bounds.right())))
        };
        // In a narrow window the levels are a line of their own.
        let row: Vec<Module> = self
            .shown_modules()
            .into_iter()
            .filter(|m| !self.compact || *m != Module::Levels)
            .collect();
        let (Some(at), Some(held)) = (row.iter().position(|m| *m == module), place(module)) else {
            return;
        };
        let pointer = dp(position.x);
        let to = if pointer > held.1 {
            row.get(at + 1)
        } else if pointer < held.0 {
            at.checked_sub(1).map(|before| &row[before])
        } else {
            None
        };
        let Some(other) = to
            .copied()
            .filter(|other| place(*other).is_some_and(|other| trades(pointer, held, other)))
        else {
            return;
        };
        // Hidden ones between the two keep their place.
        let mut order = ordered(&self.saved_modules(ORDER));
        let index = |of: Module, order: &[Module]| order.iter().position(|m| *m == of);
        if let (Some(from), Some(to)) = (index(module, &order), index(other, &order)) {
            order.remove(from);
            order.insert(to, module);
        }
        let names: Vec<&str> = order.iter().map(|m| m.name()).collect();
        self.prefs.set(ORDER, json!(names));
    }

    pub fn render_footer(
        &mut self,
        cx: &mut Context<Self>,
        p: Palette,
        width: f32,
    ) -> impl IntoElement + use<> {
        if let Some(Drag::Module(module, at)) = self.drag {
            self.drag_module(module, at);
        }
        let compact = self.compact;
        let modules = self.shown_modules();
        let levels = (compact && modules.contains(&Module::Levels))
            .then(|| self.render_module(Module::Levels, width, cx, p));
        let mut groups: Vec<(u8, gpui::Div)> = Vec::new();
        for module in modules {
            if compact && module == Module::Levels {
                continue;
            }
            let element = self.render_module(module, width, cx, p);
            let kind = module.kind();
            if groups.last().is_none_or(|(last, _)| *last != kind) {
                let group = div().flex().items_center().min_w_0().gap(px(if kind == 2 {
                    4.0
                } else {
                    16.0
                }));
                let group = match kind {
                    0 if compact => group.flex_1(),
                    1 if !compact => group.flex_1().max_w(px(560.0)),
                    _ => group.flex_none(),
                };
                groups.push((kind, group));
            }
            let (kind, group) = groups.pop().expect("just added");
            groups.push((kind, group.child(element)));
        }
        let arranging = self.arranging;
        let row = div()
            .w_full()
            .min_h(px(pick(48.0, 40.0)))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(if compact { 8.0 } else { 20.0 }))
            .children(groups.into_iter().map(|(_, group)| group))
            .when(arranging, |el| {
                el.child(
                    accent_button("footer-done", p)
                        .child("Done")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.arranging = false;
                            cx.notify();
                        })),
                )
            });
        div()
            .id("footer")
            .flex_none()
            .w_full()
            .bg(p.footer_bg)
            .px_3()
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
            .children(levels)
            .child(row)
    }

    /// A module where it stands and, while they are arranged, something to
    /// take it by.
    fn render_module(
        &mut self,
        module: Module,
        width: f32,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> AnyElement {
        let compact = self.compact;
        let element = match module {
            Module::Mic => self.render_microphone(cx, p).into_any_element(),
            Module::Key => self.render_footer_key(width, cx, p).into_any_element(),
            Module::Levels => self.render_levels(p),
            Module::Mute => self.render_mute(cx, p).into_any_element(),
            Module::Listen => self.render_listen(cx, p).into_any_element(),
            Module::Power => self.render_power(width, cx, p).into_any_element(),
        };
        let held = matches!(self.drag, Some(Drag::Module(held, _)) if held == module);
        let moves = !(compact && module == Module::Levels);
        div()
            .relative()
            .map(|el| match module {
                Module::Mic if compact => el.flex_1().min_w_0(),
                Module::Mic => el.w(px(300.0)).flex_none(),
                Module::Levels if compact => el.w_full(),
                Module::Levels => el.flex_1().min_w_0().max_w(px(440.0)),
                _ => el.flex_none(),
            })
            .child(self.track(module.anchor()))
            .child(element)
            .when(self.arranging && moves, |el| {
                el.child(
                    div()
                        .id(id(format!("take {}", module.name())))
                        .absolute()
                        .inset(px(-3.0))
                        .rounded(px(13.0))
                        .bg(p.accent.opacity(if held { 0.42 } else { 0.18 }))
                        .occlude()
                        .cursor_grab()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                this.drag = Some(Drag::Module(module, event.position));
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        ),
                )
            })
            .into_any_element()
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
        width: f32,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> gpui::Stateful<gpui::Div> {
        let (name, _) = self.key_source_name();
        let camelot = self.prefs.text("KeyNotation") == Some("Camelot");
        let narrow = width < NARROW;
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
            .w(px(if narrow { 52.0 } else { 96.0 }))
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

    fn render_toggle(
        key: &'static str,
        glyph: &'static str,
        on: Option<(Hsla, Hsla)>,
        p: Palette,
    ) -> gpui::Stateful<gpui::Div> {
        let (fill, ink) = on.unwrap_or((gpui::transparent_black(), p.text_primary));
        let hover = on.map_or(p.quiet_hover_bg, |_| fill.opacity(0.85));
        hover_button(key, hover)
            .size(px(pick(44.0, 38.0)))
            .flex_none()
            .rounded(px(12.0))
            .bg(fill)
            .child(icon(glyph, px(18.0), ink))
    }

    fn render_mute(&mut self, cx: &mut Context<Self>, p: Palette) -> gpui::Stateful<gpui::Div> {
        let muted = self.audio.settings.muted;
        let glyph = if muted {
            "icons/mic-off.svg"
        } else {
            "icons/mic.svg"
        };
        Self::render_toggle("mute", glyph, muted.then_some((p.warm, p.on_warm)), p).on_click(
            cx.listener(|this, _, _, cx| {
                this.set_muted(!this.audio.settings.muted);
                cx.notify();
            }),
        )
    }

    fn render_listen(&mut self, cx: &mut Context<Self>, p: Palette) -> gpui::Stateful<gpui::Div> {
        let on = self.audio.settings.monitor_enabled;
        let lit = on.then_some((p.monitor, p.on_accent));
        Self::render_toggle("listen", "icons/headphones.svg", lit, p).on_click(cx.listener(
            |this, _, _, cx| {
                this.toggle_monitor();
                cx.notify();
            },
        ))
    }

    fn render_power(
        &mut self,
        width: f32,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> gpui::Stateful<gpui::Div> {
        let running = self.is_running();
        let status = match (running, self.audio.settings.muted) {
            (false, _) => "Start".to_owned(),
            (_, true) => "Muted".to_owned(),
            _ => format!("{:.0} ms", self.meters.latency_ms),
        };
        let lit = self.glide("power", f32::from(u8::from(running)));
        let ink = if running { p.on_accent } else { p.text_primary };
        div()
            .id("power")
            .relative()
            .overflow_hidden()
            .h(px(pick(44.0, 38.0)))
            .w(px(if width < NARROW {
                pick(44.0, 38.0)
            } else {
                pick(104.0, 92.0)
            }))
            .flex_none()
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
                    .when(width >= NARROW, |el| {
                        el.child(text(status, 13.0, ink).font_weight(FontWeight::SEMIBOLD))
                    }),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_audio();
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
        let open = self.menu.as_ref().is_some_and(|m| m.anchor == "input");
        div()
            .id(id("input"))
            .relative()
            .h(px(pick(48.0, 40.0)))
            .px_3()
            .rounded(px(12.0))
            .bg(if open { p.button_hover_bg } else { p.button_bg })
            .hover(move |s| s.bg(p.button_hover_bg))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap_3()
            .child(self.track("input"))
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
                this.open_menu(MenuKind::Input, "input", window);
                cx.notify();
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(modules: &[Module]) -> Vec<String> {
        modules.iter().map(|m| m.name().to_owned()).collect()
    }

    #[test]
    fn modules_keep_their_order_and_new_ones_find_a_place() {
        assert_eq!(ordered(&[]), Module::ALL);
        let mine = [
            Module::Power,
            Module::Levels,
            Module::Mic,
            Module::Key,
            Module::Mute,
            Module::Listen,
        ];
        assert_eq!(ordered(&names(&mine)), mine);
        // From a file without the key, with something else in it, twice.
        let saved = ["Power", "Mic", "Clock", "Mic", "Levels"].map(str::to_owned);
        assert_eq!(
            ordered(&saved),
            [
                Module::Power,
                Module::Mic,
                Module::Key,
                Module::Levels,
                Module::Mute,
                Module::Listen,
            ]
        );
    }

    #[test]
    fn a_held_module_trades_places_once() {
        // A narrow one over a wide one: only near the far end, where it lands.
        let (held, wide) = ((0.0, 44.0), (48.0, 348.0));
        assert!(!trades(200.0, held, wide));
        assert!(trades(310.0, held, wide));
        // They have traded; the same pointer doesn't trade them back.
        assert!(!trades(310.0, (304.0, 348.0), (0.0, 300.0)));
        assert!(trades(30.0, (304.0, 348.0), (0.0, 300.0)));
        // A wide one over a narrow one.
        assert!(trades(330.0, (0.0, 300.0), (304.0, 348.0)));
        assert!(!trades(330.0, (48.0, 348.0), (0.0, 44.0)));
    }
}
