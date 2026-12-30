//! How the community presets are drawn: a page like the others, with a flat
//! list of presets, the one that is looked at beside it (or in its place in a
//! narrow window), and the form to share one's own. Hairlines part things;
//! only what is under the pointer or chosen has a ground, as in the Mixer.
//!
//! Everything that can be used is a [`Stop`], so the Tab key goes through it
//! in the order it is drawn.

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, Context, Div, ExternalPaths, FontWeight, Hsla, MouseButton, ScrollStrategy,
    SharedString, Stateful, Window, canvas, div, point, prelude::*, transparent_black,
    uniform_list,
};
use serde_json::{Value, json};
use yap_community::package::{License, MOST_ABOUT, SEARCH_PLACE, TAGS, TONE_POINTS};
use yap_community::service::{Card, Need, REASONS, SORTS, Status};

use crate::app::{EditTarget, YapApp};
use crate::chain_types::{EffectConfig, EffectKind};
use crate::community::{
    Community, Field, Filter, GRID, LEAVE, Opened, Place, Question, Source, Stop,
};
use crate::community_api::Backend;
use crate::effects::{effect_icon, effect_name, effect_summary};
use crate::eq_canvas::{draw_line, fill_shape};
use crate::icons::icon;
use crate::menu::{BUILT_INS, MenuKind};
use crate::motion::{self, ease_out};
use crate::scale::{dense, px};
use crate::theme::Palette;
use crate::theme_page::thousands;
use crate::ui::{Tip, accent_button, button, icon_button, id, quiet, source_link, text, title};

/// How tall a preset is among others below each other and beside each other,
/// and the least width it needs.
const ROW: (f32, f32) = (58.0, 330.0);
const TILE: (f32, f32) = (152.0, 214.0);
/// The preset beside the list, and the scrolling area it is in.
const SIDE: f32 = 340.0;
const SIDE_AREA: &str = crate::community::SIDE_AREA;
/// Lists and forms are no wider, so what belongs together stays together.
const COLUMN: f32 = 880.0;

/// Where no change to the tone is, from the top: filters mostly take away.
const FLAT: f32 = 0.3;

/// Who runs the sign-in, and what they do with an email.
const SIGN_IN_BY: &str = "https://workos.com/legal/privacy";

/// One of the theme's colors for a name, always the same one.
fn color_of(name: &str, p: Palette) -> Hsla {
    let sum = name.bytes().fold(7u32, |sum, byte| {
        sum.wrapping_mul(31).wrapping_add(byte.into())
    });
    p.band((sum >> 3) as usize)
}

/// The icon and name of an effect by what the preset format calls it.
fn kind_of(kind: &str) -> (&'static str, &'static str) {
    let kind = serde_json::from_value::<EffectKind>(json!(kind)).unwrap_or(EffectKind::Plugin);
    BUILT_INS
        .iter()
        .find(|built_in| built_in.0 == kind)
        .map_or(("icons/plugin.svg", "Plugin"), |b| (b.3, b.1))
}

fn time_ago(then: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as u64);
    let days = now.saturating_sub(then) / 86_400_000;
    match days {
        0 => "today".into(),
        1 => "yesterday".into(),
        2..31 => format!("{days} days ago"),
        31..61 => "a month ago".into(),
        61..365 => format!("{} months ago", days / 30),
        _ => "over a year ago".into(),
    }
}

fn status_name(status: Status) -> &'static str {
    match status {
        Status::Draft => "Draft",
        Status::Live => "In the list",
        Status::Held => "Waiting",
        Status::Removed => "Taken down",
    }
}

fn license_page(license: License) -> &'static str {
    match license {
        License::Zero => "https://creativecommons.org/publicdomain/zero/1.0/",
        License::By => "https://creativecommons.org/licenses/by/4.0/",
    }
}

/// What the filters do to the tone, as a line. `filled` shows more of it, where
/// there is only one.
fn tone_picture(tone: &[i8], color: Hsla, filled: bool) -> impl IntoElement + use<> {
    let tone: Vec<f32> = tone
        .iter()
        .take(TONE_POINTS)
        .map(|db| f32::from(*db))
        .collect();
    // They are whole decibels, which would show as steps.
    let tone: Vec<f32> = (0..tone.len())
        .map(|at| {
            let near = &tone[at.saturating_sub(2)..(at + 3).min(tone.len())];
            near.iter().sum::<f32>() / near.len() as f32
        })
        .collect();
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            if tone.len() < 2 {
                return;
            }
            let (width, height) = (bounds.size.width, bounds.size.height);
            let points: Vec<_> = tone
                .iter()
                .enumerate()
                .map(|(index, db)| {
                    let along = index as f32 / (tone.len() - 1) as f32;
                    let up = FLAT - (db / 45.0).clamp(-0.66, 0.28);
                    point(
                        bounds.origin.x + width * along,
                        bounds.origin.y + height * up,
                    )
                })
                .collect();
            let flat = bounds.origin.y + height * FLAT;
            let mut shape = points.clone();
            shape.push(point(bounds.right(), flat));
            shape.push(point(bounds.left(), flat));
            if filled {
                fill_shape(&shape, color.opacity(0.10), window);
            }
            draw_line(&points, 1.6, color, window);
        },
    )
    .size_full()
}

fn avatar(handle: &str, size: f32, p: Palette) -> Div {
    let first = handle.chars().next().unwrap_or('?').to_uppercase();
    div()
        .size(px(size))
        .flex_none()
        .rounded_full()
        .bg(color_of(handle, p))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size * 0.55))
        .text_color(p.on_accent)
        .font_weight(FontWeight::SEMIBOLD)
        .child(SharedString::from(first.to_string()))
}

/// A hairline, in place of boxes around things.
fn line(p: Palette) -> Div {
    div().flex_none().h(px(1.0)).bg(p.rail.opacity(0.6))
}

fn upright_line(p: Palette) -> Div {
    div()
        .flex_none()
        .w(px(1.0))
        .h_full()
        .bg(p.rail.opacity(0.6))
}

/// The hairline under one of several entries.
fn line_below(p: Palette) -> Div {
    line(p).absolute().bottom_0().left(px(12.0)).right(px(12.0))
}

/// Shows where the Tab key is.
fn focus_mark(p: Palette) -> Div {
    div()
        .absolute()
        .bottom(px(3.0))
        .left(px(9.0))
        .right(px(9.0))
        .h(px(2.0))
        .rounded_full()
        .bg(p.text_primary)
}

fn needs_label(preset: &Card) -> Option<String> {
    match preset.needs.len() {
        0 => None,
        1 => Some("1 plugin".into()),
        count => Some(format!("{count} plugins")),
    }
}

fn heading(label: &'static str, p: Palette) -> Div {
    text(label, 11.0, p.text_tertiary).font_weight(FontWeight::SEMIBOLD)
}

fn note(says: impl Into<SharedString>, p: Palette) -> Div {
    text(says, 13.0, p.text_secondary).text_center()
}

impl YapApp {
    fn hub(&self) -> &Community {
        self.community.as_ref().expect("the page is shown")
    }

