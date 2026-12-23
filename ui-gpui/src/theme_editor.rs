//! The theme editor: a panel over any page that gives each layer of the
//! window its colour. What it changes shows at once, everywhere.

use gpui::{
    AnyElement, App, Bounds, Context, Corners, Div, FontWeight, Hsla, MouseButton, MouseDownEvent,
    Pixels, Point, Window, canvas, div, fill, linear_color_stop, linear_gradient, point,
    prelude::*, rgb, rgba, size,
};
use serde_json::json;

use crate::app::{Drag, Edit, EditTarget, YapApp};
use crate::icons::icon;
use crate::scale::{dp, px};
use crate::theme::{Palette, take_keyboard};
use crate::themes::{
    Colors, LAYERS, Layer, OWN, Theme, contrast, from_hsv, over, own_theme, parse_color, to_hsv,
    write_color,
};
use crate::ui::{accent_button, button, icon_button, id, quiet, text, title};

pub struct ThemeEditor {
    pub id: String,
    pub layer: Layer,
    /// Hue, saturation and brightness: grey alone would forget its hue.
    hsv: [f32; 3],
    alpha: f32,
    /// The colours when it opened, for going back.
    before: Colors,
    /// It stands at the left, clear of what is at the right.
    left: bool,
}

/// What of a colour the mouse changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ColorPart {
    Shade,
    Hue,
    Alpha,
}

impl ColorPart {
    fn anchor(self) -> &'static str {
        match self {
            Self::Shade => "color-shade",
            Self::Hue => "color-hue",
            Self::Alpha => "color-alpha",
        }
    }
}

