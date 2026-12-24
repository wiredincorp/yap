//! Which strips the mixer shows, in what order and where. Strips that do not
//! fit beside each other go on in another row, so none is cut off. One is held
//! and dragged to its place; the others make room.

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

/// How high strips are at least where there are several rows.
const SHORT: f32 = 280.0;
/// How much narrower or wider than usual strips get to fill the room. Wider
/// ones would be mostly empty.
const FIT: (f32, f32) = (0.82, 1.25);

/// How large the strips are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StripSize {
    /// As large as the window has room for.
    Fit,
    Small,
    Medium,
    Large,
}

impl StripSize {
    pub const ALL: [Self; 4] = [Self::Fit, Self::Small, Self::Medium, Self::Large];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fit => "Fit the window",
            Self::Small => "Small",
            Self::Medium => "Medium",
            Self::Large => "Large",
        }
    }

    /// How wide strips of these usual widths get, as a share of it. As few
    /// rows as there can be, and then as wide as that allows.
    fn scale(self, widths: &[f32], room: f32) -> f32 {
        let rows = |scale: f32| {
            let widths: Vec<f32> = widths.iter().map(|w| (w * scale).floor()).collect();
            flow(&widths, room).last().map_or(0, |at| at.1)
        };
        match self {
            Self::Small => FIT.0,
            Self::Medium => 1.0,
            Self::Large => 1.45,
            Self::Fit => {
                let fewest = rows(FIT.0);
                let step = |i: i32| FIT.1 - (FIT.1 - FIT.0) * i as f32 / 40.0;
                (0..=40)
                    .map(step)
                    .find(|scale| rows(*scale) == fewest)
                    .unwrap_or(FIT.0)
            }
        }
    }

    /// How high they are at most.
    fn tall(self) -> f32 {
        match self {
            // A longer fader is no easier to set.
            Self::Fit => 540.0,
            Self::Small => 320.0,
            Self::Medium => 400.0,
            Self::Large => 720.0,
        }
    }
}

/// Where the strips stand in the room they have.
#[derive(Debug, Clone, Copy)]
pub struct Room {
    pub width: f32,
    /// What stands beside them, with its gap, and whether at their left.
    pub beside: f32,
    pub beside_left: bool,
    /// 0 at the left, 1 at the right.
    pub align: f32,
    pub size: StripSize,
}

/// The mixer's strips as they move.
#[derive(Default)]
pub struct Strips {
    /// Below each other, in a narrow window, rather than side by side.
    list: bool,
    places: HashMap<String, (Spring, Spring)>,
    lift: HashMap<String, Spring>,
    scroll: ScrollHandle,
    /// How high strips are that stand side by side.
    pub tall: f32,
    /// How far they start from the left, and where what is beside them does.
    shift: Spring,
    pub beside: f32,
    /// How far they start from the top: they stand in the middle.
    down: Spring,
    /// How high all of them are, or the room when they are higher.
    pub height: f32,
    /// The room as last drawn.
    width: f32,
    room: f32,
    /// As last drawn.
    order: Vec<String>,
}

/// A strip that is pressed or dragged.
pub struct StripDrag {
    id: String,
    start: Point<Pixels>,
    at: Point<Pixels>,
    /// Where in the strip it was taken.
    grip: (f32, f32),
    held: bool,
    /// The order it leaves when dropped now.
    order: Vec<String>,
}