    /// Makes an element something the Tab key goes to; `act` is what Enter
    /// does on it. The mark on it is there only for the keyboard.
    fn stop(
        &self,
        element: Stateful<Div>,
        key: impl Into<String>,
        field: bool,
        p: Palette,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let (hub, key) = (self.hub(), key.into());
        let focused = hub.focus.as_ref() == Some(&key);
        hub.stops.borrow_mut().push(Stop {
            key,
            field,
            act: Rc::new(act),
        });
        if !focused {
            return element.relative();
        }
        let reveal = hub.reveal.clone();
        let area = self.scrolls.get(SIDE_AREA).cloned();
        element
            .relative()
            .child(
                canvas(
                    move |bounds, window, _| {
                        let Some(area) = area.filter(|_| reveal.take()) else {
                            return;
                        };
                        let seen = area.bounds();
                        let inside = bounds.left() >= seen.left() && bounds.right() <= seen.right();
                        let mut offset = area.offset();
                        if inside && bounds.bottom() > seen.bottom() {
                            offset.y -= bounds.bottom() - seen.bottom() + px(8.0);
                        } else if inside && bounds.top() < seen.top() {
                            offset.y += seen.top() - bounds.top() + px(8.0);
                        } else {
                            return;
                        }
                        area.set_offset(offset);
                        window.request_animation_frame();
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .when(!field, |el| el.child(focus_mark(p)))
    }

    /// The mark of the Tab key on the way back, which the title bar draws.
    pub fn community_leave_mark(&self, p: Palette) -> Option<Div> {
        let community = self.community.as_ref()?;
        let on = self.community_shown() && community.focus.as_deref() == Some(LEAVE);
        on.then(|| focus_mark(p))
    }

    /// A [`Self::stop`] that a click uses as well.
    fn press(
        &self,
        element: Stateful<Div>,
        key: impl Into<String>,
        cx: &mut Context<Self>,
        p: Palette,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + Clone + 'static,
    ) -> Stateful<Div> {
        let click = act.clone();
        self.stop(element, key, false, p, act)
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                if let Some(community) = &mut this.community {
                    community.focus = None;
                }
                click(this, window, cx);
                cx.notify();
            }))
    }

    /// A button that opens a menu.
    fn community_picker(
        &self,
        key: &'static str,
        kind: MenuKind,
        glyph: Option<&'static str>,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Stateful<Div> {
        let open = self.menu.as_ref().is_some_and(|menu| menu.anchor == key);
        let picker = self
            .picker(key, kind.clone(), glyph, label, cx, p)
            .when(!open, |el| el.bg(transparent_black()));
        self.stop(picker, key, false, p, move |this, window, _| {
            this.open_menu(kind.clone(), key, window);
        })
    }

