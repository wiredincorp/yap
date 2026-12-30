//! The list of a chain's effects. Rows are dragged up and down to reorder and
//! sideways to remove. The wheel over a row's icon sets how much of the effect
//! is heard, shown by the ring around it; over the rest of a row it does the
//! same while the whole list is in view, and scrolls once it is not. Everything
//! that moves is a spring, so a change halfway through a movement carries on
//! from there.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Bounds, Context, FontWeight, MouseButton, MouseDownEvent, Pixels, Point,
    ScrollEvent, ScrollHandle, div, prelude::*,
};

use crate::app::{ChainTarget, Drag, YapApp};
use crate::chain_types::{EffectConfig, EffectKind};
use crate::controls::render_mix_ring;
use crate::effects::{effect_icon, effect_name, effect_summary};
use crate::icons::icon;
use crate::menu::MenuKind;
use crate::scale::{dense, dp, pick, px};
use crate::theme::Palette;
use crate::ui::{icon_button, id, quiet, text};
use crate::values::{Param, ValueId};

/// How far the pointer moves before a press becomes a drag.
const SLOP: f32 = 5.0;
/// Part of the row's width it must be pulled, or the speed it must be flicked
/// at (pixels a second), to be removed.
const PULL: f32 = 0.36;
const FLICK: f32 = 850.0;
/// How far a line of a mouse wheel scrolls the list; a notch is three.
const LINE: f32 = 28.0;
/// A wheel that began scrolling keeps scrolling for this long after its last
/// step, whatever rolls under the pointer.
const SAME_SCROLL: Duration = Duration::from_millis(350);

/// The height of a row, and how far apart two begin.
fn row_height() -> f32 {
    pick(54.0, 36.0)
}

/// An effect's icon in the list of `target`. The EQ of the headphones is what
/// fits the sound to them, so it shows them.
fn row_glyph(target: &ChainTarget, effect: &EffectConfig) -> &'static str {
    match (target, effect.kind) {
        (ChainTarget::Headphones, EffectKind::Equalizer) => "icons/headphones.svg",
        _ => effect_icon(effect),
    }
}

fn pitch() -> f32 {
    pick(57.0, 38.0)
}

/// A critically damped spring: quick, and never overshoots from rest.
#[derive(Debug, Clone, Copy, Default)]
pub struct Spring {
    pub at: f32,
    pub speed: f32,
}

impl Spring {
    pub fn new(at: f32) -> Self {
        Self { at, speed: 0.0 }
    }

    /// Moves on by `dt` seconds; returns whether it still moves. `pace` is how
    /// quick it is: it gets most of the way in 3 / `pace` seconds.
    pub fn advance(&mut self, target: f32, pace: f32, dt: f32) -> bool {
        if !crate::motion::on() {
            *self = Self::new(target);
            return false;
        }
        let gap = self.at - target;
        let pull = (self.speed + pace * gap) * dt;
        let decay = (-pace * dt).exp();
        self.at = target + (gap + pull) * decay;
        self.speed = (self.speed - pace * pull) * decay;
        if (self.at - target).abs() < 0.002 * (1.0 + target.abs()).min(50.0)
            && self.speed.abs() < 0.05 * (1.0 + target.abs())
        {
            *self = Self::new(target);
            return false;
        }
        true
    }
}

struct Row {
    x: Spring,
    y: Spring,
    /// 0 lying in the list, 1 picked up.
    lift: Spring,
    /// 0 just added, 1 there.
    shown: Spring,
    mix: Spring,
    /// The ring that shows the amount: 0 hidden, 1 there.
    ring: Spring,
    /// How far the pointed-at background has faded in.
    hover: Spring,
}

impl Row {
    fn at(index: usize, mix: f32, shown: f32) -> Self {
        Self {
            x: Spring::default(),
            y: Spring::new(index as f32 * pitch()),
            lift: Spring::default(),
            shown: Spring::new(shown),
            mix: Spring::new(mix),
            ring: Spring::new(if mix < 99.5 { 1.0 } else { 0.0 }),
            hover: Spring::default(),
        }
    }
}

/// A removed row on its way out.
struct Leaving {
    effect: EffectConfig,
    row: Row,
    side: f32,
}

