//! The pages at the top. The ones not used can be turned off, so yap is only
//! as big as what it is used for. A page that is off is nowhere in the window
//! until it is turned on again, and is then as it was left.

use gpui::{Context, Div, div, prelude::*};
use serde_json::{Value, json};

use crate::app::{MainTab, YapApp};
use crate::icons::icon;
use crate::scale::px;
use crate::theme::Palette;
use crate::ui::text;

/// The pages that are off, by name.
const OFF: &str = "PagesOff";
/// Headphone effects were on when their page was turned off.
const EFFECTS: &str = "HeadphonesWereOn";

impl MainTab {
    /// The pages that can be turned off. yap is about the mic, so that stays.
    pub const OPTIONAL: [Self; 3] = [Self::Headphones, Self::Mixer, Self::Soundboard];

    /// What it is for, and what happens to it when it is off.
    pub fn purpose(self) -> &'static str {
        match self {
            Self::Mic | Self::Community => "",
            Self::Headphones => "EQ and effects on what you hear. Off turns the effects off too.",
            Self::Mixer => {
                "Levels for apps and other sounds. Off keeps the levels as you set them."
            }
            Self::Soundboard => "Sounds to play into your mic. Off keeps your sounds and hotkeys.",
        }
    }
}

/// Whether a page is on, by the saved list of those that are off.
fn is_on(off: Option<&Value>, tab: MainTab) -> bool {
    let off = off.and_then(Value::as_array);
    !MainTab::OPTIONAL.contains(&tab)
        || !off.is_some_and(|off| off.iter().any(|name| name == tab.label()))
}

/// The list to save once `tab` is on or off.
fn turned(off: Option<&Value>, tab: MainTab, on: bool) -> Value {
    let is_off = |t: &MainTab| if *t == tab { !on } else { !is_on(off, *t) };
    let off = MainTab::OPTIONAL.into_iter().filter(is_off);
    json!(off.map(MainTab::label).collect::<Vec<_>>())
}

impl YapApp {
    pub fn page_on(&self, tab: MainTab) -> bool {
        is_on(self.prefs.get(OFF), tab)
    }

    /// The pages to show, in order. The one on screen is always among them:
    /// something may have led there, such as a new sound.
    pub fn pages(&self) -> Vec<MainTab> {
        let shown = |tab: &MainTab| self.page_on(*tab) || self.tab == *tab;
        // The last one has a tab only while it is on screen.
        let community = (self.tab == MainTab::Community).then_some(MainTab::Community);
        let pages = MainTab::ALL.into_iter().filter(shown);
        pages.chain(community).collect()
    }

    pub fn turn_page_on(&mut self, tab: MainTab, on: bool) {
        if self.page_on(tab) == on || !MainTab::OPTIONAL.contains(&tab) {
            return;
        }
        let off = turned(self.prefs.get(OFF), tab, on);
        self.prefs.set(OFF, off);
        if !on && self.tab == tab {
            if self.settings_open {
                self.tab = MainTab::Mic;
            } else {
                self.show_tab(MainTab::Mic);
            }
        }
        if tab == MainTab::Headphones {
            // Without the page nobody could tell why music sounds different.
            if on {
                if self.prefs.get(EFFECTS) == Some(&json!(true)) {
                    self.use_headphone_route();
                }
                self.prefs.set(EFFECTS, json!(false));
            } else {
                let were_on = self.audio.settings.headphones.enabled;
                self.prefs.set(EFFECTS, json!(were_on));
                if were_on {
                    self.stop_headphone_effects();
                }
            }
        }
    }

    /// The pages with a switch each, for the settings.
    pub fn render_page_switches(&mut self, cx: &mut Context<Self>, p: Palette) -> Div {
        let mut rows = div().flex().flex_col();
        for tab in MainTab::OPTIONAL {
            let on = self.page_on(tab);
            let switch = self.switch(tab.label(), on, cx, p, move |this, on| {
                this.turn_page_on(tab, on);
            });
            let ink = if on { p.accent } else { p.text_tertiary };
            rows = rows.child(
                div()
                    .min_h(px(48.0))
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(icon(tab.icon(), px(16.0), ink))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(text(tab.label(), 13.0, p.text_primary))
                            .child(text(tab.purpose(), 11.5, p.text_secondary)),
                    )
                    .child(switch),
            );
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_on_until_turned_off_and_the_mic_always() {
        assert!(MainTab::ALL.iter().all(|tab| is_on(None, *tab)));
        let off = turned(None, MainTab::Mixer, false);
        let off = turned(Some(&off), MainTab::Headphones, false);
        assert_eq!(off, json!(["Headphones", "Mixer"]));
        assert!(!is_on(Some(&off), MainTab::Mixer) && is_on(Some(&off), MainTab::Soundboard));
        let off = turned(Some(&off), MainTab::Headphones, true);
        assert_eq!(off, json!(["Mixer"]));
        // A file with something else in it hides nothing that has to stay.
        assert!(is_on(Some(&json!(["Mic", 7])), MainTab::Mic));
        assert!(is_on(Some(&json!("Mixer")), MainTab::Mixer));
    }
}