    /// A line to type in. `tall` lets it wrap.
    fn community_field(
        &self,
        field: Field,
        value: &str,
        hint: impl Into<SharedString>,
        tall: bool,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Stateful<Div> {
        let hint: SharedString = hint.into();
        let typing = self.typing(&EditTarget::Community(field));
        let caret = div().flex_none().w(px(1.5)).h(px(16.0)).bg(p.accent);
        let line_of_text = match typing {
            Some((typed, _)) if typed.is_empty() => div()
                .flex()
                .items_center()
                .child(caret)
                .child(text(hint, 13.0, p.text_tertiary).truncate()),
            Some((typed, selected)) if tall => {
                let content = div()
                    .rounded(px(3.0))
                    .when(selected, |el| el.bg(p.accent.opacity(0.35)))
                    .child(SharedString::from(format!("{typed}▏")));
                div().text_size(px(13.0)).child(content)
            }
            // The end of a long line is where one types.
            Some(line) => div()
                .flex()
                .justify_end()
                .overflow_hidden()
                .child(Self::typed_line(line, 13.0, p).flex_none())
                .map(|el| {
                    if value.chars().count() < 24 {
                        el.justify_start()
                    } else {
                        el
                    }
                }),
            None if value.is_empty() => text(hint, 13.0, p.text_tertiary).truncate(),
            None if tall => text(value.to_owned(), 13.0, p.text_primary),
            None => text(value.to_owned(), 13.0, p.text_primary).truncate(),
        };
        let key = format!("field {field:?}");
        let focused = self.typing(&EditTarget::Community(field)).is_some();
        let element = div()
            .id(id(key.clone()))
            .min_h(px(34.0))
            .px_3()
            .rounded_t(px(8.0))
            .hover(move |s| s.bg(p.quiet_hover_bg))
            .cursor_text()
            .flex()
            .gap_2()
            .map(|el| {
                if tall {
                    el.items_start().py_2().min_h(px(64.0))
                } else {
                    el.items_center()
                }
            })
            .when(field == Field::Query, |el| {
                el.child(icon("icons/search.svg", px(14.0), p.text_secondary))
            })
            .child(line_of_text.flex_1().min_w_0())
            // What is typed stands on a line instead of in a box.
            .child(
                line(p)
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .when(focused, |el| el.bg(p.accent)),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(community) = &mut this.community {
                    community.focus = Some(format!("field {field:?}"));
                }
                this.edit_community(field, window);
                cx.notify();
            }));
        self.stop(element, key, true, p, move |this, window, _| {
            this.edit_community(field, window);
        })
    }

    // ---- The page ----

    pub fn render_community(&mut self, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        self.ready_community();
        let hub = self.hub();
        {
            let mut stops = hub.stops.borrow_mut();
            stops.clear();
            // It is drawn in the title bar.
            stops.push(Stop {
                key: LEAVE.into(),
                field: false,
                act: Rc::new(|this, _, _| this.go_back()),
            });
        }
        let (place, open) = (hub.place, hub.open.is_some());
        let wide = !self.compact;
        let room = self.width - 24.0;
        let page = div()
            .id("community")
            .size_full()
            .px_3()
            .pb_2()
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(p.accent.opacity(0.06)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.open_package(paths.paths());
                cx.notify();
            }))
            .flex()
            .flex_col()
            .gap_1();
        // A narrow window shows one thing at a time.
        if open && !wide && place != Place::Share {
            return page
                .child(self.render_opened(false, cx, p))
                .into_any_element();
        }
        let bar = self.render_community_bar(wide, cx, p);
        let page = page.child(bar);
        if place == Place::Share {
            let share = self.render_share(wide, cx, p);
            return page
                .child(line(p))
                .child(div().flex_1().min_h_0().child(share))
                .into_any_element();
        }
        let main = if open { room - SIDE - 25.0 } else { room };
        let filters = (place == Place::Browse).then(|| self.render_filters(wide, cx, p));
        let main = match place {
            Place::Browse => self.render_browse(main, cx, p),
            _ => self.render_mine(cx, p),
        };
        let side = open.then(|| self.render_opened(true, cx, p));
        page.children(filters)
            .child(line(p))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap_3()
                    .child(div().flex_1().min_w_0().h_full().child(main))
                    .when(open, |el| el.child(upright_line(p)))
                    .children(side),
            )
            .into_any_element()
    }

    /// The three parts of the page, and what finds a preset in a wide window.
    fn render_community_bar(&mut self, wide: bool, cx: &mut Context<Self>, p: Palette) -> Div {
        let place = self.hub().place;
        let places = Place::ALL.map(|(to, name)| {
            let on = place == to;
            let ink = if on { p.accent } else { p.text_secondary };
            let word = quiet(id(format!("community {name}")), p)
                .px_3()
                .flex_none()
                .child(text(name, 13.0, ink).when(on, |el| el.font_weight(FontWeight::SEMIBOLD)));
            self.press(word, format!("place {name}"), cx, p, move |this, _, cx| {
                this.show_place(to, cx);
            })
        });
        let label = self.hub().label().map(|(label, tip)| {
            div()
                .id("community-label")
                .flex_none()
                .px_2()
                .child(text(label, 12.0, p.amber))
                .tooltip(move |_, cx| cx.new(|_| Tip(tip.into(), p)).into())
        });
        let search = (wide && place == Place::Browse).then(|| {
            [
                self.render_search_line(cx, p).w(px(300.0)),
                self.render_view(cx, p),
            ]
        });
        let open = icon_button("community-file", "icons/folder.svg", p.text_secondary, p).tooltip(
            move |_, cx| {
                cx.new(|_| Tip("Open a preset someone sent you".into(), p))
                    .into()
            },
        );
        let open = self.press(open, "file", cx, p, |this, _, cx| this.choose_package(cx));
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .children(places)
            .children(label)
            .child(div().flex_1())
            .children(search.into_iter().flatten())
            .child(open)
    }

    fn render_search_line(&self, cx: &mut Context<Self>, p: Palette) -> Stateful<Div> {
        let hub = self.hub();
        self.community_field(
            Field::Query,
            &hub.filter.query,
            "Search presets",
            false,
            cx,
            p,
        )
    }

    /// The order of the list, and whether presets with plugins are in it.
    fn render_view(&self, cx: &mut Context<Self>, p: Palette) -> Stateful<Div> {
        let filter = &self.hub().filter;
        let (sort, chosen) = (SORTS[filter.sort].1, filter.plugins.is_some());
        self.community_picker(
            "community-view",
            MenuKind::CommunityView,
            Some("icons/sort.svg"),
            sort,
            cx,
            p,
        )
        .when(chosen, |el| el.text_color(p.accent))
    }

    /// The tags as words where there is room for them, or as a menu beside the
    /// search; and how many presets there are.
    fn render_filters(&self, wide: bool, cx: &mut Context<Self>, p: Palette) -> Div {
        let hub = self.hub();
        let filter = &hub.filter;
        let waiting = hub.is_looking();
        let problem = hub.problem.is_some() && !hub.page.presets.is_empty();
        let count = match (hub.page.presets.len(), hub.page.total) {
            (0, _) if waiting => "Looking…".to_owned(),
            (0, _) if hub.problem.is_some() || hub.is_paused() => String::new(),
            _ if problem => {
                let again = hub.client.rest.words().unwrap_or_default();
                format!("No answer. {again}").trim_end().to_owned()
            }
            (shown, _) if hub.is_full() => {
                format!(
                    "The first {}. Search to find others.",
                    thousands(shown as u64)
                )
            }
            (_, 1) if !hub.page.more => "1 preset".into(),
            (_, total) if hub.page.more => format!("{total}+ presets"),
            (_, total) => format!("{total} presets"),
        };
        let narrow = filter.is_narrow();
        let further = (hub.is_paused() && !hub.page.presets.is_empty()).then(|| {
            let further = quiet("community-further", p)
                .h(px(26.0))
                .px_2()
                .flex_none()
                .child(text("Look further", 11.5, p.accent));
            self.press(further, "further", cx, p, |this, _, cx| {
                this.look_further(cx)
            })
        });
        let speaks = narrow || problem || further.is_some() || hub.is_full();
        let clear = narrow.then(|| {
            let clear = quiet("community-clear", p)
                .h(px(26.0))
                .px_2()
                .flex_none()
                .child(text("Show all", 11.5, p.accent));
            self.press(clear, "clear", cx, p, |this, _, _| {
                this.edit = None;
                this.filter_community(|filter| {
                    *filter = Filter {
                        sort: filter.sort,
                        ..Filter::default()
                    }
                });
            })
        });
        let by = filter.creator.as_ref().map(|creator| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.0))
                .child(avatar(creator, 15.0, p))
                .child(text(creator.clone(), 11.5, p.text_secondary))
        });
        let status = div()
            .flex_none()
            .h(px(26.0))
            .pl_3()
            .flex()
            .items_center()
            .gap_2()
            .children(by)
            .child(text(count, 11.5, p.text_tertiary))
            .children(further)
            .children(clear);
        if !wide {
            let tag = self
                .community_picker(
                    "community-tag",
                    MenuKind::CommunityTag,
                    None,
                    filter.tag.unwrap_or("Any tag"),
                    cx,
                    p,
                )
                .px_2()
                .when(filter.tag.is_some(), |el| el.text_color(p.accent));
            let search = self.render_search_line(cx, p).flex_1().min_w_0();
            return div()
                .flex_none()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(search)
                        .child(tag)
                        .child(self.render_view(cx, p).px_2()),
                )
                // Without a filter there is nothing to say about the list.
                .when(speaks, |el| el.child(status));
        }
        let tags = TAGS.map(|tag| {
            self.render_tag(
                tag,
                filter.tag == Some(tag),
                "tag",
                cx,
                p,
                move |this, _, _| {
                    this.filter_community(|filter| {
                        filter.tag = (filter.tag != Some(tag)).then_some(tag);
                    });
                },
            )
        });
        div()
            .flex_none()
            .pl_1()
            .flex()
            .child(div().flex_1().min_w_0().flex().flex_wrap().children(tags))
            .child(status)
    }

    fn render_tag(
        &self,
        tag: &'static str,
        on: bool,
        key: &str,
        cx: &mut Context<Self>,
        p: Palette,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + Clone + 'static,
    ) -> Stateful<Div> {
        let key = format!("{key} {tag}");
        let ink = if on { p.accent } else { p.text_secondary };
        let word = quiet(id(key.clone()), p)
            .h(px(26.0))
            .px_2()
            .flex_none()
            .child(text(tag, 11.5, ink).when(on, |el| el.font_weight(FontWeight::SEMIBOLD)));
        self.press(word, key, cx, p, act)
    }

    /// What is being tried, with the way back. Above the footer on every page.
    pub fn render_trial(&self, cx: &mut Context<Self>, p: Palette) -> Option<Div> {
        let trial = self.trial.as_ref()?;
        let keep =
            quiet("keep-trial", p)
                .px_3()
                .flex_none()
                .child(text("Keep", 12.5, p.text_primary));
        let back = button("end-trial", p).child("Go back");
        let (keep, back) = if self.community_shown() {
            (
                self.press(keep, "keep-trial", cx, p, |this, _, _| this.keep_trial()),
                self.press(back, "end-trial", cx, p, |this, _, cx| this.end_trial(cx)),
            )
        } else {
            (
                keep.on_click(cx.listener(|this, _, _, cx| {
                    this.keep_trial();
                    cx.notify();
                })),
                back.on_click(cx.listener(|this, _, _, cx| {
                    this.end_trial(cx);
                    cx.notify();
                })),
            )
        };
        Some(
            div()
                .flex_none()
                .relative()
                .mx_3()
                .pl_3()
                .min_h(px(42.0))
                .flex()
                .items_center()
                .gap_2()
                .child(line(p).absolute().top_0().left_0().right_0())
                .child(div().size(px(7.0)).flex_none().rounded_full().bg(p.accent))
                .child(
                    text(
                        format!("Trying “{}” on your mic", trial.title),
                        12.5,
                        p.text_primary,
                    )
                    .flex_1()
                    .min_w_0()
                    .truncate(),
                )
                .child(keep)
                .child(back),
        )
    }

    // ---- Browsing ----

    fn render_browse(&mut self, width: f32, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        let hub = self.hub();
        let waiting = hub.is_looking();
        let (count, more) = (hub.page.presets.len(), hub.page.next.is_some());
        let listed = self.compact || dense() || width < 2.0 * TILE.1;
        let least = if listed { ROW.1 } else { TILE.1 };
        let columns = ((width / least).floor() as usize).max(1);
        // With other columns a preset is in another row: the chosen one stays in sight.
        if hub.columns.replace(columns) != columns && count > 0 {
            hub.scroll
                .scroll_to_item(hub.index / columns, ScrollStrategy::Nearest);
        }
        let empty = || {
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
        };
        match hub.problem.clone() {
            Some(problem) if count == 0 => {
                let again = button("community-again", p).child("Try again");
                let again = self.press(again, "again", cx, p, |this, _, cx| {
                    this.retry_community(cx)
                });
                let when = hub.client.rest.words();
                empty()
                    .child(
                        note(problem, p)
                            .children(when.map(|when| text(when, 11.5, p.text_tertiary))),
                    )
                    .child(again)
                    .into_any_element()
            }
            _ if count == 0 && waiting => {
                Self::render_placeholders(columns, listed, p).into_any_element()
            }
            _ if count == 0 && hub.is_paused() => {
                let further = button("community-further", p).child("Look further");
                let further = self.press(further, "further", cx, p, |this, _, cx| {
                    this.look_further(cx)
                });
                empty()
                    .child(note(
                        "Nothing so far, but there are more to look through.",
                        p,
                    ))
                    .child(further)
                    .into_any_element()
            }
            _ if count == 0 => empty()
                .child(icon("icons/search.svg", px(26.0), p.text_tertiary))
                .child(note("No preset matches that.", p))
                .into_any_element(),
            _ => self.render_grid(count, columns, listed, more, cx, p),
        }
    }

    /// Where the presets will be.
    fn render_placeholders(columns: usize, listed: bool, p: Palette) -> impl IntoElement + use<> {
        let bar = move |width: f32| {
            div()
                .w(px(width))
                .h(px(8.0))
                .rounded_full()
                .bg(p.rail.opacity(0.5))
        };
        let height = if listed { ROW.0 } else { TILE.0 };
        let entry = move |_| {
            div()
                .flex_1()
                .h(px(height))
                .px_3()
                .pb_3()
                .flex()
                .flex_col()
                .justify_end()
                .gap_2()
                .child(bar(110.0))
                .child(bar(70.0))
        };
        let row = move |_| {
            div()
                .relative()
                .flex()
                .children((0..columns).map(entry))
                .child(line_below(p))
        };
        div()
            .size_full()
            .overflow_hidden()
            .children((0..14).map(row))
    }

    /// Only the rows on screen are made, however long the list is, and the
    /// next page is asked for before its end is reached.
    fn render_grid(
        &mut self,
        count: usize,
        columns: usize,
        listed: bool,
        more: bool,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> AnyElement {
        let hub = self.hub();
        let scroll = hub.scroll.clone();
        // The whole grid is one stop: the arrow keys move inside it.
        hub.stops.borrow_mut().push(Stop {
            key: GRID.into(),
            field: false,
            act: Rc::new(|_, _, _| {}),
        });
        let rows = count.div_ceil(columns);
        uniform_list(
            "community-rows",
            rows,
            cx.processor(move |this, range: Range<usize>, window: &mut Window, cx| {
                if more && range.end + 2 >= rows {
                    this.more_community(cx);
                }
                let rows: Vec<AnyElement> = range
                    .map(|row| this.render_grid_row(row, columns, listed, cx, p))
                    .collect();
                // These are drawn after the page asked for its next frame.
                if this.animating {
                    window.request_animation_frame();
                }
                rows
            }),
        )
        .size_full()
        .track_scroll(&scroll)
        .into_any_element()
    }

    fn render_grid_row(
        &mut self,
        row: usize,
        columns: usize,
        listed: bool,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> AnyElement {
        let mut entries = div().relative().w_full().flex();
        for index in row * columns..(row + 1) * columns {
            let Some(preset) = self.hub().page.presets.get(index).cloned() else {
                entries = entries.child(div().flex_1());
                continue;
            };
            entries = entries.child(self.render_entry(index, preset, listed, cx, p));
        }
        entries.child(line_below(p)).into_any_element()
    }

    /// One preset of the list.
    fn render_entry(
        &mut self,
        index: usize,
        preset: Card,
        listed: bool,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let hub = self.hub();
        let open = hub.open.as_ref().is_some_and(|o| o.card.id == preset.id);
        let focused = hub.focus.as_deref() == Some(GRID) && hub.index == index;
        let plugins = needs_label(&preset).map(|label| {
            let ink = if hub.has_all(&preset) {
                p.text_tertiary
            } else {
                p.amber
            };
            text(label, 11.0, ink).flex_none()
        });
        let adds = (preset.adds > 0).then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.0))
                .child(icon("icons/plus.svg", px(8.0), p.text_tertiary))
                .child(text(thousands(preset.adds), 11.0, p.text_tertiary))
        });
        // The first ones of a list come in one after the other.
        let age = if motion::on() {
            hub.arrived.elapsed().as_secs_f32() - index.min(12) as f32 * 0.012
        } else {
            1.0
        };
        self.animating |= age < 0.18;
        let content = if listed {
            let right = div()
                .flex()
                .flex_none()
                .flex_col()
                .items_end()
                .gap(px(4.0))
                .children(adds)
                .children(plugins);
            Self::entry_row(&preset, open || focused, right, p)
        } else {
            Self::entry_tile(&preset, open || focused, adds, plugins, p)
        };
        content
            .id(id(format!("card {}", preset.id)))
            .relative()
            .flex_1()
            .min_w_0()
            .opacity(ease_out(age / 0.18))
            .rounded(px(12.0))
            .cursor_pointer()
            .map(|el| {
                if open || focused {
                    el.bg(p.card_bg)
                } else {
                    el.hover(move |s| s.bg(p.card_bg))
                }
            })
            .when(focused, |el| {
                el.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left(px(12.0))
                        .right(px(12.0))
                        .h(px(2.0))
                        .rounded_full()
                        .bg(p.text_primary),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(community) = &mut this.community {
                    community.index = index;
                    community.focus = None;
                }
                this.open_card(preset.clone(), cx);
                cx.notify();
            }))
    }

    /// Who made a preset, and what it is for.
    fn entry_detail(preset: &Card, p: Palette) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .child(avatar(&preset.creator, 14.0, p))
            .child(
                text(preset.creator.clone(), 11.5, p.text_secondary)
                    .min_w_0()
                    .truncate(),
            )
    }

    /// A preset in one line, for a list.
    fn entry_row(preset: &Card, on: bool, right: Div, p: Palette) -> Div {
        let ink = if on { p.accent } else { p.text_tertiary };
        div()
            .h(px(ROW.0))
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .w(px(56.0))
                    .h(px(32.0))
                    .flex_none()
                    .child(tone_picture(&preset.tone, ink, false)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(title(preset.title.clone(), 13.0, p).truncate())
                    .child(
                        Self::entry_detail(preset, p).child(
                            text(preset.tags.join(", "), 11.5, p.text_tertiary)
                                .pl_1()
                                .flex_1()
                                .min_w_0()
                                .truncate(),
                        ),
                    ),
            )
            .child(right)
    }

    /// A preset beside others, with what its effects do on top.
    fn entry_tile(
        preset: &Card,
        on: bool,
        adds: Option<Div>,
        plugins: Option<Div>,
        p: Palette,
    ) -> Div {
        const SHOWN: usize = 8;
        let ink = if on { p.accent } else { p.text_tertiary };
        let effects = preset
            .effects
            .iter()
            .take(SHOWN)
            .map(|kind| icon(kind_of(kind).0, px(12.0), p.text_tertiary));
        let beyond = preset.effects.len().saturating_sub(SHOWN);
        div()
            .h(px(TILE.0))
            .px_3()
            .pt(px(10.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .h(px(12.0))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.0))
                    .children(effects)
                    .when(beyond > 0, |el| {
                        el.child(text(format!("+{beyond}"), 10.5, p.text_tertiary))
                    }),
            )
            .child(
                div()
                    .h(px(38.0))
                    .mb(px(2.0))
                    .flex_none()
                    .child(tone_picture(&preset.tone, ink, false)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        title(preset.title.clone(), 13.0, p)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .children(adds),
            )
            .child(Self::entry_detail(preset, p))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        text(preset.tags.join(", "), 11.0, p.text_tertiary)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .children(plugins),
            )
    }

    // ---- One preset ----

    fn render_opened(&mut self, beside: bool, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        let hub = self.hub();
        let Some(open) = &hub.open else {
            return div().into_any_element();
        };
        let preset = open.card.clone();
        let own = !open.from_file && hub.handle.as_ref() == Some(&preset.creator);
        let low = self.height < 460.0;
        let ease = ease_out(motion::progress(open.at, 0.18));
        let (from_file, problem) = (open.from_file, open.problem.clone());
        let effects = Self::opened_effects(open);

        // In a narrow window the way back is in the title bar.
        let close = beside.then(|| {
            let close = icon_button("community-back", "icons/close.svg", p.text_secondary, p);
            self.press(close, "back", cx, p, |this, _, _| {
                if let Some(community) = &mut this.community {
                    community.open = None;
                    community.question = None;
                }
            })
        });
        let who = quiet("community-by", p)
            .h(px(26.0))
            .px(px(6.0))
            .ml(px(-6.0))
            .gap(px(6.0))
            .child(avatar(&preset.creator, 16.0, p))
            .child(text(
                if from_file {
                    format!("{}, says the file", preset.creator)
                } else {
                    preset.creator.clone()
                },
                12.0,
                p.text_secondary,
            ));
        let creator = preset.creator.clone();
        let who = if from_file {
            who.cursor_default()
        } else {
            self.press(who, "by", cx, p, move |this, _, _| {
                let creator = creator.clone();
                this.filter_community(|filter| filter.creator = Some(creator));
                // Where only one fits, the list takes its place.
                if this.compact
                    && let Some(community) = &mut this.community
                {
                    community.open = None;
                }
            })
        };
        let head = div()
            .flex()
            .items_start()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pt(px(6.0))
                    .child(title(preset.title.clone(), 16.0, p))
                    .child(div().flex().child(who)),
            )
            .children(close);
        let facts = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.0))
            .when(!from_file, |el| {
                let changed = time_ago(preset.updated);
                let says = match preset.adds {
                    0 => format!("Changed {changed}"),
                    1 => format!("Added once, changed {changed}"),
                    adds => format!("Added {} times, changed {changed}", thousands(adds)),
                };
                el.child(text(says, 11.5, p.text_tertiary))
            })
            .child(source_link(
                preset.license.label(),
                license_page(preset.license).into(),
                p,
            ));
        let status = own.then(|| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(text(status_name(preset.status), 12.0, p.accent).flex_none())
                .child(text(preset.note.clone(), 11.5, p.amber).flex_1().min_w_0())
        });
        let actions = self.render_actions(&preset, effects.is_some(), own, cx, p);
        let list = effects.as_ref().map(|effects| {
            div()
                .flex()
                .flex_col()
                .child(heading("Effects, in order", p).pb_1())
                .children(
                    effects
                        .iter()
                        .map(|effect| self.render_effect_line(effect, p)),
                )
        });
        let needs = (!preset.needs.is_empty()).then(|| self.render_needs(&preset.needs, cx, p));
        let more = self.render_more(own, from_file, cx, p);
        let content = div()
            .w_full()
            .max_w(px(560.0))
            .when(!beside, |el| el.mx_auto().px_3())
            .flex()
            .flex_col()
            .gap(px(10.0))
            .pb_2()
            .child(head)
            .when(!low, |el| {
                el.child(
                    div()
                        .h(px(76.0))
                        .child(tone_picture(&preset.tone, p.accent, true)),
                )
                .child(
                    div()
                        .mt(px(-6.0))
                        .flex()
                        .justify_between()
                        .child(text("20 Hz", 10.5, p.text_tertiary))
                        .child(text("Tone", 10.5, p.text_tertiary))
                        .child(text("20 kHz", 10.5, p.text_tertiary)),
                )
            })
            .children(status)
            .when(!preset.about.is_empty(), |el| {
                el.child(text(preset.about.clone(), 12.5, p.text_secondary))
            })
            .when(!preset.tags.is_empty(), |el| {
                el.child(text(preset.tags.join(", "), 11.5, p.text_tertiary))
            })
            .child(facts)
            .children(problem.map(|problem| text(problem, 12.5, p.amber)))
            .child(actions)
            .children(needs.map(|needs| div().child(line(p)).child(needs.pt(px(10.0)))))
            .children(list.map(|list| div().child(line(p)).child(list.pt(px(10.0)))))
            .child(line(p))
            .child(more);
        self.animating |= ease < 1.0;
        div()
            .map(|el| {
                if beside {
                    el.w(px(SIDE)).flex_none()
                } else {
                    el.flex_1().min_h_0().w_full()
                }
            })
            .h_full()
            .relative()
            .left(px((1.0 - ease) * 14.0))
            .opacity(ease)
            .child(self.scrolling(SIDE_AREA, |el| el.child(content)))
            .into_any_element()
    }

    /// The effects as this app reads them.
    fn opened_effects(open: &Opened) -> Option<Vec<EffectConfig>> {
        let package = open.package.as_ref()?;
        let read = |effect: &Value| serde_json::from_value(effect.clone()).ok();
        Some(package.effects.iter().filter_map(read).collect())
    }

    fn render_effect_line(&self, effect: &EffectConfig, p: Palette) -> Div {
        div()
            .h(px(30.0))
            .flex()
            .items_center()
            .gap_2()
            .when(!effect.enabled, |el| el.opacity(0.5))
            .child(icon(effect_icon(effect), px(14.0), p.text_secondary))
            .child(text(effect_name(effect), 12.5, p.text_primary).flex_none())
            .child(
                text(
                    if effect.enabled {
                        effect_summary(effect)
                    } else {
                        "Off".into()
                    },
                    11.5,
                    p.text_tertiary,
                )
                .flex_1()
                .min_w_0()
                .truncate()
                .text_right(),
            )
    }

    fn render_actions(
        &self,
        preset: &Card,
        here: bool,
        own: bool,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Div {
        let hub = self.hub();
        let busy = hub.busy;
        let column = div().flex().flex_col().gap_2();
        if hub.question == Some(Question::Try) {
            let missing: Vec<&str> = preset
                .needs
                .iter()
                .filter(|need| hub.find(&need.plugin).is_none())
                .map(|need| need.plugin.name.as_str())
                .collect();
            let effects = self.mic_chain.effects.len();
            let says = if self.trial.is_some() {
                "It takes the place of the one you are trying. Your own effects stay safe.".into()
            } else {
                format!(
                    "This replaces the {} on your mic. yap first saves them as a preset, \
                     and “Go back” brings them back.",
                    if effects == 1 {
                        "effect".to_owned()
                    } else {
                        format!("{effects} effects")
                    }
                )
            };
            let go = accent_button("try-now", p)
                .flex_1()
                .child("Replace and try");
            let go = self.press(go, "try-now", cx, p, |this, _, cx| this.try_opened(cx));
            return column
                .child(line(p))
                .child(text(says, 12.0, p.text_primary))
                .when(!missing.is_empty(), |el| {
                    el.child(text(
                        format!("Without {}, which you don't have.", missing.join(", ")),
                        12.0,
                        p.amber,
                    ))
                })
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(go)
                        .child(self.render_cancel(cx, p)),
                );
        }
        let added = hub.open.as_ref().and_then(|open| open.added.clone());
        let add = accent_button("add-preset", p)
            .flex_1()
            .when(!here || busy, |el| el.opacity(0.5))
            .child(icon("icons/plus.svg", px(12.0), p.on_accent))
            .child(if added.is_some() {
                "Add again"
            } else {
                "Add to my presets"
            });
        let add = self.press(add, "add", cx, p, |this, _, cx| this.add_opened(cx));
        let try_it = button("try-preset", p)
            .when(!here || busy, |el| el.opacity(0.5))
            .child(icon("icons/mic.svg", px(13.0), p.text_primary))
            .child("Try");
        let try_it = self.press(try_it, "try", cx, p, |this, _, _| {
            this.ask_first(Question::Try)
        });
        column
            .child(div().flex().gap_2().child(add).child(try_it))
            .children(added.map(|name| {
                text(
                    format!("It's in your presets as “{name}”."),
                    11.5,
                    p.text_secondary,
                )
            }))
            .when(own, |el| el.child(self.render_own_actions(preset, cx, p)))
    }

    fn render_cancel(&self, cx: &mut Context<Self>, p: Palette) -> Stateful<Div> {
        let cancel =
            quiet("community-cancel", p)
                .px_3()
                .child(text("Cancel", 12.5, p.text_secondary));
        self.press(cancel, "cancel", cx, p, |this, _, _| {
            if let Some(community) = &mut this.community {
                community.question = None;
            }
        })
    }

    fn ask_question(&mut self, question: Option<Question>) {
        if let Some(community) = &mut self.community {
            community.question = question;
        }
    }

    fn ask_first(&mut self, question: Question) {
        let ready = self
            .hub()
            .open
            .as_ref()
            .is_none_or(|open| open.package.is_some());
        if ready {
            self.ask_question(Some(question));
        }
    }

    fn render_own_actions(&self, preset: &Card, cx: &mut Context<Self>, p: Palette) -> Div {
        if self.hub().question == Some(Question::Delete) {
            let go = button("delete-now", p).child(text("Delete it", 12.5, p.red));
            let go = self.press(go, "delete-now", cx, p, |this, _, cx| {
                this.withdraw(true, cx);
            });
            return div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    text(
                        "Copies others added stay with them.",
                        12.0,
                        p.text_secondary,
                    )
                    .w_full(),
                )
                .child(go)
                .child(self.render_cancel(cx, p));
        }
        let small = |key: &'static str, label: &'static str, ink: Hsla| {
            quiet(key, p)
                .h(px(28.0))
                .px_2()
                .child(text(label, 12.0, ink))
        };
        let edit = small("edit-shared", "Edit", p.text_primary);
        let edit = self.press(edit, "edit", cx, p, |this, _, cx| this.edit_opened(cx));
        let hide = (preset.status == Status::Live).then(|| {
            let hide = small("hide-shared", "Make it a draft", p.text_primary);
            self.press(hide, "hide", cx, p, |this, _, cx| this.withdraw(false, cx))
        });
        let delete = small("delete-shared", "Delete", p.red);
        let delete = self.press(delete, "delete", cx, p, |this, _, _| {
            this.ask_first(Question::Delete);
        });
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .ml(px(-8.0))
            .child(edit)
            .children(hide)
            .child(delete)
    }

    /// The plugins it wants: what they are called, whether the user has them,
    /// and a web search for those missing. yap gets and runs nothing itself.
    fn render_needs(&self, needs: &[Need], cx: &mut Context<Self>, p: Palette) -> Div {
        let hub = self.hub();
        let mut missing = false;
        let mut list = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(heading("Plugins it uses", p));
        for (index, need) in needs.iter().enumerate() {
            let plugin = &need.plugin;
            let have = hub.find(plugin);
            missing |= have.is_none();
            let mut about: Vec<String> = Vec::new();
            if !plugin.vendor.is_empty() {
                about.push(plugin.vendor.clone());
            }
            if !plugin.version.is_empty() {
                about.push(format!("made with {}", plugin.version));
            }
            if let Some(entry) = have.filter(|entry| !entry.version.is_empty()) {
                about.push(format!("you have {}", entry.version));
            }
            let (says, ink) = match have {
                Some(_) => ("Installed", p.accent),
                None => ("Not installed", p.amber),
            };
            let look = have.is_none().then(|| {
                let words = plugin.search_words();
                let page = plugin.search_page();
                let look = quiet(id(format!("look {index}")), p)
                    .h(px(28.0))
                    .px_2()
                    .ml(px(-8.0))
                    .gap(px(5.0))
                    .child(icon("icons/search.svg", px(11.0), p.accent))
                    .child(text(format!("Search on {SEARCH_PLACE}"), 11.5, p.accent))
                    .child(icon("icons/popout.svg", px(10.0), p.accent))
                    .tooltip(move |_, cx| {
                        let tip = format!("Opens your browser and looks for {words}");
                        cx.new(|_| Tip(tip.into(), p)).into()
                    });
                div().flex().child(self.press(
                    look,
                    format!("look {index}"),
                    cx,
                    p,
                    move |_, _, cx| cx.open_url(&page),
                ))
            });
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon("icons/plugin.svg", px(13.0), p.text_secondary))
                            .child(
                                title(plugin.name.clone(), 12.5, p)
                                    .flex_1()
                                    .min_w_0()
                                    .truncate(),
                            )
                            .child(text(says, 11.0, ink).flex_none()),
                    )
                    .when(!about.is_empty(), |el| {
                        el.child(text(about.join(", "), 11.5, p.text_tertiary))
                    })
                    .child(if need.verified {
                        text("Name and maker checked", 11.0, p.text_tertiary)
                    } else {
                        text(
                            "Nobody checked this name. Look twice before you install it.",
                            11.0,
                            p.amber,
                        )
                    })
                    .children(look),
            );
        }
        let says = if missing {
            "yap downloads and installs nothing. The rest of the preset works without them, \
             and plugins start with their own settings."
        } else {
            "Plugins start with their own settings: those are not shared."
        };
        list.child(text(says, 11.5, p.text_secondary))
    }

    fn render_more(&self, own: bool, from_file: bool, cx: &mut Context<Self>, p: Palette) -> Div {
        let hub = self.hub();
        if hub.question == Some(Question::Report) {
            let column = div().flex().flex_col();
            let named = hub.handle.is_some() || (hub.client.is_signed_in() && !hub.nameless);
            if !named {
                let demo = hub.client.backend == Backend::Demo;
                let go =
                    button("report-name", p).child(if demo { "Pick a name" } else { "Sign in" });
                let go = self.press(go, "report-name", cx, p, |this, _, cx| {
                    this.show_place(Place::Mine, cx);
                });
                return column
                    .gap_2()
                    .child(text(
                        "Only people with a name can report, so each counts once.",
                        12.0,
                        p.text_primary,
                    ))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(go)
                            .child(self.render_cancel(cx, p)),
                    );
            }
            let reasons = REASONS.map(|(reason, label)| {
                let row = quiet(id(format!("report {reason}")), p)
                    .h(px(30.0))
                    .px_2()
                    .ml(px(-8.0))
                    .justify_start()
                    .child(text(label, 12.5, p.text_primary));
                self.press(
                    row,
                    format!("report {reason}"),
                    cx,
                    p,
                    move |this, _, cx| {
                        this.report_opened(reason, cx);
                    },
                )
            });
            return column
                .child(heading("What's wrong with it?", p).pb_1())
                .children(reasons)
                .child(div().flex().child(self.render_cancel(cx, p)));
        }
        let small = |key: &'static str, glyph, label: &'static str| {
            quiet(key, p)
                .h(px(28.0))
                .px_2()
                .gap(px(6.0))
                .child(icon(glyph, px(12.0), p.text_secondary))
                .child(text(label, 12.0, p.text_secondary))
        };
        let save = small("save-shared", "icons/popout.svg", "Save as a file");
        let save = self.press(save, "save", cx, p, |this, _, cx| this.save_opened(cx));
        let report = (!own && !from_file).then(|| {
            let report = small("report", "icons/info.svg", "Report");
            self.press(report, "report", cx, p, |this, _, cx| {
                this.ask_question(Some(Question::Report));
                // It is at the end, and longer than the button.
                if let Some(area) = this.scrolls.get(SIDE_AREA) {
                    area.scroll_to_bottom();
                }
                this.who_am_i(cx);
            })
        });
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .ml(px(-8.0))
            .child(save)
            .children(report)
    }

    // ---- The user's own ----

    /// What comes before sharing: signing in, and a name others see.
    fn render_join(&self, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        let hub = self.hub();
        let demo = hub.client.backend == Backend::Demo;
        if !demo && !hub.nameless {
            return self.render_sign_in(cx, p);
        }
        let field =
            self.community_field(Field::Handle, &hub.handle_draft, "night-owl", false, cx, p);
        let go = accent_button("join", p)
            .when(hub.busy, |el| el.opacity(0.5))
            .child("Use this name");
        let go = self.press(go, "join", cx, p, |this, _, cx| this.join_community(cx));
        let says = if demo {
            "Not your real one. Looking around needs none; sharing and reporting do. In this demo \
             there is no sign-in and no email, and the name is gone when yap closes."
        } else {
            "Not your real one. It stays, so pick one you like."
        };
        self.before_sharing("Pick a name others see", says, p)
            .child(field)
            .children(self.form_problem(p))
            .child(div().flex().child(go))
            .into_any_element()
    }

    fn form_problem(&self, p: Palette) -> Option<Div> {
        let problem = self.hub().form.problem.clone()?;
        Some(text(problem, 12.0, p.amber))
    }

    fn before_sharing(&self, heading: &'static str, says: &'static str, p: Palette) -> Div {
        div()
            .size_full()
            .max_w(px(380.0))
            .mx_auto()
            .flex()
            .flex_col()
            .justify_center()
            .gap_3()
            .child(title(heading, 15.0, p))
            .child(text(says, 12.5, p.text_secondary))
    }

    fn render_sign_in(&self, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        let hub = self.hub();
        if hub.signing_in.is_some() {
            let cancel = button("give-up", p).child("Cancel");
            let cancel = self.press(cancel, "give-up", cx, p, |this, _, _| {
                this.give_up_sign_in();
            });
            return self
                .before_sharing(
                    "Go on in your browser",
                    "Sign in there. yap waits for you.",
                    p,
                )
                .child(div().flex().child(cancel))
                .into_any_element();
        }
        if hub.client.is_signed_in() {
            // Who that is, the service still has to say.
            if hub.busy {
                return note("Looking…", p).pt_4().into_any_element();
            }
            let again = button("who", p).child("Try again");
            let again = self.press(again, "who", cx, p, |this, _, cx| this.who_am_i(cx));
            return self
                .before_sharing(
                    "You're signed in",
                    "But the community doesn't say who you are there right now.",
                    p,
                )
                .children(self.form_problem(p))
                .child(div().flex().child(again))
                .into_any_element();
        }
        let go = accent_button("sign-in", p)
            .when(hub.busy, |el| el.opacity(0.5))
            .child("Sign in");
        let go = self.press(go, "sign-in", cx, p, |this, _, cx| this.sign_in(cx));
        self.before_sharing(
            "Sign in to share",
            "Your browser opens for it. WorkOS checks that it's you and keeps your email. The \
             community doesn't, and others only see the name you pick.",
            p,
        )
        .children(self.form_problem(p))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(go)
                .child(source_link("WorkOS", SIGN_IN_BY.into(), p)),
        )
        .into_any_element()
    }

    fn render_mine(&mut self, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        let hub = self.hub();
        let Some(handle) = hub.handle.clone() else {
            return self.render_join(cx, p);
        };
        let asking = hub.question == Some(Question::DeleteAccount);
        let mine = hub.mine.clone();
        let chosen = hub.open.as_ref().map(|open| open.card.id.clone());
        let account = if asking {
            let go = button("forget-me", p).child(text("Delete everything", 12.5, p.red));
            let go = self.press(go, "forget-me", cx, p, |this, _, cx| {
                this.delete_account(cx)
            });
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .py_1()
                .child(
                    text(
                        "This deletes your name, all you shared and your reports. Nobody can take \
                         the name again.",
                        12.0,
                        p.text_primary,
                    )
                    .max_w_full(),
                )
                .child(go)
                .child(self.render_cancel(cx, p))
        } else {
            let quiet_text = |key: &'static str, label: &'static str| {
                quiet(key, p)
                    .h(px(28.0))
                    .px_2()
                    .child(text(label, 12.0, p.text_secondary))
            };
            let out = quiet_text("sign-out", "Sign out");
            let out = self.press(out, "sign-out", cx, p, |this, _, cx| this.sign_out(cx));
            let delete = quiet_text("delete-account", "Delete account");
            let delete = self.press(delete, "delete-account", cx, p, |this, _, _| {
                if let Some(community) = &mut this.community {
                    community.open = None;
                }
                this.ask_question(Some(Question::DeleteAccount));
            });
            // The smallest window has the buttons on a line below the name.
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(avatar(&handle, 24.0, p))
                .child(title(handle, 13.5, p).flex_grow(1.0).min_w_0().truncate())
                .child(out)
                .child(delete)
        };
        let new = quiet("share-new", p)
            .px_3()
            .flex_none()
            .gap_2()
            .child(icon("icons/plus.svg", px(12.0), p.accent))
            .child(text(
                if self.compact {
                    "Share"
                } else {
                    "Share a preset"
                },
                12.5,
                p.accent,
            ));
        let new = self.press(new, "share-new", cx, p, |this, _, cx| {
            this.new_form(cx);
            if let Some(community) = &mut this.community {
                community.place = Place::Share;
                community.open = None;
            }
        });
        let list = match mine {
            None => note("Looking…", p).pt_4().into_any_element(),
            Some(mine) if mine.is_empty() => note("You haven't shared anything yet.", p)
                .pt_4()
                .into_any_element(),
            Some(mine) => {
                let rows = mine.into_iter().map(|preset| {
                    let on = chosen.as_ref() == Some(&preset.id);
                    let ink = if preset.status == Status::Live {
                        p.accent
                    } else {
                        p.text_secondary
                    };
                    let status = text(status_name(preset.status), 11.5, ink);
                    let row = Self::entry_row(&preset, on, div().flex_none().child(status), p)
                        .id(id(format!("own {}", preset.id)))
                        .rounded(px(12.0))
                        .cursor_pointer()
                        .map(|el| {
                            if on {
                                el.bg(p.card_bg)
                            } else {
                                el.hover(move |s| s.bg(p.card_bg))
                            }
                        });
                    let key = format!("own {}", preset.id);
                    self.press(row, key, cx, p, move |this, _, cx| {
                        this.open_card(preset.clone(), cx);
                    })
                    .child(line_below(p))
                });
                let rows: Vec<_> = rows.collect();
                div().flex().flex_col().children(rows).into_any_element()
            }
        };
        div()
            .size_full()
            .max_w(px(COLUMN))
            .mx_auto()
            .flex()
            .flex_col()
            .child(
                account
                    .flex_none()
                    .min_h(px(48.0))
                    .pl_3()
                    .when(!asking, |el| el.child(new)),
            )
            .child(line(p))
            .child(
                self.scrolling("community-mine", |el| el.child(list))
                    .flex_1()
                    .min_h_0(),
            )
            .into_any_element()
    }

    // ---- Sharing ----

    fn render_share(&mut self, wide: bool, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        if self.hub().handle.is_none() {
            return self.render_join(cx, p);
        }
        let fields = self.render_form(cx, p);
        let shared = self.render_shared(p);
        let send = self.render_send(cx, p);
        let content = if wide {
            div()
                .w_full()
                .max_w(px(COLUMN))
                .mx_auto()
                .flex()
                .gap(px(20.0))
                .child(div().flex_1().min_w_0().child(fields))
                .child(div().w(px(1.0)).flex_none().bg(p.rail.opacity(0.6)))
                .child(div().w(px(300.0)).flex_none().child(shared))
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(fields)
                .child(line(p))
                .child(shared)
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                self.scrolling(SIDE_AREA, |el| el.py_2().child(content))
                    .flex_1()
                    .min_h_0(),
            )
            .child(line(p))
            .child(send.w_full().max_w(px(COLUMN)).mx_auto())
            .into_any_element()
    }

    fn render_form(&self, cx: &mut Context<Self>, p: Palette) -> Div {
        let form = &self.hub().form;
        let source = match &form.source {
            Source::Mic => "What's on my mic now".to_owned(),
            Source::Preset(name) => name.clone(),
            Source::Kept => "Keep its effects".into(),
        };
        let part = |label: &'static str| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(text(label, 12.0, p.text_secondary))
        };
        let source = self
            .community_picker(
                "community-source",
                MenuKind::CommunitySource,
                Some("icons/star.svg"),
                source,
                cx,
                p,
            )
            .relative()
            .w_full()
            .child(line(p).absolute().bottom_0().left_0().right_0());
        let name = self.community_field(
            Field::Title,
            &form.package.title,
            "What it is good for",
            false,
            cx,
            p,
        );
        let about = self.community_field(
            Field::About,
            &form.package.about,
            "Which mic, what voice, when to use it",
            true,
            cx,
            p,
        );
        let left = MOST_ABOUT - form.package.about.chars().count().min(MOST_ABOUT);
        let tags = TAGS.map(|tag| {
            let on = form.package.tags.iter().any(|t| t == tag);
            self.render_tag(tag, on, "form tag", cx, p, move |this, _, _| {
                this.toggle_tag(tag)
            })
        });
        let licenses = License::ALL.map(|license| {
            let on = form.package.license == license;
            let mark = if on { p.accent } else { transparent_black() };
            let row = quiet(id(format!("license {}", license.label())), p)
                .h(px(44.0))
                .px_3()
                .gap_3()
                .justify_start()
                .child(icon("icons/check.svg", px(12.0), mark))
                .child(
                    div()
                        .min_w_0()
                        .child(text(license.label(), 12.5, p.text_primary))
                        .child(text(license.detail(), 11.5, p.text_tertiary)),
                );
            let key = format!("license {}", license.label());
            self.press(row, key, cx, p, move |this, _, _| {
                if let Some(community) = &mut this.community {
                    community.form.package.license = license;
                }
            })
        });
        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(part("Effects").child(source))
            .child(part("Name").child(name))
            .child(part("About it").child(about).child(text(
                format!("{left} left"),
                11.0,
                p.text_tertiary,
            )))
            .child(part("Tags, up to 4").child(div().ml(px(4.0)).flex().flex_wrap().children(tags)))
            .child(part("What others may do with it").children(licenses).child(
                div().flex().pl(px(30.0)).children(
                    License::ALL.map(|license| {
                        source_link(license.label(), license_page(license).into(), p)
                    }),
                ),
            ))
    }

    /// Exactly what others get, and what stays here.
    fn render_shared(&self, p: Palette) -> Div {
        let package = &self.hub().form.package;
        let read = |effect: &Value| serde_json::from_value(effect.clone()).ok();
        let effects: Vec<EffectConfig> = package.effects.iter().filter_map(read).collect();
        let plugins = package.plugins();
        let list = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .when(effects.is_empty(), |el| {
                el.child(text("No effects on it yet.", 12.5, p.amber))
            })
            .children(
                effects
                    .iter()
                    .map(|effect| self.render_effect_line(effect, p)),
            );
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(heading("What others get", p))
            .child(
                div()
                    .h(px(64.0))
                    .child(tone_picture(&package.tone(), p.accent, true)),
            )
            .child(list)
            .when(!plugins.is_empty(), |el| {
                let names: Vec<&str> = plugins.iter().map(|p| p.name.as_str()).collect();
                el.child(text(
                    format!(
                        "{}: only name, maker, version and ID. Others need their own copy.",
                        names.join(", ")
                    ),
                    12.0,
                    p.text_secondary,
                ))
            })
            .child(line(p))
            .child(heading("What stays on this PC", p))
            .child(text(
                "Where your files are, plugin settings, and names you gave effects.",
                12.0,
                p.text_secondary,
            ))
    }

    fn render_send(&self, cx: &mut Context<Self>, p: Palette) -> Div {
        let hub = self.hub();
        let (mine, busy) = (hub.form.mine, hub.busy);
        let (editing, live) = (hub.form.editing.is_some(), hub.form.live);
        let tick = div()
            .size(px(18.0))
            .flex_none()
            .rounded(px(5.0))
            .bg(if mine { p.accent } else { p.rail })
            .flex()
            .items_center()
            .justify_center()
            .when(mine, |el| {
                el.child(icon("icons/check.svg", px(12.0), p.on_accent))
            });
        let promise = quiet("community-mine", p)
            .h_auto()
            .max_w_full()
            .flex_shrink(1.0)
            .whitespace_normal()
            .min_h(px(34.0))
            .px_2()
            .gap_2()
            .justify_start()
            .child(tick)
            .child(
                text(
                    "I made this, or may share it. It isn't a preset someone sells.",
                    12.0,
                    p.text_primary,
                )
                .min_w_0(),
            );
        let promise = self.press(promise, "mine", cx, p, |this, _, _| {
            if let Some(community) = &mut this.community {
                community.form.mine ^= true;
                community.form.problem = None;
            }
        });
        let draft = (!live).then(|| {
            let draft = button("save-draft", p)
                .when(busy, |el| el.opacity(0.5))
                .child("Save as a draft");
            self.press(draft, "draft", cx, p, |this, _, cx| {
                this.send_form(false, cx)
            })
        });
        let publish = accent_button("publish", p)
            .when(busy || !mine, |el| el.opacity(0.5))
            .child(if live {
                "Save changes"
            } else {
                match hub.client.backend {
                    Backend::Demo => "Share in the demo",
                    Backend::Http(_) => "Share",
                }
            });
        let publish = self.press(publish, "publish", cx, p, |this, _, cx| {
            this.send_form(true, cx);
        });
        let new = editing.then(|| {
            let new =
                quiet("form-new", p)
                    .px_2()
                    .child(text("Start a new one", 12.0, p.text_secondary));
            self.press(new, "form-new", cx, p, |this, _, cx| this.new_form(cx))
        });
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .children(
                hub.form
                    .problem
                    .clone()
                    .map(|problem| text(problem, 12.5, p.amber)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(promise)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .children(new)
                            .children(draft)
                            .child(publish),
                    ),
            )
    }
}