impl StripDrag {
    pub fn id(&self) -> &str {
        &self.id
    }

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

/// Puts strips of these widths side by side, and into another row where the
/// next has no room. Gives the left edge and the row of each.
fn flow(widths: &[f32], room: f32) -> Vec<(f32, usize)> {
    let (mut x, mut row) = (0.0, 0);
    widths
        .iter()
        .map(|width| {
            if x > 0.0 && x + width > room + 0.5 {
                (x, row) = (0.0, row + 1);
            }
            let at = (x, row);
            x += width + GAP;
            at
        })
        .collect()
}

/// How high strips are in this many rows, at most `most`, and how far a row is
/// from the next. Where there are more than fit, the next one starts right
/// outside the room.
fn row_height(rows: usize, room: f32, most: f32) -> (f32, f32) {
    let fit = (((room + GAP) / (SHORT + GAP)) as usize).clamp(1, rows.max(1));
    let pitch = (room + GAP) / fit as f32;
    let tall = (pitch - GAP).min(most);
    (tall, if fit < rows { pitch } else { tall + GAP })
}

/// Whether strips of these usual widths can all be seen at once.
pub fn all_fit(widths: &[f32], (width, height): (f32, f32)) -> bool {
    let narrow: Vec<f32> = widths.iter().map(|w| (w * FIT.0).floor()).collect();
    let rows = flow(&narrow, width).last().map_or(1, |at| at.1 + 1);
    rows as f32 * (SHORT + GAP) - GAP <= height
}

/// Which place a held strip is nearest to: the one it would leave closest to
/// where it is. `place` lays out an order.
fn nearest_slot(held: (f32, f32), count: usize, place: impl Fn(usize) -> (f32, f32)) -> usize {
    let far = |slot: usize| {
        let (x, y) = place(slot);
        (x - held.0).hypot(y - held.1)
    };
    (0..=count)
        .min_by(|a, b| far(*a).total_cmp(&far(*b)))
        .unwrap_or(0)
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
    pub fn open_channels(&self) -> impl Iterator<Item = &ChannelInfo> {
        self.channels
            .channels
            .iter()
            .filter(|c| match c.id.as_str() {
                "soundboard" => true,
                "input2" => c.enabled == Some(true),
                id => self.apps_in(id).next().is_some(),
            })
    }

    /// The channels with a strip: apps have one while they are heard.
    pub fn shown_channels(&self) -> impl Iterator<Item = &ChannelInfo> {
        self.open_channels().filter(|c| {
            matches!(c.id.as_str(), "soundboard" | "input2")
                || self.strip_busy(&c.id)
                || self.apps_in(&c.id).any(|app| self.has_strip(app))
        })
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
        let pointer = self.strips.pointer(position);
        let grip = (pointer.0 - place.0.at, pointer.1 - place.1.at);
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

    /// Lays the strips out in the user's order, `end` behind them. In a list,
    /// a strip's `width` is its height.
    pub fn render_strips(
        &mut self,
        strips: Vec<Placed>,
        end: Placed,
        list: bool,
        space: Room,
    ) -> impl IntoElement + use<> {
        let dt = self.dt;
        if self.strips.list != list {
            // Places in the other layout mean nothing here.
            self.strips.places.clear();
            self.strips.list = list;
        }
        let mut order = arrange(
            strips.iter().map(|s| s.id.clone()).collect(),
            &self.saved_order(),
        );
        let mut sizes: HashMap<String, f32> =
            strips.iter().map(|s| (s.id.clone(), s.width)).collect();
        let room = space.width - space.beside;
        let last = end.id.clone();
        if !list {
            // The end keeps its width, and stands in the last row.
            let widths: Vec<f32> = order.iter().map(|id| sizes[id]).collect();
            let scale = space.size.scale(&widths, room - end.width - GAP);
            for size in sizes.values_mut() {
                *size = (*size * scale).floor();
            }
        }
        sizes.insert(end.id.clone(), end.width);
        let height = dp(self.strips.scroll.bounds().size.height);
        let height = if height > 0.0 { height } else { 372.0 };
        // The end stands behind whatever the order is.
        let widths = |order: &[String]| -> Vec<f32> {
            order.iter().chain([&last]).map(|id| sizes[id]).collect()
        };
        let rows = flow(&widths(&order), room).last().map_or(1, |at| at.1 + 1);
        let (tall, pitch) = row_height(rows, height, space.size.tall());
        self.strips.tall = tall;
        let place = |order: &[String]| -> Vec<(f32, f32)> {
            let sizes = widths(order);
            if list {
                let mut y = 0.0;
                return sizes
                    .iter()
                    .map(|size| {
                        let at = (0.0, y);
                        y += size + GAP;
                        at
                    })
                    .collect();
            }
            flow(&sizes, room)
                .into_iter()
                .map(|(x, row)| (x, row as f32 * pitch))
                .collect()
        };

        let mut held = None;
        if let Some(Drag::Strip(drag)) = &mut self.drag
            && drag.held
            && order.contains(&drag.id)
        {
            self.animating |= self.strips.scroll_at_edge(drag.at, dt);
            let pointer = self.strips.pointer(drag.at);
            let at = (
                if list { 0.0 } else { pointer.0 - drag.grip.0 },
                pointer.1 - drag.grip.1,
            );
            order.retain(|id| *id != drag.id);
            let with = |slot: usize| {
                let mut order = order.clone();
                order.insert(slot, drag.id.clone());
                order
            };
            let slot = nearest_slot(at, order.len(), |slot| place(&with(slot))[slot]);
            order = with(slot);
            drag.order.clone_from(&order);
            held = Some((drag.id.clone(), at));
        }
        self.strips.order.clone_from(&order);
        let places = place(&order);
        // All of it as one block, and what is beside it right there.
        let block = places
            .iter()
            .zip(widths(&order))
            .map(|(at, width)| at.0 + width)
            .fold(0.0, f32::max);
        let start = if list {
            0.0
        } else {
            ((space.width - space.beside - block) * space.align).max(0.0)
        };
        let left = if space.beside_left { space.beside } else { 0.0 };
        let moved = &mut self.strips;
        if (moved.width - space.width).abs() > 0.5 {
            // A window that is resized takes all of it along at once.
            moved.shift = Spring::new(start + left);
            moved.width = space.width;
        }
        self.animating |= moved.shift.advance(start + left, 20.0, dt);
        let shift = moved.shift.at;
        // It keeps to the strips, so a new one never stands under it.
        moved.beside = if space.beside_left {
            shift - left
        } else {
            shift + block + GAP
        };
        order.push(last);
        self.strips.places.retain(|id, _| sizes.contains_key(id));
        self.strips.lift.retain(|id, _| sizes.contains_key(id));

        let all = strips.into_iter().chain([end]);
        let mut elements: HashMap<String, AnyElement> = all.map(|s| (s.id, s.element)).collect();
        let lowest = order.last().map_or(0.0, |id| sizes[id]);
        let bottom = places.last().map_or(0.0, |at| at.1) + if list { lowest } else { tall };
        self.strips.height = bottom.min(height);
        let down = if list {
            0.0
        } else {
            ((height - bottom) * 0.5).max(0.0)
        };
        let moved = &mut self.strips;
        if (moved.room - height).abs() > 0.5 {
            moved.down = Spring::new(down);
            moved.room = height;
        }
        self.animating |= moved.down.advance(down, 20.0, dt);
        let down = moved.down.at;
        // One that is up is not see-through.
        let under = self.palette().dialog_bg;
        let mut area = div().relative().w_full().h(px(down + bottom)).flex_none();
        for (id, (x, y)) in order.into_iter().zip(places) {
            let Some(element) = elements.remove(&id) else {
                continue;
            };
            let at = self
                .strips
                .places
                .entry(id.clone())
                .or_insert_with(|| (Spring::new(x), Spring::new(y)));
            let lift = self.strips.lift.entry(id.clone()).or_default();
            if let Some((_, (x, y))) = held.as_ref().filter(|(held, _)| *held == id) {
                *at = (Spring::new(*x), Spring::new(*y));
                self.animating |= lift.advance(1.0, 26.0, dt);
            } else {
                self.animating |= at.0.advance(x, 20.0, dt);
                self.animating |= at.1.advance(y, 20.0, dt);
                self.animating |= lift.advance(0.0, 20.0, dt);
            }
            let up = lift.at.clamp(0.0, 1.0);
            let size = px(sizes[&id]);
            let strip = div()
                .absolute()
                .left(px(at.0.at + shift))
                .top(px(at.1.at + down))
                .map(|el| {
                    if list {
                        el.w_full().h(size)
                    } else {
                        el.w(size).h(px(tall))
                    }
                })
                .rounded(px(12.0))
                .when(up > 0.01, |el| {
                    el.bg(under.opacity(up)).shadow(vec![gpui::BoxShadow {
                        color: gpui::black().opacity(0.45 * up),
                        offset: gpui::point(px(0.0), px(8.0 * up)),
                        blur_radius: px(28.0 * up),
                        spread_radius: px(0.0),
                        inset: false,
                    }])
                })
                .child(element);
            // One that is up is drawn over its neighbours.
            area = if up > 0.01 {
                area.child(deferred(strip))
            } else {
                area.child(strip)
            };
        }
        div()
            .id("strips")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.strips.scroll)
            .child(area)
    }
}

impl Strips {
    /// How high the mixer is, once it was drawn. A list has less of it: the
    /// names of its columns take `head`.
    pub fn space(&self, head: f32) -> Option<f32> {
        let room = self.room + if self.list { head } else { 0.0 };
        (self.room > 0.0).then_some(room)
    }

