//! Which strips the mixer shows, and in what order. A strip is held and
//! dragged sideways to its place; the others make room.

use std::collections::HashMap;

use gpui::{
    AnyElement, App, Context, MouseDownEvent, Pixels, Point, ScrollHandle, Window, deferred, div,
    prelude::*,
};
use serde_json::json;

use crate::app::{Drag, YapApp};
use crate::ipc::{AppInfo, ChannelInfo};
use crate::rows::Spring;
use crate::scale::{dp, px};

const GAP: f32 = 8.0;
/// How far the pointer moves before a press becomes a drag.
const SLOP: f32 = 5.0;
/// This close to an edge, a held strip scrolls the mixer, at most this fast.
const EDGE: f32 = 56.0;
const EDGE_SPEED: f32 = 900.0;

/// The mixer's strips as they move.
#[derive(Default)]
pub struct Strips {
    /// Below each other, in a narrow window, rather than side by side.
    list: bool,
    places: HashMap<String, Spring>,
    lift: HashMap<String, Spring>,
    scroll: ScrollHandle,
    /// As last drawn, from left to right.
    order: Vec<String>,
}

/// A strip that is pressed or dragged.
pub struct StripDrag {
    id: String,
    start: Point<Pixels>,
    at: Point<Pixels>,
    /// Where in the strip it was taken.
    grip: f32,
    held: bool,
    /// The order it leaves when dropped now.
    order: Vec<String>,
}

impl StripDrag {
    pub fn follow(&mut self, position: Point<Pixels>) {
        self.at = position;
        let moved = position - self.start;
        self.held |= dp(moved.x).abs().max(dp(moved.y).abs()) > SLOP;
    }
}

/// A strip with its width, or its height in a list, ready to be placed.
pub struct Placed {
    pub id: String,
    pub width: f32,
    pub element: AnyElement,
}

/// `ids` in the order kept in `saved`; ones it does not know stay behind the
/// one they come after.
fn arrange(ids: Vec<String>, saved: &[String]) -> Vec<String> {
    let mut order: Vec<String> = saved.iter().filter(|s| ids.contains(s)).cloned().collect();
    for (index, id) in ids.iter().enumerate() {
        if !order.contains(id) {
            let after = ids[..index]
                .last()
                .and_then(|before| order.iter().position(|o| o == before));
            order.insert(after.map_or(0, |at| at + 1), id.clone());
        }
    }
    order
}

/// Which place a strip held at `left` is nearest to, between the `others`.
fn nearest_slot(left: f32, others: &[f32]) -> usize {
    let mut start = 0.0;
    let mut best = (0, left.abs());
    for (index, width) in others.iter().enumerate() {
        start += width + GAP;
        if (left - start).abs() < best.1 {
            best = (index + 1, (left - start).abs());
        }
    }
    best.0
}

/// For the buttons of a strip: pressing one does not take the strip.
pub fn keep_strip(_: &MouseDownEvent, window: &mut Window, _: &mut App) {
    window.prevent_default();
}

impl YapApp {
    /// The apps that play into a channel. All but the first ones have one each.
    pub fn apps_in(&self, channel: &str) -> impl Iterator<Item = &AppInfo> {
        self.apps
            .iter()
            .filter(move |a| a.enabled && a.group.as_deref().unwrap_or("apps") == channel)
    }

    /// The channels with something in them: not the second input while it is
    /// off, nor those of apps that are not shared now.
    pub fn shown_channels(&self) -> Vec<ChannelInfo> {
        self.channels
            .channels
            .iter()
            .filter(|c| match c.id.as_str() {
                "soundboard" => true,
                "input2" => c.enabled == Some(true),
                id => self.apps_in(id).next().is_some(),
            })
            .cloned()
            .collect()
    }

    fn saved_order(&self) -> Vec<String> {
        self.prefs
            .get("MixerOrder")
            .and_then(|order| serde_json::from_value(order.clone()).ok())
            .unwrap_or_default()
    }