#[derive(Default)]
pub struct Rows {
    rows: Vec<Row>,
    leaving: Vec<Leaving>,
    scroll: ScrollHandle,
    /// The selected row's background: its distance from that row.
    pill: Spring,
    pill_row: Option<usize>,
    pill_y: f32,
    /// The amount last changed, shown for a moment: row and when.
    adjusted: Option<(usize, Instant)>,
    /// The row under the pointer.
    hovered: Option<usize>,
    wheel: f32,
    /// Where the wheel scrolls to, on the way there, and when it last turned.
    gliding: Option<(f32, Spring)>,
    scrolled: Option<Instant>,
}

/// A pressed or dragged row.
pub struct RowDrag {
    pub target: ChainTarget,
    pub index: usize,
    start: Point<Pixels>,
    pub at: Point<Pixels>,
    /// Where in the row it was taken.
    grip: f32,
    /// Sideways or up and down, once it moved far enough to tell.
    sideways: Option<bool>,
    /// Where it lands when dropped now.
    to: usize,
}

/// One wheel step up or down, landing on the step's grid: 37% goes to 40%.
fn next_amount(mix: f32, up: bool, fine: bool) -> f32 {
    let step = if fine { 1.0 } else { 5.0 };
    let grid = if up {
        (mix / step + 1e-3).floor() + 1.0
    } else {
        (mix / step - 1e-3).ceil() - 1.0
    };
    (grid * step).clamp(0.0, 100.0)
}

/// Whether the wheel over a row changes its amount rather than scrolling.
fn wheel_sets_amount(on_icon: bool, scrolls: bool, control: bool, mid_scroll: bool) -> bool {
    control || (!mid_scroll && (on_icon || !scrolls))
}

/// The rows to draw while the list shows `height` pixels from `top` on.
fn in_view(y: f32, top: f32, height: f32) -> bool {
    height < 1.0 || (y + row_height() > top - pitch() && y < top + height + pitch())
}

/// The rows' places while the one at `from` is held over `to`.
fn slot_while_dragging(index: usize, from: usize, to: usize) -> usize {
    if index == from {
        to
    } else if from < index && index <= to {
        index - 1
    } else if to <= index && index < from {
        index + 1
    } else {
        index
    }
}

/// Where a row ends up when the one at `from` moves to `to`; the same rule.
pub fn index_after_move(index: usize, from: usize, to: usize) -> usize {
    slot_while_dragging(index, from, to)
}

impl Rows {
    pub fn inserted(&mut self, index: usize) {
        if index <= self.rows.len() {
            self.rows.insert(index, Row::at(index, 100.0, 0.0));
        }
    }

    pub fn moved(&mut self, from: usize, to: usize) {
        if from < self.rows.len() && to < self.rows.len() {
            let row = self.rows.remove(from);
            self.rows.insert(to, row);
            self.pill_row = self.pill_row.map(|row| index_after_move(row, from, to));
        }
    }

    pub fn removed(&mut self, index: usize, effect: EffectConfig, side: f32) {
        if index < self.rows.len() {
            let row = self.rows.remove(index);
            self.hovered = None;
            self.leaving.push(Leaving { effect, row, side });
            self.pill_row = match self.pill_row {
                Some(row) if row == index => None,
                Some(row) if row > index => Some(row - 1),
                other => other,
            };
        }
    }

    /// Whether there is more of the list than fits.
    fn overflows(&self) -> bool {
        dp(self.scroll.max_offset().y).abs() > 1.0
    }

    /// Scrolls by a wheel or touchpad step. Returns `false` at the list's end.
    fn scroll_by(&mut self, event: &ScrollEvent) -> bool {
        let room = dp(self.scroll.max_offset().y).abs();
        let mut offset = self.scroll.offset();
        let now = dp(offset.y);
        let from = self.gliding.map_or(now, |(to, _)| to);
        let to = (from + dp(event.delta.pixel_delta(px(LINE)).y)).clamp(-room, 0.0);
        if to == from {
            return false;
        }
        self.scrolled = Some(Instant::now());
        if event.delta.precise() {
            // A touchpad is smooth by itself.
            self.gliding = None;
            offset.y = px(to);
            self.scroll.set_offset(offset);
        } else {
            let spring = self.gliding.map_or(Spring::new(now), |(_, spring)| spring);
            self.gliding = Some((to, spring));
        }
        true
    }