    /// Where the first row starts.
    pub fn down(&self) -> f32 {
        self.down.at
    }

    /// The pointer's place among the strips, however far they are scrolled.
    fn pointer(&self, position: Point<Pixels>) -> (f32, f32) {
        let at = position - self.scroll.bounds().origin - self.scroll.offset();
        (dp(at.x) - self.shift.at, dp(at.y) - self.down.at)
    }

    fn scroll_at_edge(&self, at: Point<Pixels>, dt: f32) -> bool {
        let bounds = self.scroll.bounds();
        let near = |distance: f32| ((EDGE - distance) / EDGE).clamp(0.0, 1.0);
        let speed = near(dp(at.y - bounds.top())) - near(dp(bounds.bottom() - at.y));
        let mut offset = self.scroll.offset();
        let room = dp(self.scroll.max_offset().y).abs();
        let to = (dp(offset.y) + speed * EDGE_SPEED * dt).clamp(-room, 0.0);
        let moves = (to - dp(offset.y)).abs() > 0.01;
        if moves {
            offset.y = px(to);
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
    fn strips_without_room_go_on_below() {
        let widths = [138.0, 138.0, 138.0, 44.0];
        assert_eq!(
            flow(&widths, 500.0),
            [(0.0, 0), (146.0, 0), (292.0, 0), (438.0, 0)]
        );
        assert_eq!(
            flow(&widths, 430.0),
            [(0.0, 0), (146.0, 0), (292.0, 0), (0.0, 1)]
        );
        // One that is wider than the room still has a row.
        assert_eq!(flow(&[190.0, 190.0], 100.0), [(0.0, 0), (0.0, 1)]);
    }

    #[test]
    fn strips_that_would_be_out_of_sight_do_not_fit() {
        let fit = |count: usize, room| all_fit(&vec![138.0; count], room);
        assert!(fit(4, (650.0, 490.0)));
        // Six need a second row, for which this is too low.
        assert!(!fit(6, (650.0, 490.0)));
        assert!(fit(6, (650.0, 600.0)));
        assert!(fit(6, (1100.0, 300.0)));
        assert!(fit(0, (650.0, 490.0)));
    }

    #[test]
    fn rows_fill_the_height_and_none_is_cut_off() {
        let height = |rows, room| row_height(rows, room, 372.0);
        assert_eq!(height(1, 900.0), (372.0, 380.0));
        assert_eq!(height(1, 300.0), (300.0, 308.0));
        assert_eq!(height(2, 600.0), (296.0, 304.0));
        // Two of three rows show, and the third starts below the window.
        assert_eq!(height(3, 580.0), (286.0, 294.0));
        assert_eq!(height(2, 440.0), (372.0, 448.0));
    }

    #[test]
    fn strips_fill_the_width_in_as_few_rows_as_they_can() {
        let rows = |count: usize, scale: f32, room: f32| {
            let widths = vec![(138.0 * scale).floor(); count];
            flow(&widths, room).last().unwrap().1 + 1
        };
        for count in 1..14 {
            for room in (320..2400).step_by(90) {
                let room = room as f32;
                let scale = StripSize::Fit.scale(&vec![138.0; count], room);
                assert!((FIT.0..=FIT.1).contains(&scale));
                assert_eq!(rows(count, scale, room), rows(count, FIT.0, room));
                // The next size up would be too wide, or there is none.
                let next = scale + 0.03;
                assert!(next > FIT.1 || rows(count, next, room) > rows(count, scale, room));
            }
        }
        assert_eq!(StripSize::Medium.scale(&[138.0; 9], 300.0), 1.0);
    }

    #[test]
    fn a_held_strip_takes_the_nearest_place() {
        let places = [(0.0, 0.0), (146.0, 0.0), (0.0, 300.0), (146.0, 300.0)];
        let nearest = |x, y| nearest_slot((x, y), 3, |slot| places[slot]);
        assert_eq!(nearest(60.0, 10.0), 0);
        assert_eq!(nearest(80.0, 10.0), 1);
        assert_eq!(nearest(-40.0, 190.0), 2);
        assert_eq!(nearest(900.0, 900.0), 3);
    }
}
