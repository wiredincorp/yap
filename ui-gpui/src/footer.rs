//! The bar under every page: the microphone and where other apps hear it on
//! the left, both levels across the middle, and on the right what is used
//! most: mute, listening to yourself, and audio on or off.

use gpui::{Context, FontWeight, Hsla, div, prelude::*};

use crate::app::YapApp;
use crate::cables;
use crate::controls::{Meter, render_studio_meter};
use crate::icons::icon;
use crate::menu::MenuKind;
use crate::scale::{pick, px};
use crate::theme::Palette;
use crate::ui::{hover_button, id, text};

fn level_text(db: Option<f32>, running: bool) -> String {
    db.filter(|_| running)
        .map_or("−∞ dB".into(), |db| format!("{db:.0} dB"))
}

impl YapApp {
    pub fn render_footer(
        &mut self,
        cx: &mut Context<Self>,
        p: Palette,
        width: f32,
    ) -> impl IntoElement + use<> {
        let compact = self.compact;
        let running = self.is_running();
        let (muted, listening) = (
            self.audio.settings.muted,
            self.audio.settings.monitor_enabled,
        );
        let meters = self.meters;

        let meter = |label: &'static str, meter: Meter| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(text(label, 11.5, p.text_secondary).w(px(22.0)).flex_none())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(px(18.0))
                        .child(render_studio_meter(meter.level, meter.hold, p)),
                )
                .child(
                    text(level_text(meter.db(), running), 11.5, p.text_secondary)
                        .w(px(44.0))
                        .flex_none()
                        .text_right(),
                )
        };
        let thin = |meter: Meter| {
            div()
                .h(px(5.0))
                .w_full()
                .child(render_studio_meter(meter.level, meter.hold, p))
        };
        let levels = if compact {
            // Lines rather than bars: input over output.
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(thin(self.in_meter))
                .child(thin(self.out_meter))
        } else {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(meter("In", self.in_meter))
                .child(meter("Out", self.out_meter))
        };

        let toggle = |key: &'static str, glyph: &'static str, on: Option<(Hsla, Hsla)>| {
            let (fill, ink) = on.unwrap_or((gpui::transparent_black(), p.text_primary));
            let hover = on.map_or(p.quiet_hover_bg, |_| fill.opacity(0.85));
            hover_button(key, hover)
                .size(px(pick(44.0, 38.0)))
                .flex_none()
                .rounded(px(12.0))
                .bg(fill)
                .child(icon(glyph, px(18.0), ink))
        };
        let mute = toggle(
            "mute",
            if muted {
                "icons/mic-off.svg"
            } else {
                "icons/mic.svg"
            },
            muted.then_some((p.warm, p.on_warm)),
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.set_muted(!this.audio.settings.muted);
            cx.notify();
        }));
        let listen = toggle(
            "listen",
            "icons/headphones.svg",
            listening.then_some((p.monitor, p.on_accent)),
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.toggle_monitor();
            cx.notify();
        }));

        let status = match (running, muted) {
            (false, _) => "Start".to_owned(),
            (_, true) => "Muted".to_owned(),
            _ => format!("{:.0} ms", meters.latency_ms),
        };
        let lit = self.glide("power", f32::from(u8::from(running)));
        let ink = if running { p.on_accent } else { p.text_primary };
        let power = div()
            .id("power")
            .relative()
            .overflow_hidden()
            .h(px(pick(44.0, 38.0)))
            .w(px(if width < 460.0 {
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
                    .when(width >= 460.0, |el| {
                        el.child(text(status, 13.0, ink).font_weight(FontWeight::SEMIBOLD))
                    }),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_audio();
                cx.notify();
            }));
        let buttons = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .child(mute)
            .child(listen)
            .child(div().pl_1().child(power));

        let microphone = self.render_microphone(cx, p);
        let bar = div()
            .flex_none()
            .w_full()
            .bg(p.footer_bg)
            .px_3()
            .py(px(pick(10.0, 7.0)));
        if compact {
            bar.flex().flex_col().gap(px(7.0)).child(levels).child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(microphone.flex_1().min_w_0())
                    .child(buttons),
            )
        } else {
            // As wide as the column above it.
            bar.flex()
                .items_center()
                .gap_5()
                .child(microphone.w(px(300.0)).flex_none())
                .child(levels)
                .child(buttons)
        }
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