    /// One frame. Returns whether anything still moves.
    fn step(
        &mut self,
        effects: &[EffectConfig],
        selected: usize,
        drag: Option<&mut RowDrag>,
        dt: f32,
    ) -> bool {
        if self.rows.len() != effects.len() {
            // Another chain: it is simply there.
            self.rows = effects
                .iter()
                .enumerate()
                .map(|(i, e)| Row::at(i, e.mix, 1.0))
                .collect();
            self.leaving.clear();
            self.pill_row = None;
            self.pill = Spring::default();
            self.pill_y = selected as f32 * pitch();
            self.gliding = None;
        }
        let mut moving = false;
        if drag.is_some() {
            self.gliding = None;
        }
        if let Some((to, spring)) = &mut self.gliding {
            // The list may have become shorter meanwhile.
            let to = to.max(-dp(self.scroll.max_offset().y).abs());
            let more = spring.advance(to, 22.0, dt);
            let mut offset = self.scroll.offset();
            offset.y = px(spring.at);
            self.scroll.set_offset(offset);
            moving |= more;
            if !more {
                self.gliding = None;
            }
        }
        let view = self.scroll.bounds();
        let width = dp(view.size.width).max(1.0);
        let mut held = None;
        if let Some(drag) = drag.filter(|drag| drag.index < effects.len()) {
            moving = true;
            match drag.sideways {
                Some(false) => {
                    let pointer = dp(drag.at.y - view.origin.y);
                    // Near an edge the list scrolls along.
                    let height = dp(view.size.height);
                    let room = dp(self.scroll.max_offset().y).abs();
                    let push = if pointer < 28.0 {
                        28.0 - pointer
                    } else {
                        (height - 28.0 - pointer).min(0.0)
                    };
                    let mut offset = self.scroll.offset();
                    let next =
                        (dp(offset.y) + push.clamp(-60.0, 60.0) * 9.0 * dt).clamp(-room, 0.0);
                    if next != dp(offset.y) {
                        offset.y = px(next);
                        self.scroll.set_offset(offset);
                    }
                    let last = (effects.len() - 1) as f32 * pitch();
                    let y = (pointer - next - drag.grip).clamp(-10.0, last + 10.0);
                    drag.to = (y / pitch()).round().clamp(0.0, (effects.len() - 1) as f32) as usize;
                    held = Some((drag.index, 0.0, y, drag.to));
                }
                Some(true) => {
                    let x = dp(drag.at.x - drag.start.x);
                    held = Some((
                        drag.index,
                        x - x.signum() * SLOP.min(x.abs()),
                        drag.index as f32 * pitch(),
                        drag.index,
                    ));
                }
                None => {}
            }
        }
        for (index, row) in self.rows.iter_mut().enumerate() {
            let slot = held.map_or(index, |(from, _, _, to)| {
                slot_while_dragging(index, from, to)
            });
            if let Some((_, x, y, _)) = held.filter(|(from, ..)| *from == index) {
                // On the pointer, remembering its speed for when it is let go.
                let follow = 1.0 - (-dt / 0.03).exp();
                row.x.speed += ((x - row.x.at) / dt - row.x.speed) * follow;
                row.y.speed += ((y - row.y.at) / dt - row.y.speed) * follow;
                (row.x.at, row.y.at) = (x, y);
                row.lift.advance(1.0, 26.0, dt);
            } else {
                moving |= row.x.advance(0.0, 20.0, dt);
                moving |= row.y.advance(slot as f32 * pitch(), 20.0, dt);
                moving |= row.lift.advance(0.0, 18.0, dt);
            }
            moving |= row.shown.advance(1.0, 18.0, dt);
            moving |= row.mix.advance(effects[index].mix, 32.0, dt);
            // Only when there is something to see or do.
            let adjusted = self.adjusted.is_some_and(|(row, _)| row == index);
            let ring = effects[index].mix < 99.5 || self.hovered == Some(index) || adjusted;
            let over = self.hovered == Some(index) && index != selected && held.is_none();
            moving |= row.hover.advance(if over { 1.0 } else { 0.0 }, 28.0, dt);
            moving |= row.ring.advance(if ring { 1.0 } else { 0.0 }, 20.0, dt);
        }
        for leaving in &mut self.leaving {
            let pull = leaving.side * (width + 60.0);
            leaving.row.x.advance(pull, 15.0, dt);
            leaving.row.lift.advance(0.0, 10.0, dt);
        }
        self.leaving
            .retain(|leaving| leaving.row.x.at.abs() < width);
        moving |= !self.leaving.is_empty();

        if let Some(row) = self.rows.get(selected) {
            if self.pill_row != Some(selected) {
                // From wherever it was to the row chosen now.
                self.pill.at = self.pill_y - row.y.at;
                self.pill_row = Some(selected);
            }
            moving |= self.pill.advance(0.0, 24.0, dt);
            self.pill_y = row.y.at + self.pill.at;
        }
        if self
            .adjusted
            .is_some_and(|(_, at)| at.elapsed() > Duration::from_millis(1100))
        {
            self.adjusted = None;
        }
        moving | self.adjusted.is_some()
    }
}

