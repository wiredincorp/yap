//! Settings, Hotkeys: what has a hotkey, shown as keys, and pressing new ones.

use std::time::Duration;

use gpui::{AnyElement, Context, Div, FontWeight, SharedString, Stateful, Window, div, prelude::*};

use crate::app::YapApp;
use crate::hotkeys::{ACTIONS, modifier_names, pad};
use crate::icons::icon;
use crate::menu::MenuKind;
use crate::scale::px;
use crate::theme::{Palette, take_keyboard};
use crate::ui::{card, hover_button, icon_button, id, quiet, text, title};

/// How long a hotkey stays lit after it was used.
const LIT: Duration = Duration::from_millis(450);

fn key_cap(label: impl Into<SharedString>, lit: bool, p: Palette) -> Div {
    div()
        .h(px(26.0))
        .min_w(px(26.0))
        .px_2()
        .rounded(px(7.0))
        .bg(if lit { p.accent } else { p.button_hover_bg })
        .flex()
        .items_center()
        .justify_center()
        .child(
            text(label, 12.0, if lit { p.on_accent } else { p.text_primary })
                .font_weight(FontWeight::SEMIBOLD),
        )
}

impl YapApp {
    /// The keys of an action; a click takes the next ones pressed.
    fn hotkey_keys(
        &self,
        action: &str,
        window: &Window,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Stateful<Div> {
        let set = action.to_owned();
        let listening = self.capturing.as_deref() == Some(action);
        let hover = if listening {
            p.accent
        } else {
            p.quiet_hover_bg
        };
        let frame = hover_button(id(format!("set {action}")), hover)
            .px(px(4.0))
            .gap_1()
            .on_click(cx.listener(move |this, _, window, cx| {
                take_keyboard(window);
                this.capturing = (this.capturing.as_ref() != Some(&set)).then(|| set.clone());
                cx.notify();
            }));
        if listening {
            let held = modifier_names(window.modifiers());
            return frame.bg(p.accent).px_3().child(
                text(
                    if held.is_empty() {
                        "Press keys or a side mouse button".to_owned()
                    } else {
                        format!("{} + …", held.join(" + "))
                    },
                    12.5,
                    p.on_accent,
                )
                .font_weight(FontWeight::SEMIBOLD),
            );
        }
        let lit =
            matches!(&self.hotkeys.used, Some((used, at)) if used == action && at.elapsed() < LIT);
        match self.hotkey(action) {
            Some(keys) => frame.children(
                keys.split('+')
                    .map(|key| key_cap(key.trim().to_owned(), lit, p))
                    .collect::<Vec<_>>(),
            ),
            None => frame
                .px_2()
                .gap_2()
                .child(icon("icons/plus.svg", px(12.0), p.accent))
                .child(text("Add", 12.5, p.accent).font_weight(FontWeight::SEMIBOLD)),
        }
    }

    fn hotkey_row(
        &self,
        action: &str,
        name: SharedString,
        detail: &'static str,
        window: &Window,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let taken = self.hotkeys.refused.iter().any(|a| a == action);
        let clear = action.to_owned();
        let has_keys = self.hotkey(action).is_some();
        let capturing = self.capturing.as_deref() == Some(action);
        let note = if capturing {
            Some(("Esc keeps it as it was.", p.text_secondary))
        } else if taken && has_keys {
            Some(("Another app has these keys. Pick others.", p.amber))
        } else {
            (!detail.is_empty()).then_some((detail, p.text_secondary))
        };
        div()
            .min_h(px(46.0))
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(text(name, 13.0, p.text_primary).truncate())
                    .children(note.map(|(note, ink)| text(note, 11.5, ink))),
            )
            .child(self.hotkey_keys(action, window, cx, p))
            .when(has_keys && !capturing, |el| {
                el.child(
                    icon_button(
                        id(format!("clear {action}")),
                        "icons/close.svg",
                        p.text_tertiary,
                        p,
                    )
                    .size(px(26.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_hotkey(&clear, None);
                        cx.notify();
                    })),
                )
            })
    }

    pub fn render_hotkeys(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> AnyElement {
        if matches!(&self.hotkeys.used, Some((_, at)) if at.elapsed() < LIT) {
            self.animating = true;
        }
        let page = |name: &'static str| {
            card(p)
                .flex_none()
                .p_4()
                .flex()
                .flex_col()
                .gap_1()
                .child(title(name, 14.5, p).pb_1())
        };
        let mut voice = page("Voice");
        let mut sounds = page("Soundboard");
        for (action, name, detail) in ACTIONS {
            let row = self.hotkey_row(action, name.into(), detail, window, cx, p);
            if action == "stopSounds" {
                sounds = sounds.child(row);
            } else {
                voice = voice.child(row);
            }
        }
        // Only sounds that have one, so a full board stays a short list.
        let mut without = 0;
        for clip in self.board.clips.clone() {
            let action = pad(&clip.id);
            if self.hotkey(&action).is_some() || self.capturing.as_ref() == Some(&action) {
                sounds =
                    sounds.child(self.hotkey_row(&action, clip.name.into(), "", window, cx, p));
            } else {
                without += 1;
            }
        }
        let sounds = if without > 0 {
            sounds.child(
                div().flex().child(
                    quiet("add-sound-hotkey", p)
                        .relative()
                        .px_2()
                        .ml(px(-8.0))
                        .gap_2()
                        .child(self.track("add-sound-hotkey"))
                        .child(icon("icons/plus.svg", px(13.0), p.accent))
                        .child(
                            text("Give a sound a hotkey", 12.5, p.accent)
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_menu(MenuKind::HotkeySound, "add-sound-hotkey", window);
                            cx.notify();
                        })),
                ),
            )
        } else if self.board.clips.is_empty() {
            sounds.child(text(
                "Sounds you add to the soundboard can each have one.",
                12.0,
                p.text_secondary,
            ))
        } else {
            sounds
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                text(
                    "Hotkeys work in every app and game, also while yap is in the tray.",
                    12.5,
                    p.text_secondary,
                )
                .px_1(),
            )
            .child(voice)
            .child(sounds)
            .into_any_element()
    }
}