impl YapApp {
    /// Where the theme for light or dark windows is saved.
    pub fn theme_key(light: bool) -> &'static str {
        if light { "ThemeLight" } else { "ThemeDark" }
    }

    /// The theme of a window that is light or dark.
    pub fn theme_for(&self, light: bool) -> Theme {
        let chosen = self.prefs.text(Self::theme_key(light)).unwrap_or(OWN);
        match self.themes.find(chosen) {
            Some(theme) if theme.light == light => theme.clone(),
            _ => own_theme(light, self.tint, self.backdrop),
        }
    }

    /// Uses a theme for windows as light as it is. Unless Windows decides
    /// which those are, the window turns that way.
    pub fn use_theme(&mut self, id: &str, light: bool) {
        if self.theme_editor.as_ref().is_some_and(|e| e.id != id) {
            self.close_theme_editor();
        }
        self.prefs.set(Self::theme_key(light), json!(id));
        if self.theme_choice != "System" {
            self.set_theme_choice(if light { "Light" } else { "Dark" });
        }
    }

    pub fn set_theme_choice(&mut self, choice: &str) {
        self.theme_choice = choice.to_owned();
        self.prefs.set("Theme", json!(choice));
        self.retheme = true;
    }

    /// Opens the editor on a theme; one that comes with yap is copied first.
    pub fn edit_theme(&mut self, theme: &Theme) {
        let id = if theme.built_in {
            self.themes.copy(theme)
        } else {
            theme.id.clone()
        };
        self.use_theme(&id, theme.light);
        self.theme_editor = Some(ThemeEditor {
            id,
            layer: Layer::Accent,
            hsv: [0.0; 3],
            alpha: 1.0,
            before: theme.colors,
            left: false,
        });
        self.pick_layer(Layer::Accent);
    }

    pub fn close_theme_editor(&mut self) {
        if let Some(editor) = self.theme_editor.take() {
            self.themes.save(&editor.id);
        }
        self.edit = None;
    }

    fn pick_layer(&mut self, layer: Layer) {
        let Some(editor) = &mut self.theme_editor else {
            return;
        };
        if let Some(theme) = self.themes.find(&editor.id) {
            let color = theme.colors.get(layer);
            editor.layer = layer;
            editor.hsv = to_hsv(color >> 8);
            editor.alpha = (color & 0xFF) as f32 / 255.0;
        }
        self.edit = None;
    }

    fn color_layer(&mut self, color: u32) {
        let Some(editor) = &self.theme_editor else {
            return;
        };
        let (id, layer) = (editor.id.clone(), editor.layer);
        if let Some(theme) = self.themes.find_mut(&id) {
            theme.colors.set(layer, color);
            self.save_theme = true;
        }
    }

    /// Takes a typed colour.
    pub fn type_color(&mut self, typed: &str) {
        match parse_color(typed) {
            Some(color) => {
                self.color_layer(color);
                if let Some(layer) = self.theme_editor.as_ref().map(|editor| editor.layer) {
                    self.pick_layer(layer);
                }
            }
            None => self.say("Type a colour like #FF5A1F."),
        }
    }

    /// Follows the mouse in one of the colour fields.
    pub fn drag_color(&mut self, part: ColorPart, at: Point<Pixels>) {
        let Some(bounds) = self.anchors.borrow().get(part.anchor()).copied() else {
            return;
        };
        let x = dp(at.x - bounds.left()) / dp(bounds.size.width).max(1.0);
        let y = dp(at.y - bounds.top()) / dp(bounds.size.height).max(1.0);
        let (x, y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
        let Some(editor) = &mut self.theme_editor else {
            return;
        };
        match part {
            ColorPart::Shade => (editor.hsv[1], editor.hsv[2]) = (x, 1.0 - y),
            // A whole turn is the first hue again.
            ColorPart::Hue => editor.hsv[0] = x.min(0.999),
            ColorPart::Alpha => editor.alpha = x,
        }
        let color = (from_hsv(editor.hsv) << 8) | (editor.alpha * 255.0).round() as u32;
        self.color_layer(color);
    }

    pub fn render_theme_editor(
        &mut self,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Option<impl IntoElement + use<>> {
        let editor = self.theme_editor.as_ref()?;
        let Some(theme) = self.themes.find(&editor.id).cloned() else {
            self.theme_editor = None;
            return None;
        };
        let (left, layer, hsv) = (editor.left, editor.layer, editor.hsv);
        let (alpha, before) = (editor.alpha, editor.before);
        let changed = theme.colors != before;
        let naming = EditTarget::ThemeName(theme.id.clone());
        let name = match self.typing(&naming) {
            Some(line) => Self::typed_line(line, 14.0, p),
            None => title(theme.name.clone(), 14.0, p).truncate(),
        };
        let current = theme.name.clone();
        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .child(
                quiet("theme-name", p)
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .justify_start()
                    .cursor_text()
                    .child(name)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        take_keyboard(window);
                        this.edit = Some(Edit {
                            target: naming.clone(),
                            text: current.clone(),
                            selected: true,
                        });
                        cx.notify();
                    })),
            )
            .child(
                icon_button("theme-side", "icons/sides.svg", p.text_secondary, p)
                    .tooltip(move |_, cx| {
                        cx.new(|_| crate::ui::Tip("Move to the other side".into(), p))
                            .into()
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(editor) = &mut this.theme_editor {
                            editor.left = !editor.left;
                        }
                        cx.notify();
                    })),
            )
            .child(
                icon_button("theme-close", "icons/close.svg", p.text_secondary, p).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.close_theme_editor();
                        cx.notify();
                    }),
                ),
            );
        let picker = self.render_color_picker(&theme, layer, hsv, alpha, cx, p);

        let mut list = div().flex().flex_col();
        let mut group = "";
        for info in &LAYERS {
            if info.group != group {
                group = info.group;
                list = list.child(
                    text(group, 11.0, p.text_tertiary)
                        .px_2()
                        .pt_3()
                        .pb_1()
                        .font_weight(FontWeight::SEMIBOLD),
                );
            }
            let (on, picked) = (info.layer == layer, info.layer);
            let color = theme.colors.get(info.layer);
            list = list.child(
                quiet(id(format!("layer {}", info.key)), p)
                    .h(px(28.0))
                    .flex_none()
                    .px_2()
                    .gap_2()
                    .justify_start()
                    .when(on, |el| el.bg(p.button_hover_bg))
                    .child(swatch(color, &theme, 16.0))
                    .child(
                        text(info.name, 12.5, p.text_primary)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(on, |el| el.font_weight(FontWeight::SEMIBOLD)),
                    )
                    .when(color != before.get(info.layer), |el| {
                        el.child(div().size(px(5.0)).rounded_full().bg(p.accent))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pick_layer(picked);
                        cx.notify();
                    })),
            );
        }
        let id = theme.id;
        Some(
            div()
                .id("theme-editor")
                .absolute()
                .top_1()
                .bottom_2()
                .map(|el| if left { el.left_3() } else { el.right_3() })
                .w(px(286.0))
                .p_3()
                .rounded(px(14.0))
                .bg(p.dialog_bg)
                .shadow_xl()
                .occlude()
                .flex()
                .flex_col()
                .gap_3()
                .child(header)
                .child(picker)
                .child(
                    self.scrolling("layers", |el| el.child(list))
                        .flex_1()
                        .min_h_0(),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .justify_between()
                        .gap_2()
                        .child(
                            button("theme-undo", p)
                                .when(!changed, |el| el.opacity(0.45))
                                .child("Undo changes")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(theme) = this.themes.find_mut(&id) {
                                        theme.colors = before;
                                        this.save_theme = true;
                                    }
                                    this.pick_layer(layer);
                                    cx.notify();
                                })),
                        )
                        .child(
                            accent_button("theme-done", p)
                                .child("Done")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close_theme_editor();
                                    cx.notify();
                                })),
                        ),
                ),
        )
    }

    /// What a press in a colour field does.
    #[allow(clippy::type_complexity)]
    fn holding(
        part: ColorPart,
        cx: &mut Context<Self>,
    ) -> Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App)> {
        Box::new(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.edit = None;
            this.drag = Some(Drag::Color(part));
            this.drag_color(part, event.position);
            cx.notify();
        }))
    }

    fn render_color_picker(
        &mut self,
        theme: &Theme,
        layer: Layer,
        hsv: [f32; 3],
        alpha: f32,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Div {
        let color = theme.colors.get(layer);
        let pure: Hsla = rgb(from_hsv([hsv[0], 1.0, 1.0])).into();
        let solid: Hsla = rgb(color >> 8).into();
        // Where in a field the colour is.
        let mark = |x: f32, y: f32, fill: Hsla| {
            div()
                .absolute()
                .left(gpui::relative(x))
                .top(gpui::relative(y))
                .ml(px(-7.0))
                .mt(px(-7.0))
                .size(px(14.0))
                .rounded_full()
                .bg(gpui::white())
                .shadow_md()
                .flex()
                .items_center()
                .justify_center()
                .child(div().size(px(9.0)).rounded_full().bg(fill))
        };
        let shade = div()
            .id("color-shade")
            .relative()
            .h(px(118.0))
            .rounded(px(9.0))
            .bg(linear_gradient(
                90.0,
                linear_color_stop(gpui::white(), 0.0),
                linear_color_stop(pure, 1.0),
            ))
            .cursor_crosshair()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(9.0))
                    .bg(linear_gradient(
                        180.0,
                        linear_color_stop(gpui::black().opacity(0.0), 0.0),
                        linear_color_stop(gpui::black(), 1.0),
                    )),
            )
            .child(self.track("color-shade"))
            .child(mark(hsv[1], 1.0 - hsv[2], solid))
            .on_mouse_down(MouseButton::Left, Self::holding(ColorPart::Shade, cx));
        let mut hues = div().absolute().inset_0().flex();
        for step in 0..6 {
            let stop = |at: usize| rgb(from_hsv([at as f32 / 6.0, 1.0, 1.0]));
            hues = hues.child(
                div()
                    .flex_1()
                    .h_full()
                    .when(step == 0, |el| el.rounded_l(px(7.0)))
                    .when(step == 5, |el| el.rounded_r(px(7.0)))
                    .bg(linear_gradient(
                        90.0,
                        linear_color_stop(stop(step), 0.0),
                        linear_color_stop(stop(step + 1), 1.0),
                    )),
            );
        }
        let hue = div()
            .id("color-hue")
            .relative()
            .h(px(14.0))
            .cursor_ew_resize()
            .child(hues)
            .child(self.track("color-hue"))
            .child(mark(hsv[0], 0.5, pure))
            .on_mouse_down(MouseButton::Left, Self::holding(ColorPart::Hue, cx));
        let see_through = div()
            .id("color-alpha")
            .relative()
            .h(px(14.0))
            .rounded(px(7.0))
            .bg(linear_gradient(
                90.0,
                linear_color_stop(solid.opacity(0.08), 0.0),
                linear_color_stop(solid, 1.0),
            ))
            .cursor_ew_resize()
            .child(self.track("color-alpha"))
            .child(mark(alpha, 0.5, solid))
            .on_mouse_down(MouseButton::Left, Self::holding(ColorPart::Alpha, cx));

        let written = write_color(color);
        let typed = match self.typing(&EditTarget::ThemeColor) {
            Some(line) => Self::typed_line(line, 12.5, p),
            None => text(written.clone(), 12.5, p.text_primary),
        };
        let hard = readability(theme, layer).filter(|ratio| *ratio < 3.0);
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_3()
            .child(shade)
            .child(hue)
            // Menus are never see-through.
            .when(layer != Layer::Dialog, |el| el.child(see_through))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(swatch(color, theme, 26.0))
                    .child(
                        button("color-hex", p)
                            .h(px(28.0))
                            .w(px(104.0))
                            .px_2()
                            .justify_start()
                            .cursor_text()
                            .child(typed)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                take_keyboard(window);
                                this.edit = Some(Edit {
                                    target: EditTarget::ThemeColor,
                                    text: written.clone(),
                                    selected: true,
                                });
                                cx.notify();
                            })),
                    )
                    .children(hard.map(|_| {
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(icon("icons/info.svg", px(13.0), p.amber))
                            .child(text("Hard to read", 11.5, p.text_secondary))
                    })),
            )
    }
}