impl YapApp {
    /// Follows the pointer with a pressed row.
    pub fn drag_row(drag: &mut RowDrag, position: Point<Pixels>) {
        drag.at = position;
        if drag.sideways.is_none() {
            let (dx, dy) = (
                dp(position.x - drag.start.x).abs(),
                dp(position.y - drag.start.y).abs(),
            );
            if dx.max(dy) > SLOP {
                drag.sideways = Some(dx > dy);
            }
        }
    }

    pub fn drop_row(&mut self, drag: RowDrag) {
        let RowDrag {
            target,
            index,
            to,
            sideways,
            ..
        } = drag;
        match sideways {
            None => {
                if self.selected(&target) != index {
                    self.select(&target, index);
                }
                self.open_detail();
            }
            Some(false) => self.move_effect(&target, index, to),
            Some(true) => {
                let Some(list) = self.rows.get(&target) else {
                    return;
                };
                let Some(row) = list.rows.get(index) else {
                    return;
                };
                let width = dp(list.scroll.bounds().size.width).max(1.0);
                let (x, speed) = (row.x.at, row.x.speed);
                let flicked = speed.abs() > FLICK && speed * x > 0.0 && x.abs() > 24.0;
                if x.abs() > PULL * width || flicked {
                    self.remove_effect(&target, index, x.signum());
                }
            }
        }
    }

    /// Takes an effect out; its row leaves to the left (-1) or right (1).
    pub fn remove_effect(&mut self, target: &ChainTarget, index: usize, side: f32) {
        if index >= self.chain(target).effects.len() {
            return;
        }
        let selected = self.selected(target);
        let effect = self.chain_mut(target).effects.remove(index);
        self.rows
            .entry(target.clone())
            .or_default()
            .removed(index, effect.clone(), side);
        self.settle_switches(target);
        if selected > index {
            self.keep_selected(target, selected - 1);
        } else if selected == index {
            self.select(target, selected);
            if self.compact || *target == ChainTarget::Headphones {
                self.detail_open = false;
            }
        }
        self.chain_changed(target);
        self.say(format!("Removed {}", effect_name(&effect)));
        self.undo = Some((target.clone(), index, effect));
    }

    pub fn undo_remove(&mut self) {
        if let Some((target, index, effect)) = self.undo.take() {
            self.toast = None;
            self.insert_effect(&target, index, effect);
        }
    }

    pub fn insert_effect(&mut self, target: &ChainTarget, index: usize, effect: EffectConfig) {
        let effects = &mut self.chain_mut(target).effects;
        let index = index.min(effects.len());
        effects.insert(index, effect);
        self.rows.entry(target.clone()).or_default().inserted(index);
        self.settle_switches(target);
        self.select(target, index);
        self.chain_changed(target);
    }

