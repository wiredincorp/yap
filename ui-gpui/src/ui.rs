//! Building blocks shared by the pages. Nothing here has an outline: resting,
//! hovered and selected states differ by background alone.

use gpui::{
    AnyElement, Background, Context, Div, ElementId, FontWeight, Hsla, MouseButton, MouseDownEvent,
    ScrollEvent, ScrollHandle, SharedString, Stateful, canvas, div, linear_color_stop,
    linear_gradient, prelude::*,
};

use crate::app::{Drag, EditTarget, YapApp};
use crate::controls::{render_rotary_knob, render_slider, render_vertical_fader};
use crate::icons::icon;
use crate::menu::MenuKind;
use crate::scale::{dp, px};
use crate::theme::Palette;
use crate::values::ValueId;

pub fn text(content: impl Into<SharedString>, size: f32, color: Hsla) -> Div {
    div()
        .text_size(px(size))
        .text_color(color)
        .child(content.into())
}

pub fn title(content: impl Into<SharedString>, size: f32, p: Palette) -> Div {
    text(content, size, p.text_primary).font_weight(FontWeight::SEMIBOLD)
}

/// A button without a resting background.
pub fn quiet(id: impl Into<ElementId>, p: Palette) -> Stateful<Div> {
    hover_button(id, p.quiet_hover_bg)
}

/// A quiet button with its own color under the pointer. An element takes one
/// hover style, so it can't be changed afterwards.
pub fn hover_button(id: impl Into<ElementId>, hover: Hsla) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(34.0))
        .rounded(px(8.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
}

pub fn button(id: impl Into<ElementId>, p: Palette) -> Stateful<Div> {
    lit_button(id, false, p)
}

/// A button filled with the warm color while `lit`, such as one that mutes.
pub fn lit_button(id: impl Into<ElementId>, lit: bool, p: Palette) -> Stateful<Div> {
    if lit {
        filled_button(id, p.warm, p.warm, p.on_warm)
    } else {
        filled_button(id, p.button_bg, p.button_hover_bg, p.text_primary)
    }
}

/// A button in the accent color, for what a page leads to.
pub fn accent_button(id: impl Into<ElementId>, p: Palette) -> Stateful<Div> {
    filled_button(id, p.accent, p.accent.opacity(0.88), p.on_accent)
}

fn filled_button(id: impl Into<ElementId>, fill: Hsla, hover: Hsla, ink: Hsla) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(34.0))
        .px_3()
        .rounded(px(8.0))
        .bg(fill)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap_2()
        .cursor_pointer()
        .text_size(px(12.5))
        .text_color(ink)
        .hover(move |s| s.bg(hover))
}

pub fn icon_button(
    id: impl Into<ElementId>,
    glyph: &'static str,
    color: Hsla,
    p: Palette,
) -> Stateful<Div> {
    quiet(id, p)
        .w(px(34.0))
        .flex_none()
        .child(icon(glyph, px(15.0), color))
}

pub fn card(p: Palette) -> Div {
    div().rounded(px(14.0)).bg(p.card_bg)
}

/// A line of help under the pointer.
pub struct Tip(pub SharedString, pub Palette);

impl Render for Tip {
    fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.1;
        div()
            .px_3()
            .py_2()
            .rounded(px(9.0))
            .bg(p.dialog_bg)
            .shadow_lg()
            .child(text(self.0.clone(), 12.0, p.text_primary))
    }
}

pub fn id(name: impl Into<String>) -> ElementId {
    ElementId::Name(SharedString::from(name.into()))
}

/// How far from its edge a scrolling area fades.
const FADE: f32 = 30.0;

/// The colour behind an area, from `from` at the far end to `to` at the edge.
/// GPUI cannot mask what scrolls, so this covers it instead.
pub fn fade(behind: Hsla, top_down: bool, from: f32, to: f32) -> Background {
    let shade = |alpha: f32| behind.alpha(alpha);
    linear_gradient(
        if top_down { 180.0 } else { 0.0 },
        linear_color_stop(shade(from), 0.0),
        linear_color_stop(shade(to), 1.0),
    )
}