    /// A strip is taken anywhere on it but its controls.
    pub fn strip_grip(
        id: String,
        cx: &mut Context<Self>,
    ) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + use<> {
        let app = cx.entity();
        move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
            if window.default_prevented() {
                return;
            }
            app.update(cx, |this, cx| {
                this.press_strip(&id, event.position);
                cx.notify();
            })
        }
    }

    /// Takes a strip where it was pressed, unless a control in it was.
    pub fn press_strip(&mut self, id: &str, position: Point<Pixels>) {
        if self.drag.is_some() {
            return;
        }
        let Some(place) = self.strips.places.get(id) else {
            return;
        };
        let grip = self.strips.pointer(position) - place.at;
        self.drag = Some(Drag::Strip(StripDrag {
            id: id.to_owned(),
            start: position,
            at: position,
            grip,
            held: false,
            order: Vec::new(),
        }));
    }

    pub fn drop_strip(&mut self, drag: StripDrag) {
        if drag.held && !drag.order.is_empty() {
            self.keep_order(drag.order);
        }
    }

    /// An app's strip has another ID now that it is shared, or no longer is:
    /// it stays where it was.
    pub fn rename_strip(&mut self, from: &str, to: &str) {
        let mut order = self.strips.order.clone();
        if order.iter().any(|id| id == to) {
            return;
        }
        let Some(at) = order.iter().position(|id| id == from) else {
            return;
        };
        to.clone_into(&mut order[at]);
        if let Some(place) = self.strips.places.remove(from) {
            self.strips.places.insert(to.to_owned(), place);
        }
        self.strips.order.clone_from(&order);
        self.keep_order(order);
    }

    /// Saves the order of the strips on screen.
    fn keep_order(&mut self, shown: Vec<String>) {
        // Strips that are away, such as an app not shared now, keep their place.
        let mut order = self.saved_order();
        let away: Vec<(Option<String>, String)> = order
            .iter()
            .enumerate()
            .filter(|(_, id)| !shown.contains(id))
            .map(|(i, id)| (i.checked_sub(1).map(|i| order[i].clone()), id.clone()))
            .collect();
        order = shown;
        for (before, id) in away {
            let at = before
                .and_then(|b| order.iter().position(|o| *o == b))
                .map_or(0, |at| at + 1);
            order.insert(at, id);
        }
        self.prefs.set("MixerOrder", json!(order));
    }

    /// Lays the strips out in the user's order, `end` behind them.
    pub fn render_strips(
        &mut self,
        strips: Vec<Placed>,
        end: AnyElement,
        list: bool,
    ) -> impl IntoElement + use<> {
        let dt = self.dt;
        if self.strips.list != list {
            // Places along the other axis mean nothing here.
            self.strips.places.clear();
            self.strips.list = list;
        }
        let mut order = arrange(
            strips.iter().map(|s| s.id.clone()).collect(),
            &self.saved_order(),
        );
        let widths: HashMap<String, f32> = strips.iter().map(|s| (s.id.clone(), s.width)).collect();
        let total: f32 = widths.values().map(|w| w + GAP).sum();
        let mut held = None;
        if let Some(Drag::Strip(drag)) = &mut self.drag
            && drag.held
            && let Some(width) = widths.get(&drag.id)
        {
            self.animating |= self.strips.scroll_at_edge(drag.at, dt);
            let left = (self.strips.pointer(drag.at) - drag.grip).clamp(0.0, total - width - GAP);
            order.retain(|id| *id != drag.id);
            let others: Vec<f32> = order.iter().map(|id| widths[id]).collect();
            order.insert(nearest_slot(left, &others), drag.id.clone());
            drag.order.clone_from(&order);
            held = Some((drag.id.clone(), left));
        }
        self.strips.order.clone_from(&order);
        self.strips.places.retain(|id, _| widths.contains_key(id));
        self.strips.lift.retain(|id, _| widths.contains_key(id));

        let mut elements: HashMap<String, AnyElement> =
            strips.into_iter().map(|s| (s.id, s.element)).collect();
        let mut row = div()
            .id("strips")
            .flex_1()
            .min_w_0()
            .h_full()
            .track_scroll(&self.strips.scroll)
            .flex()
            .map(|el| {
                if list {
                    el.flex_col().overflow_y_scroll()
                } else {
                    el.overflow_x_scroll()
                }
            })
            .gap(px(GAP));
        let mut x = 0.0;
        for id in order {
            let Some(element) = elements.remove(&id) else {
                continue;
            };
            let place = self
                .strips
                .places
                .entry(id.clone())
                .or_insert_with(|| Spring::new(x));
            let lift = self.strips.lift.entry(id.clone()).or_default();
            let carried = held.as_ref().filter(|(held, _)| *held == id);
            if let Some((_, left)) = carried {
                *place = Spring::new(*left);
                self.animating |= lift.advance(1.0, 26.0, dt);
            } else {
                self.animating |= place.advance(x, 20.0, dt);
                self.animating |= lift.advance(0.0, 20.0, dt);
            }
            let up = lift.at.clamp(0.0, 1.0);
            let strip = div()
                .flex_none()
                .relative()
                .map(|el| {
                    let (length, off) = (px(widths[&id]), px(place.at - x));
                    if list {
                        el.w_full().h(length).top(off)
                    } else {
                        el.h_full().w(length).left(off)
                    }
                })
                .rounded(px(12.0))
                .when(up > 0.01, |el| {
                    el.shadow(vec![gpui::BoxShadow {
                        color: gpui::black().opacity(0.45 * up),
                        offset: gpui::point(px(0.0), px(8.0 * up)),
                        blur_radius: px(28.0 * up),
                        spread_radius: px(0.0),
                        inset: false,
                    }])
                })
                .child(element);
            // One that is up is drawn over its neighbours.
            row = if up > 0.01 {
                row.child(deferred(strip))
            } else {
                row.child(strip)
            };
            x += widths[&id] + GAP;
        }
        row.child(end)
    }
}