    /// The wheel over the list, over row `index` or its icon. Returns whether
    /// that did something; otherwise the page around the list scrolls.
    fn on_list_wheel(
        &mut self,
        target: &ChainTarget,
        index: usize,
        on_icon: bool,
        event: &ScrollEvent,
    ) -> bool {
        if self.drag.is_some() {
            return true;
        }
        // The headphones page itself scrolls while it is narrow.
        let page_scrolls = self.compact && *target == ChainTarget::Headphones;
        let list = self.rows.entry(target.clone()).or_default();
        let mid_scroll = list.scrolled.is_some_and(|at| at.elapsed() < SAME_SCROLL);
        if wheel_sets_amount(
            on_icon,
            list.overflows() || page_scrolls,
            event.modifiers.control,
            mid_scroll,
        ) {
            self.on_row_wheel(target, index, event);
            return true;
        }
        list.scroll_by(event)
    }

    fn on_row_wheel(&mut self, target: &ChainTarget, index: usize, event: &ScrollEvent) {
        let list = self.rows.entry(target.clone()).or_default();
        let notches = if event.delta.precise() {
            dp(event.delta.pixel_delta(px(1.0)).y) / 40.0
        } else {
            dp(event.delta.pixel_delta(px(1.0)).y) / 3.0
        };
        if list.adjusted.is_none_or(|(row, _)| row != index) {
            list.wheel = 0.0;
        }
        list.adjusted = Some((index, Instant::now()));
        // Touchpads send parts of a step: the rest waits for the next event.
        list.wheel += notches;
        let steps = list.wheel.trunc();
        list.wheel -= steps;
        let fine = event.modifiers.shift;
        self.update_mix(target, index, |mut mix| {
            for _ in 0..steps.abs().min(20.0) as usize {
                mix = next_amount(mix, steps > 0.0, fine);
            }
            mix
        });
    }

    fn update_mix(&mut self, target: &ChainTarget, index: usize, change: impl FnOnce(f32) -> f32) {
        let Some(mix) = self.chain(target).effects.get(index).map(|e| e.mix) else {
            return;
        };
        let next = change(mix);
        if next != mix {
            self.update_effect(target, index, |effect| effect.mix = next);
        }
    }