/// How much is scrolled away above and below, 0 to 1 over the first pixels.
fn hidden(handle: &ScrollHandle) -> (f32, f32) {
    let above = -dp(handle.offset().y);
    let below = dp(handle.max_offset().y) - above;
    (
        (above / FADE).clamp(0.0, 1.0),
        (below / FADE).clamp(0.0, 1.0),
    )
}

/// Fades to lay over a scrolling area, in a `relative` parent of its size.
/// `behind` is the colour the area lies on.
pub fn scroll_fades(handle: &ScrollHandle, behind: Hsla) -> Div {
    let (above, below) = hidden(handle);
    let edge = |height: f32| div().absolute().left_0().w_full().h(px(height));
    div()
        .absolute()
        .inset_0()
        .when(above > 0.0, |el| {
            el.child(edge(FADE).top_0().bg(fade(behind, false, 0.0, above)))
        })
        .when(below > 0.0, |el| {
            el.child(edge(FADE).bottom_0().bg(fade(behind, true, 0.0, below)))
        })
}

impl YapApp {
    /// A scrolling area that fills its parent and fades at its ends.
    /// `titled`: it ends at the title bar, which then shades with it.
    pub fn scrolling(
        &mut self,
        key: &'static str,
        titled: bool,
        p: Palette,
        build: impl FnOnce(Stateful<Div>) -> Stateful<Div>,
    ) -> Div {
        let handle = self.scrolls.entry(key).or_default().clone();
        if titled {
            self.under_title = hidden(&handle).0;
        }
        let area = div()
            .id(key)
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&handle);
        div()
            .relative()
            .size_full()
            .min_h_0()
            .child(build(area))
            .child(scroll_fades(&handle, p.window_bg))
    }

    /// Remembers where its parent is on screen, under `key`. The parent must
    /// be positioned (`relative`).
    pub fn track<K: Into<String>>(&self, key: K) -> impl IntoElement + use<K> {
        let (anchors, key) = (self.anchors.clone(), key.into());
        canvas(
            move |bounds, _, _| {
                anchors.borrow_mut().insert(key, bounds);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    pub fn switch(
        &mut self,
        key: &str,
        on: bool,
        cx: &mut Context<Self>,
        p: Palette,
        change: impl Fn(&mut Self, bool) + 'static,
    ) -> Stateful<Div> {
        let at = self.glide(&format!("switch {key}"), f32::from(u8::from(on)));
        div()
            .id(id(format!("switch {key}")))
            .relative()
            .flex_none()
            .w(px(38.0))
            .h(px(22.0))
            .rounded(px(11.0))
            .bg(if on { p.accent } else { p.rail })
            .cursor_pointer()
            // The row behind it may have a click of its own.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                change(this, !on);
                cx.notify();
            }))
            .child(
                div()
                    .absolute()
                    .top(px(3.0))
                    .left(px(3.0 + at * 16.0))
                    .size(px(16.0))
                    .rounded(px(8.0))
                    .bg(if on { p.on_accent } else { p.text_secondary }),
            )
    }

    /// A row of choices, one of them active; the pill slides between them.
    pub fn choices<T: AsRef<str>>(
        &mut self,
        key: &str,
        labels: &[T],
        active: Option<usize>,
        cx: &mut Context<Self>,
        p: Palette,
        choose: impl Fn(&mut Self, usize) + Clone + 'static,
    ) -> Div {
        let mut row = div()
            .p(px(3.0))
            .rounded(px(10.0))
            .bg(p.track_bg)
            .flex()
            .flex_wrap()
            .gap(px(2.0));
        for (index, label) in labels.iter().enumerate() {
            let on = active == Some(index);
            let choose = choose.clone();
            row = row.child(
                div()
                    .id(id(format!("{key} {index}")))
                    .px_3()
                    .h(px(28.0))
                    .rounded(px(8.0))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .map(|el| {
                        if on {
                            el.bg(p.accent)
                                .text_color(p.on_accent)
                                .font_weight(FontWeight::SEMIBOLD)
                        } else {
                            el.text_color(p.text_secondary)
                                .hover(move |s| s.bg(p.quiet_hover_bg))
                        }
                    })
                    .child(SharedString::from(label.as_ref().to_owned()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        choose(this, index);
                        cx.notify();
                    })),
            );
        }
        div().flex().child(row)
    }

    /// A button that opens `kind` right under itself.
    pub fn picker(
        &self,
        key: &'static str,
        kind: MenuKind,
        glyph: Option<&'static str>,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Stateful<Div> {
        let open = self.menu.as_ref().is_some_and(|menu| menu.anchor == key);
        button(key, p)
            .relative()
            .justify_between()
            .min_w_0()
            .when(open, |el| el.bg(p.button_hover_bg))
            .child(self.track(key))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .children(glyph.map(|glyph| icon(glyph, px(14.0), p.text_secondary)))
                    .child(div().min_w_0().truncate().child(label.into())),
            )
            .child(icon("icons/chevron-down.svg", px(12.0), p.text_secondary))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_menu(kind.clone(), key, window);
                cx.notify();
            }))
    }

    /// What is being typed for `target`, as a line with a caret.
    pub fn typing(&self, target: &EditTarget) -> Option<(String, bool)> {
        let edit = self.edit.as_ref().filter(|edit| edit.target == *target)?;
        Some((edit.text.clone(), edit.selected))
    }

    pub fn typed_line(line: (String, bool), size: f32, p: Palette) -> Div {
        let (content, selected) = line;
        div()
            .flex()
            .items_center()
            .min_w_0()
            .text_size(px(size))
            .text_color(p.text_primary)
            .child(
                div()
                    .rounded(px(3.0))
                    .when(selected, |el| el.bg(p.accent.opacity(0.35)))
                    .child(SharedString::from(content)),
            )
            .child(div().ml(px(1.0)).w(px(1.5)).h(px(size * 1.2)).bg(p.accent))
    }

    /// The value as a chip; click it to type another.
    pub fn value_chip(
        &self,
        value: &ValueId,
        size: f32,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Stateful<Div> {
        let typing = self.typing(&EditTarget::Value(value.clone()));
        let edit = value.clone();
        div()
            .id(id(format!("chip {value:?}")))
            .px_2()
            .py(px(2.0))
            .rounded(px(6.0))
            .flex_none()
            .cursor_text()
            .hover(move |s| s.bg(p.button_hover_bg))
            .map(|el| match typing {
                Some(line) => el
                    .bg(p.button_hover_bg)
                    .child(Self::typed_line(line, size, p)),
                None => el.child(title(self.value_text(value), size, p)),
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, Self::resetting(value, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                crate::theme::take_keyboard(window);
                this.edit_value(edit.clone());
                cx.notify();
            }))
    }

    pub fn reset_value(&mut self, value: &ValueId) {
        self.edit = None;
        self.drag = None;
        let default = self.spec(value).default;
        self.set_value(value, default);
    }

    #[allow(clippy::type_complexity)]
    /// What a right-click does on anything that sets `value`.
    pub fn resetting(
        value: &ValueId,
        cx: &mut Context<Self>,
    ) -> Box<dyn Fn(&MouseDownEvent, &mut gpui::Window, &mut gpui::App)> {
        let value = value.clone();
        Box::new(cx.listener(move |this, _: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.reset_value(&value);
            cx.notify();
        }))
    }

    fn on_value_wheel(&mut self, value: &ValueId, event: &ScrollEvent) {
        let lines = dp(event.delta.pixel_delta(px(1.0)).y);
        let lines = if event.delta.precise() {
            lines / 40.0
        } else {
            lines / 3.0
        };
        let spec = self.spec(value);
        let step = if event.modifiers.shift { 0.004 } else { 0.02 };
        let next = spec.value(spec.norm(self.value(value)) + lines.clamp(-4.0, 4.0) * step);
        self.set_value(value, next);
    }

    /// A knob: drag up and down (Shift for finer steps), scroll, right-click
    /// (or double-click) to reset, click its number to type. A large one shows the number inside.
    pub fn knob(
        &self,
        value: ValueId,
        label: &'static str,
        size: f32,
        color: Hsla,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> AnyElement {
        let spec = self.spec(&value);
        let norm = spec.norm(self.value(&value));
        let large = size >= 130.0;
        let (pressed, wheel) = (value.clone(), value.clone());
        let dial = div()
            .id(id(format!("knob {value:?}")))
            .relative()
            .size(px(size))
            .cursor_ns_resize()
            .child(render_rotary_knob(norm, spec.rest(), color, p))
            .on_mouse_down(MouseButton::Right, Self::resetting(&value, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    crate::theme::take_keyboard(window);
                    cx.stop_propagation();
                    this.edit = None;
                    if event.click_count >= 2 {
                        this.reset_value(&pressed);
                    } else {
                        this.drag = Some(Drag::Knob {
                            norm: this.spec(&pressed).norm(this.value(&pressed)),
                            id: pressed.clone(),
                            y: dp(event.position.y),
                            moved: false,
                            center: large,
                        });
                    }
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                this.on_value_wheel(&wheel, event);
                cx.notify();
            }));
        if large {
            let typing = self.typing(&EditTarget::Value(value.clone()));
            let number = size * 0.125;
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .child(
                    dial.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(match typing {
                                Some(line) => Self::typed_line(line, number, p),
                                None => title(self.value_text(&value), number, p),
                            }),
                    ),
                )
                .child(text(label, 14.0, p.text_secondary))
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .min_w(px(82.0))
                .child(text(label, 12.0, p.text_secondary))
                .child(dial)
                .child(self.value_chip(&value, 12.5, cx, p))
                .into_any_element()
        }
    }

    pub fn slider(&self, value: ValueId, cx: &mut Context<Self>, p: Palette) -> Stateful<Div> {
        let spec = self.spec(&value);
        let norm = spec.norm(self.value(&value));
        let key = format!("slider {value:?}");
        self.sliding(value, key.clone(), false, cx)
            .h(px(24.0))
            .child(render_slider(norm, spec.rest(), p.accent, p))
            .child(self.track(key))
    }

    /// A mixer fader with the live level inside its rail.
    pub fn fader(
        &self,
        value: ValueId,
        signal: f32,
        color: Hsla,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Stateful<Div> {
        let spec = self.spec(&value);
        let norm = spec.norm(self.value(&value));
        let key = format!("fader {value:?}");
        let (anchors, at) = (self.anchors.clone(), key.clone());
        self.sliding(value, key, true, cx)
            .w(px(44.0))
            .child(render_vertical_fader(
                norm,
                spec.rest(),
                signal * norm,
                color,
                p,
                move |bounds| {
                    anchors.borrow_mut().insert(at.clone(), bounds);
                },
            ))
    }

    fn sliding(
        &self,
        value: ValueId,
        key: String,
        vertical: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let wheel = value.clone();
        div()
            .id(id(key.clone()))
            .relative()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Right, Self::resetting(&value, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.edit = None;
                    if event.click_count >= 2 {
                        this.reset_value(&value);
                    } else {
                        this.slide_to(&value, &key, vertical, event.position);
                        this.drag = Some(Drag::Slider {
                            id: value.clone(),
                            anchor: key.clone(),
                            vertical,
                        });
                    }
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                this.on_value_wheel(&wheel, event);
                cx.notify();
            }))
    }
}