/// How well text in a layer's colour stands out from what it lies on.
fn readability(theme: &Theme, layer: Layer) -> Option<f32> {
    let window = theme.colors.get(Layer::Window) >> 8;
    let under = match layer {
        Layer::Text | Layer::TextSoft | Layer::TextFaint => window,
        Layer::OnAccent => theme.colors.get(Layer::Accent) >> 8,
        Layer::OnWarm => theme.colors.get(Layer::Warm) >> 8,
        _ => return None,
    };
    Some(contrast(over(theme.colors.get(layer), under), under))
}

/// A colour as it looks on the theme's window.
fn swatch(color: u32, theme: &Theme, side: f32) -> Div {
    let radius = px(side * 0.3);
    div()
        .size(px(side + 2.0))
        .p(px(1.0))
        .flex_none()
        .rounded(px(side * 0.3 + 1.0))
        // Seen even where it is the colour of the panel.
        .bg(Hsla::from(rgba(theme.colors.get(Layer::Text))).opacity(0.3))
        .child(
            div()
                .size_full()
                .rounded(radius)
                .bg(rgba(theme.colors.get(Layer::Window) | 0xFF))
                .child(div().size_full().rounded(radius).bg(rgba(color))),
        )
}

/// A small picture of the window in a theme's colours. It is painted in one
/// go: a page has dozens, each with more parts than are worth laying out.
pub fn render_miniature(theme: &Theme) -> AnyElement {
    let colors = theme.colors;
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| paint_miniature(&colors, bounds, window),
    )
    .h(px(74.0))
    .w_full()
    .into_any_element()
}