impl Strips {
    /// The pointer's place along the strips, however far they are scrolled.
    fn pointer(&self, position: Point<Pixels>) -> f32 {
        let at = position - self.scroll.bounds().origin - self.scroll.offset();
        dp(if self.list { at.y } else { at.x })
    }

    fn scroll_at_edge(&self, at: Point<Pixels>, dt: f32) -> bool {
        let bounds = self.scroll.bounds();
        let (left, right) = if self.list {
            (dp(at.y - bounds.top()), dp(bounds.bottom() - at.y))
        } else {
            (dp(at.x - bounds.left()), dp(bounds.right() - at.x))
        };
        let near = |distance: f32| ((EDGE - distance) / EDGE).clamp(0.0, 1.0);
        let speed = near(left) - near(right);
        let mut offset = self.scroll.offset();
        let most = self.scroll.max_offset();
        let (room, along) = if self.list {
            (dp(most.y).abs(), &mut offset.y)
        } else {
            (dp(most.x).abs(), &mut offset.x)
        };
        let to = (dp(*along) + speed * EDGE_SPEED * dt).clamp(-room, 0.0);
        let moves = (to - dp(*along)).abs() > 0.01;
        if moves {
            *along = px(to);
            self.scroll.set_offset(offset);
        }
        moves
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(text: &str) -> Vec<String> {
        text.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn keeps_the_saved_order_and_finds_a_place_for_new_strips() {
        assert_eq!(arrange(ids("mic board app"), &[]), ids("mic board app"));
        let saved = ids("app gone mic board");
        assert_eq!(arrange(ids("mic board app"), &saved), ids("app mic board"));
        assert_eq!(
            arrange(ids("mic board app new"), &saved),
            ids("app new mic board")
        );
    }

    #[test]
    fn a_held_strip_takes_the_nearest_place() {
        let others = [138.0, 138.0, 190.0];
        assert_eq!(nearest_slot(0.0, &others), 0);
        assert_eq!(nearest_slot(70.0, &others), 0);
        assert_eq!(nearest_slot(80.0, &others), 1);
        assert_eq!(nearest_slot(290.0, &others), 2);
        assert_eq!(nearest_slot(900.0, &others), 3);
    }
}