    pub fn render_effect_list(
        &mut self,
        target: &ChainTarget,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let chain = self.chain(target).clone();
        let selected = self.selected(target);
        let voice = *target == ChainTarget::Mic;
        let highlight = !self.compact && !(voice && self.voice_page.is_some());
        let mut list = self.rows.remove(target).unwrap_or_default();
        let turning = match &self.drag {
            Some(Drag::Knob {
                id: ValueId::Effect(owner, index, Param::Mix),
                ..
            }) if owner == target => Some(*index),
            _ => None,
        };
        if let Some(index) = turning {
            list.adjusted = Some((index, Instant::now()));
        }
        let dt = self.dt;
        let mut held = None;
        {
            let drag = match &mut self.drag {
                Some(Drag::Row(drag)) if drag.target == *target => Some(drag),
                _ => None,
            };
            let drag = drag.inspect(|drag| {
                held = drag.sideways.map(|sideways| (drag.index, sideways));
            });
            self.animating |= list.step(&chain.effects, selected, drag, dt);
        }
        let width = dp(list.scroll.bounds().size.width).max(1.0);
        let height = (chain.effects.len() as f32 * pitch() - (pitch() - row_height())).max(0.0);
        let mut content = div().relative().flex_none().w_full().h(px(height));

        if highlight && !chain.effects.is_empty() && held.is_none_or(|(index, _)| index != selected)
        {
            content = content.child(
                div()
                    .absolute()
                    .top(px(list.pill_y))
                    .left(px(list.rows[selected].x.at))
                    .w_full()
                    .h(px(row_height()))
                    .rounded(px(12.0))
                    .bg(p.card_selected_bg),
            );
        }
        for leaving in &list.leaving {
            let fade = 1.0 - (leaving.row.x.at.abs() / width).min(1.0);
            content = content
                .child(Self::remove_tray(
                    leaving.row.y.at,
                    leaving.side,
                    fade,
                    true,
                    p,
                ))
                .child(
                    Self::row_frame(&leaving.row, p)
                        .opacity(fade)
                        .child(Self::row_icon(
                            row_glyph(target, &leaving.effect),
                            &leaving.row,
                            true,
                            p,
                        ))
                        .child(Self::row_text(
                            effect_name(&leaving.effect),
                            effect_summary(&leaving.effect),
                            true,
                            false,
                            p,
                        )),
                );
        }
        // The held row is drawn last, over the others.
        let mut order: Vec<usize> = (0..chain.effects.len()).collect();
        if let Some((index, _)) = held {
            order.retain(|i| *i != index);
            order.push(index);
        }
        let (top, view) = (
            -dp(list.scroll.offset().y),
            dp(list.scroll.bounds().size.height),
        );
        for index in order {
            // Rows out of sight are not drawn, so a long chain costs no more.
            if !in_view(list.rows[index].y.at, top, view)
                && held.is_none_or(|(held, _)| held != index)
            {
                continue;
            }
            let (row, effect) = (&list.rows[index], &chain.effects[index]);
            if row.x.at.abs() > 1.0 {
                let ready = row.x.at.abs() > PULL * width;
                let shown = (row.x.at.abs() / (PULL * width)).min(1.0);
                content = content.child(Self::remove_tray(
                    row.y.at,
                    row.x.at.signum(),
                    shown,
                    ready,
                    p,
                ));
            }
            let adjusting = list.adjusted.is_some_and(|(row, _)| row == index);
            content = content.child(self.render_effect_row(
                target,
                index,
                effect,
                chain.bypassed,
                row,
                held.is_none(),
                adjusting,
                index == selected && highlight,
                cx,
                p,
            ));
        }
        let scroll = list.scroll.clone();
        self.rows.insert(target.clone(), list);

        let bypass = target.clone();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        quiet("add-effect", p)
                            .relative()
                            .px_2()
                            .gap_2()
                            .child(self.track("add-effect"))
                            .child(icon("icons/plus.svg", px(14.0), p.accent))
                            .child(
                                text("Add effect", 13.0, p.accent)
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_menu(MenuKind::AddEffect, "add-effect", window);
                                cx.notify();
                            })),
                    )
                    .when(!chain.effects.is_empty(), |el| {
                        let (label, ink) = if chain.bypassed {
                            ("Bypassed", p.amber)
                        } else {
                            ("Bypass", p.text_secondary)
                        };
                        el.child(
                            quiet("bypass", p)
                                .px_2()
                                .child(text(label, 12.5, ink))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let chain = this.chain_mut(&bypass);
                                    chain.bypassed = !chain.bypassed;
                                    this.chain_changed(&bypass);
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                div().flex_1().min_h_0().relative().child(
                    div()
                        .id("effect-list")
                        .size_full()
                        .overflow_y_scroll()
                        .overflow_x_hidden()
                        .track_scroll(&scroll)
                        .child(content)
                        .when(chain.effects.is_empty(), |el| {
                            el.child(div().p_4().child(text(
                                "No effects yet",
                                12.5,
                                p.text_secondary,
                            )))
                        }),
                ),
            )
    }

    /// What shows behind a row pulled sideways.
    fn remove_tray(y: f32, side: f32, shown: f32, ready: bool, p: Palette) -> gpui::Div {
        div()
            .absolute()
            .top(px(y))
            .left_0()
            .w_full()
            .h(px(row_height()))
            .px_4()
            .rounded(px(12.0))
            .bg(p.red.opacity(shown * if ready { 0.34 } else { 0.16 }))
            .flex()
            .items_center()
            .when(side < 0.0, |el| el.justify_end())
            .child(div().opacity(shown).child(icon(
                "icons/trash.svg",
                px(if ready { 19.0 } else { 15.0 }),
                if ready { p.red } else { p.text_secondary },
            )))
    }

    fn row_frame(row: &Row, p: Palette) -> gpui::Div {
        let raised = row.lift.at > 0.02 || row.x.at.abs() > 1.0;
        div()
            .absolute()
            .top(px(row.y.at))
            .left(px(row.x.at))
            .w_full()
            .h(px(row_height()))
            .px_2()
            .rounded(px(12.0))
            .opacity(row.shown.at.clamp(0.0, 1.0))
            .flex()
            .items_center()
            .gap_2()
            // Opaque while it is over other rows.
            .when(raised, |el| el.bg(p.dialog_bg))
            .when(row.lift.at > 0.3, |el| el.shadow_lg())
    }

    fn row_icon(glyph: &'static str, row: &Row, on: bool, p: Palette) -> gpui::Div {
        let ink = if on { p.accent } else { p.text_tertiary };
        let ring = row.ring.at.clamp(0.0, 1.0);
        div()
            .relative()
            .size(px(pick(38.0, 28.0)))
            .flex_none()
            .when(ring > 0.01, |el| {
                el.child(div().absolute().inset_0().child(render_mix_ring(
                    row.mix.at / 100.0,
                    ring,
                    ink,
                    p,
                )))
            })
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(glyph, px(pick(18.0, 14.0)), ink)),
            )
    }

    fn row_text(name: String, summary: String, on: bool, problem: bool, p: Palette) -> gpui::Div {
        div()
            .flex_1()
            .min_w_0()
            // A compact row has one line: the name, then what there is room for.
            .when(dense(), |el| {
                el.flex().items_baseline().gap_2().overflow_hidden()
            })
            .child(
                text(
                    name,
                    pick(13.5, 13.0),
                    if on { p.text_primary } else { p.text_tertiary },
                )
                .font_weight(FontWeight::SEMIBOLD)
                .when(dense(), |el| el.min_w_0().max_w_full().flex_shrink_0())
                .truncate(),
            )
            .child(
                text(
                    summary,
                    11.5,
                    if problem { p.amber } else { p.text_secondary },
                )
                .min_w_0()
                .truncate(),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_effect_row(
        &mut self,
        target: &ChainTarget,
        index: usize,
        effect: &EffectConfig,
        bypassed: bool,
        row: &Row,
        idle: bool,
        adjusting: bool,
        selected: bool,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> AnyElement {
        let on = effect.enabled && !bypassed;
        let problem = effect.plugin.as_ref().and_then(|plugin| {
            self.audio
                .plugins
                .iter()
                .find(|s| s.id == plugin.id)?
                .error
                .clone()
        });
        let summary = if adjusting {
            format!("Amount {:.0}%", effect.mix)
        } else if let Some(problem) = &problem {
            problem.clone()
        } else if effect.mix < 99.5 {
            format!("{} · {:.0}%", effect_summary(effect), effect.mix)
        } else {
            effect_summary(effect)
        };
        let anchor = format!("effect {index}");
        let (press, wheel, toggle, menu) = (
            target.clone(),
            target.clone(),
            target.clone(),
            anchor.clone(),
        );
        let icon_wheel = target.clone();
        let hover = target.clone();
        let amount = ValueId::Effect(target.clone(), index, Param::Mix);
        let group = format!("effect-row-{index}");
        let shows_menu = self.menu.as_ref().is_some_and(|m| {
            m.anchor.starts_with(&anchor) && matches!(m.kind, MenuKind::Effect(i) if i == index)
        });
        let switch = self.switch(
            &format!("{target:?} {index}"),
            effect.enabled,
            cx,
            p,
            move |this, on| {
                this.update_effect(&toggle, index, |e| e.enabled = on);
            },
        );
        let track = self.track(anchor);
        Self::row_frame(row, p)
            .id(id(format!("row {index}")))
            .group(group.clone())
            .cursor_pointer()
            .when(
                idle && !selected
                    && row.x.at.abs() < 1.0
                    && row.lift.at < 0.02
                    && row.hover.at > 0.01,
                |el| el.bg(p.card_bg.opacity(row.hover.at.min(1.0))),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    crate::theme::take_keyboard(window);
                    let Some(list) = this.rows.get(&press) else {
                        return;
                    };
                    let top = list.scroll.bounds().origin.y + list.scroll.offset().y;
                    let y = list.rows.get(index).map_or(0.0, |row| row.y.at);
                    this.drag = Some(Drag::Row(RowDrag {
                        target: press.clone(),
                        index,
                        start: event.position,
                        at: event.position,
                        grip: dp(event.position.y - top) - y,
                        sideways: None,
                        to: index,
                    }));
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if this.drag.is_none() {
                        // The menu opens where the pointer is.
                        let spot = format!("effect {index} spot");
                        let at = Bounds::new(event.position, gpui::size(px(1.0), px(1.0)));
                        this.anchors.borrow_mut().insert(spot.clone(), at);
                        this.menu = None;
                        this.open_menu(MenuKind::Effect(index), &spot, window);
                        cx.notify();
                    }
                }),
            )
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                let list = this.rows.entry(hover.clone()).or_default();
                if *over {
                    list.hovered = Some(index);
                } else if list.hovered == Some(index) {
                    list.hovered = None;
                }
                cx.notify();
            }))
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                if this.on_list_wheel(&wheel, index, false, event) {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(
                Self::row_icon(row_glyph(target, effect), row, on, p)
                    .id(id(format!("amount {index}")))
                    .cursor_ns_resize()
                    .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                        if this.on_list_wheel(&icon_wheel, index, true, event) {
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(MouseButton::Right, Self::resetting(&amount, cx))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if event.click_count >= 2 {
                                this.reset_value(&amount);
                            } else {
                                this.drag = Some(Drag::Knob {
                                    norm: this.value(&amount) / 100.0,
                                    id: amount.clone(),
                                    y: dp(event.position.y),
                                    moved: false,
                                    center: false,
                                });
                            }
                            cx.notify();
                        }),
                    ),
            )
            .child(Self::row_text(
                effect_name(effect),
                summary,
                on,
                problem.is_some(),
                p,
            ))
            .child(
                icon_button(
                    id(format!("row menu {index}")),
                    "icons/more.svg",
                    p.text_secondary,
                    p,
                )
                .relative()
                .size(px(28.0))
                // Only there while the row is pointed at.
                .when(!shows_menu, |el| {
                    el.opacity(0.0).group_hover(group, |s| s.opacity(1.0))
                })
                .child(track)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_menu(MenuKind::Effect(index), &menu, window);
                    cx.notify();
                })),
            )
            .child(switch)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spring_arrives_without_overshoot_at_any_frame_rate() {
        for dt in [1.0 / 240.0, 1.0 / 60.0, 0.1] {
            let mut spring = Spring::new(0.0);
            let mut frames = 0;
            while spring.advance(100.0, 20.0, dt) {
                assert!(spring.at <= 100.01);
                frames += 1;
                assert!((frames as f32) * dt < 1.5, "too slow at {dt}");
            }
            assert_eq!(spring.at, 100.0);
        }
    }

    #[test]
    fn rows_make_room_for_the_held_one() {
        let places = |from, to| {
            (0..4)
                .map(|i| slot_while_dragging(i, from, to))
                .collect::<Vec<_>>()
        };
        assert_eq!(places(0, 2), [2, 0, 1, 3]);
        assert_eq!(places(3, 1), [0, 2, 3, 1]);
        assert_eq!(places(1, 1), [0, 1, 2, 3]);
    }

    #[test]
    fn a_long_list_scrolls_and_a_short_one_sets_amounts() {
        // icon, scrolls, control, mid_scroll
        assert!(
            wheel_sets_amount(false, false, false, false),
            "a short list: anywhere on the row"
        );
        assert!(
            !wheel_sets_amount(false, true, false, false),
            "a long list scrolls"
        );
        assert!(
            wheel_sets_amount(true, true, false, false),
            "but not over an icon"
        );
        assert!(
            !wheel_sets_amount(true, true, false, true),
            "unless it was already scrolling"
        );
        assert!(
            wheel_sets_amount(false, true, true, true),
            "Ctrl always sets the amount"
        );
    }

    #[test]
    fn only_rows_in_view_are_drawn() {
        let drawn = |top: f32| {
            (0..16)
                .filter(|i| in_view(*i as f32 * pitch(), top, 300.0))
                .collect::<Vec<_>>()
        };
        assert_eq!(drawn(0.0), [0, 1, 2, 3, 4, 5, 6]);
        assert_eq!(drawn(16.0 * pitch() - 300.0).last(), Some(&15));
        assert!(
            in_view(9000.0, 0.0, 0.0),
            "all of them before the list has a size"
        );
    }

    #[test]
    fn wheel_steps_land_on_the_grid() {
        assert_eq!(next_amount(37.0, true, false), 40.0);
        assert_eq!(next_amount(37.0, false, false), 35.0);
        assert_eq!(next_amount(40.0, true, false), 45.0);
        assert_eq!(next_amount(100.0, true, false), 100.0);
        assert_eq!(next_amount(0.0, false, true), 0.0);
        assert_eq!(next_amount(50.0, false, true), 49.0);
    }
}