fn paint_miniature(colors: &Colors, bounds: Bounds<Pixels>, window: &mut Window) {
    let seen = window.content_mask().bounds;
    if !seen.intersects(&bounds) {
        return;
    }
    let (wide, high) = (dp(bounds.size.width), dp(bounds.size.height));
    let mut part = |[x, y, w, h]: [f32; 4], corners: Corners<Pixels>, color: u32| {
        let at = point(bounds.left() + px(x), bounds.top() + px(y));
        let area = Bounds::new(at, size(px(w), px(h)));
        window.paint_quad(fill(area, rgba(color)).corner_radii(corners));
    };
    let round = |radius: f32| Corners::all(px(radius));
    let (none, corner) = (px(0.0), px(9.0));
    let (title, foot) = (16.0, 13.0);
    part(
        [0.0, 0.0, wide, high],
        round(9.0),
        colors.get(Layer::Window) | 0xFF,
    );
    let top = Corners {
        top_left: corner,
        top_right: corner,
        bottom_left: none,
        bottom_right: none,
    };
    part([0.0, 0.0, wide, title], top, colors.get(Layer::TitleBar));
    part([6.0, 4.5, 22.0, 7.0], round(3.0), colors.get(Layer::Accent));
    part(
        [33.0, 6.5, 14.0, 3.0],
        round(1.5),
        colors.get(Layer::TextSoft),
    );
    part(
        [52.0, 6.5, 14.0, 3.0],
        round(1.5),
        colors.get(Layer::TextFaint),
    );

    let strip = (wide - 12.0 - 8.0) / 3.0;
    let tall = high - title - foot - 5.0;
    let levels = [
        (0.75, Layer::Accent),
        (0.5, Layer::Monitor),
        (0.62, Layer::Warm),
    ];
    for (index, (level, layer)) in levels.into_iter().enumerate() {
        let x = 6.0 + index as f32 * (strip + 4.0);
        let (rail, y) = (strip - 8.0, title + tall - 8.0);
        part([x, title, strip, tall], round(4.0), colors.get(Layer::Card));
        part(
            [x + 4.0, title + 4.0, 14.0, 3.0],
            round(1.5),
            colors.get(Layer::Text),
        );
        part([x + 4.0, y, rail, 4.0], round(2.0), colors.get(Layer::Rail));
        part(
            [x + 4.0, y, rail * level, 4.0],
            round(2.0),
            colors.get(layer),
        );
    }

    let bottom = Corners {
        top_left: none,
        top_right: none,
        bottom_left: corner,
        bottom_right: corner,
    };
    let y = high - foot;
    part([0.0, y, wide, foot], bottom, colors.get(Layer::Footer));
    part(
        [6.0, y + 5.0, 26.0, 3.0],
        round(1.5),
        colors.get(Layer::TextSoft),
    );
    let dots = [
        Layer::Band1,
        Layer::Band3,
        Layer::Band4,
        Layer::Band5,
        Layer::Band6,
    ];
    for (index, layer) in dots.into_iter().enumerate() {
        let x = wide - 6.0 - 32.0 + index as f32 * 7.0;
        part([x, y + 4.5, 4.0, 4.0], round(2.0), colors.get(layer));
    }
}
