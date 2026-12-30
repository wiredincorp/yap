//! The Headphones page: effects on what the computer plays, a quick EQ and
//! the key of the music.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Div, ExternalPaths, FontWeight, Hsla, MouseButton, PathPromptOptions,
    Stateful, Window, div, prelude::*,
};
use serde_json::{Value, json};

use crate::app::{ChainTarget, Edit, EditTarget, MainTab, YapApp};
use crate::autoeq;
use crate::cable_install::{NOTICE, Offer, Progress, Purpose};
use crate::cables::{self, Route};
use crate::chain_types::{EffectConfig, EffectKind, EqBand, EqShape};
use crate::device_page::Part;
use crate::icons::icon;
use crate::ipc::AudioDeviceInfo;
use crate::menu::{Action, MenuKind};
use crate::scale::{dp, px};
use crate::theme::{Palette, take_keyboard};
use crate::ui::{accent_button, button, card, icon_button, id, quiet, source_link, text, title};
use crate::values::{QUICK_EQ, ValueId};

/// Larger than any setup: a file above this is something else.
const MAX_SETUP_BYTES: u64 = 256 * 1024;
/// How many AutoEq search matches to draw at once.
const MAX_SHOWN: usize = 60;

/// The dialog for searching AutoEq headphone profiles directly in yap.
pub struct AutoEqPicker {
    pub query: String,
    pub selected: usize,
    loading: bool,
    error: Option<String>,
    /// The profile path currently being downloaded.
    busy: Option<String>,
}

impl AutoEqPicker {
    fn new(loading: bool) -> Self {
        Self {
            query: String::new(),
            selected: 0,
            loading,
            error: None,
            busy: None,
        }
    }

    pub fn typed(&mut self, query: &str) {
        self.query = query.to_owned();
        self.selected = 0;
    }
}

/// How the headphone effects are doing.
struct PathState {
    status: String,
    ink: Hsla,
    fix: Option<PathFix>,
    headphones: String,
    /// The cable the sound takes, when there is a way through.
    carrier: Option<String>,
    works: bool,
    needs_cable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathFix {
    /// Devices that work together.
    Route,
    /// Windows plays somewhere else.
    Windows,
}

impl PathFix {
    fn label(self) -> &'static str {
        match self {
            Self::Route => "Fix routing",
            Self::Windows => "Route Windows audio here",
        }
    }
}

/// The way to a cable for the headphones.
struct CableSetup {
    button: AnyElement,
    /// How getting it is going.
    progress: Option<String>,
    /// The one to get; none when there is one to turn on.
    offer: Option<Offer>,
}

impl YapApp {
    pub fn paste_eq(&mut self, cx: &mut Context<Self>) {
        match cx.read_from_clipboard().and_then(|item| item.text()) {
            Some(text) => self.import_eq(&text, None),
            None => self.say("Copy the text of a setup first."),
        }
    }

    pub fn choose_eq(&mut self, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = answer.await {
                let _ = this.update(cx, |this, cx| {
                    this.import_eq_file(&paths);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn import_eq_file(&mut self, paths: &[PathBuf]) {
        let Some(path) = paths.first() else { return };
        let small = std::fs::metadata(path)
            .is_ok_and(|file| file.is_file() && file.len() <= MAX_SETUP_BYTES);
        match std::fs::read(path).ok().filter(|_| small) {
            Some(bytes) => self.import_eq(
                &String::from_utf8_lossy(&bytes),
                autoeq::name_from_file(path),
            ),
            None => self.say("Could not read that file as an AutoEq setup."),
        }
    }

    /// Loads a correction, in place of the one loaded before.
    fn import_eq(&mut self, text: &str, name: Option<String>) {
        let profile = match autoeq::parse(text) {
            Ok(profile) => profile,
            Err(problem) => return self.say(problem),
        };
        let skipped = profile.skipped;
        let effect = autoeq::effect(profile, name);
        let name = effect.label.clone().unwrap_or_default();
        let target = ChainTarget::Headphones;
        let before = self.hp_chain.effects.iter().position(|e| e.label.is_some());
        match before {
            Some(index) => {
                self.update_effect(&target, index, |old| *old = effect);
                self.select(&target, index);
            }
            None if self.hp_chain.effects.len() >= 16 => {
                return self.say("A chain can have up to 16 effects.");
            }
            None => self.insert_effect(&target, 0, effect),
        }
        self.prefs.set("HeadphoneEq", json!("Advanced"));
        self.say(if skipped > 0 {
            format!("Loaded {name}, without {skipped} filters yap cannot use")
        } else if self.audio.settings.headphones.enabled {
            format!("Loaded {name}")
        } else {
            format!("Loaded {name}. Turn on headphone effects to hear it")
        });
    }

    pub fn open_autoeq_picker(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.settings_open || self.tab != MainTab::Headphones {
            self.show_tab(MainTab::Headphones);
        }
        take_keyboard(window);
        let need_load = self.autoeq_catalog.is_none();
        self.autoeq_picker = Some(AutoEqPicker::new(need_load));
        self.focus_autoeq_search();
        if need_load {
            self.load_autoeq_catalog(cx);
        }
    }

    pub fn focus_autoeq_search(&mut self) {
        let query = self
            .autoeq_picker
            .as_ref()
            .map(|picker| picker.query.clone());
        self.edit = query.map(|text| Edit {
            target: EditTarget::AutoEqSearch,
            text,
            selected: false,
        });
    }

    pub fn close_autoeq_picker(&mut self) {
        self.autoeq_picker = None;
        if self
            .edit
            .as_ref()
            .is_some_and(|edit| edit.target == EditTarget::AutoEqSearch)
        {
            self.edit = None;
        }
    }

    fn load_autoeq_catalog(&mut self, cx: &mut Context<Self>) {
        if let Some(picker) = &mut self.autoeq_picker {
            picker.loading = true;
            picker.error = None;
        }
        let work = cx
            .background_executor()
            .spawn(async { autoeq::fetch_index() });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(entries) => {
                        this.autoeq_catalog = Some(Arc::new(entries));
                        if let Some(picker) = &mut this.autoeq_picker {
                            picker.loading = false;
                            picker.error = None;
                            picker.selected = 0;
                        }
                    }
                    Err(problem) => {
                        if let Some(picker) = &mut this.autoeq_picker {
                            picker.loading = false;
                            picker.error = Some(problem);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_autoeq_entry(&mut self, entry: autoeq::Entry, cx: &mut Context<Self>) {
        if let Some(picker) = &mut self.autoeq_picker {
            if picker.busy.is_some() {
                return;
            }
            picker.busy = Some(entry.path.clone());
        }
        let name = entry.name.clone();
        let work = cx
            .background_executor()
            .spawn(async move { autoeq::fetch_profile(&entry) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(picker) = &mut this.autoeq_picker {
                    picker.busy = None;
                }
                match result {
                    Ok(text) => {
                        this.import_eq(&text, Some(name));
                        this.close_autoeq_picker();
                    }
                    Err(problem) => this.say(problem),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn autoeq_step(&mut self, down: bool) {
        let Some(catalog) = self.autoeq_catalog.as_ref() else {
            return;
        };
        let Some(picker) = &mut self.autoeq_picker else {
            return;
        };
        let (found, _) = autoeq::search(catalog, &picker.query, MAX_SHOWN);
        if found.is_empty() {
            picker.selected = 0;
            return;
        }
        picker.selected = if down {
            (picker.selected + 1) % found.len()
        } else {
            picker.selected.checked_sub(1).unwrap_or(found.len() - 1)
        };
    }

    pub fn autoeq_pick_selected(&mut self, cx: &mut Context<Self>) {
        let picked = self
            .autoeq_catalog
            .as_ref()
            .zip(self.autoeq_picker.as_ref())
            .and_then(|(catalog, picker)| {
                let (found, _) = autoeq::search(catalog, &picker.query, MAX_SHOWN);
                found
                    .get(picker.selected)
                    .or_else(|| found.first())
                    .map(|entry| (*entry).clone())
            });
        if let Some(entry) = picked {
            self.pick_autoeq_entry(entry, cx);
        }
    }

    pub fn render_autoeq_picker(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Option<impl IntoElement + use<>> {
        let picker = self.autoeq_picker.as_ref()?;
        let viewport = window.viewport_size();
        let width = (dp(viewport.width) - 32.0).min(620.0);
        let height = (dp(viewport.height) - 80.0).min(580.0);
        let query = picker.query.clone();
        let selected = picker.selected;
        let loading = picker.loading;
        let error = picker.error.clone();
        let busy = picker.busy.clone();
        let loaded_name = self
            .advanced_eq_index()
            .and_then(|i| self.hp_chain.effects.get(i))
            .and_then(|e| e.label.clone());

        let line = match self.typing(&EditTarget::AutoEqSearch) {
            Some((typed, sel)) if !typed.is_empty() => Self::typed_line((typed, sel), 13.0, p),
            Some(_) | None if !query.is_empty() => text(query.clone(), 13.0, p.text_primary),
            _ => text(
                "Search headphones (e.g. HD 650, AirPods Pro, DT 770)",
                13.0,
                p.text_tertiary,
            ),
        };

        let catalog = self.autoeq_catalog.clone();
        let (matches, total) = match &catalog {
            Some(entries) => autoeq::search(entries, &query, MAX_SHOWN),
            None => (Vec::new(), 0),
        };
        let status = if loading {
            "Loading…".to_owned()
        } else if catalog.is_some() {
            if query.trim().is_empty() {
                format!("{total} profiles")
            } else if total == 1 {
                "1 match".to_owned()
            } else {
                format!("{total} matches")
            }
        } else {
            String::new()
        };

        let mut list = div().flex().flex_col().gap(px(6.0));
        if loading {
            list = list.child(div().p_6().flex().justify_center().child(text(
                "Loading AutoEq catalog…",
                12.5,
                p.text_secondary,
            )));
        } else if let Some(problem) = error {
            list = list.child(
                div()
                    .p_6()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .child(text(problem, 12.5, p.text_secondary).text_center())
                    .child(
                        button("autoeq-retry", p)
                            .child("Try again")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.load_autoeq_catalog(cx);
                                cx.notify();
                            })),
                    ),
            );
        } else if matches.is_empty() {
            list = list.child(div().p_6().flex().justify_center().child(text(
                "No headphones matched.",
                12.5,
                p.text_secondary,
            )));
        } else {
            for (index, entry) in matches.iter().enumerate() {
                let entry_owned = (*entry).clone();
                let page_url = entry.page_url();
                let working = busy.as_deref() == Some(entry.path.as_str());
                let is_loaded = loaded_name.as_deref() == Some(entry.name.as_str());
                let is_selected = index == selected;
                let meta = if entry.form.is_empty() {
                    entry.source.clone()
                } else {
                    format!("{} · {}", entry.source, entry.form)
                };
                let pick = entry_owned.clone();
                let pick_btn = entry_owned.clone();
                let action = if working {
                    quiet(id(format!("autoeq-use {}", entry.path)), p)
                        .px_3()
                        .child(text("Loading…", 12.5, p.text_secondary))
                } else {
                    button(id(format!("autoeq-use {}", entry.path)), p)
                        .child(if is_loaded { "Reload" } else { "Use" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pick_autoeq_entry(pick_btn.clone(), cx);
                            cx.stop_propagation();
                            cx.notify();
                        }))
                };
                list = list.child(
                    div()
                        .id(id(format!("autoeq-row {index}")))
                        .p_3()
                        .rounded(px(11.0))
                        .bg(if is_selected {
                            p.card_selected_bg
                        } else {
                            p.button_bg
                        })
                        .hover(move |s| s.bg(p.button_hover_bg))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap_3()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pick_autoeq_entry(pick.clone(), cx);
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            title(entry.name.clone(), 13.0, p).min_w_0().truncate(),
                                        )
                                        .when(is_loaded, |el| {
                                            el.child(icon("icons/check.svg", px(13.0), p.accent))
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            text(meta, 11.0, p.text_tertiary).min_w_0().truncate(),
                                        )
                                        .child(
                                            quiet(id(format!("autoeq-src {index}")), p)
                                                .h(px(20.0))
                                                .px(px(5.0))
                                                .flex_none()
                                                .gap(px(4.0))
                                                .child(text("Source", 11.0, p.accent))
                                                .child(icon("icons/popout.svg", px(10.0), p.accent))
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation();
                                                })
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    cx.open_url(&page_url);
                                                    cx.stop_propagation();
                                                })),
                                        ),
                                ),
                        )
                        .child(action),
                );
            }
            if total > matches.len() {
                list = list.child(div().py_2().flex().justify_center().child(text(
                    format!(
                        "Showing first {} of {total}. Keep typing to narrow down.",
                        matches.len()
                    ),
                    11.5,
                    p.text_tertiary,
                )));
            }
        }

        Some(
            div()
                .id("autoeq-behind")
                .absolute()
                .inset_0()
                .occlude()
                .bg(p.scrim_bg)
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.close_autoeq_picker();
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .w(px(width))
                        .h(px(height))
                        .p_4()
                        .rounded(px(16.0))
                        .bg(p.dialog_bg)
                        .shadow_xl()
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .items_center()
                                                .gap_1()
                                                .child(title("AutoEq", 15.0, p))
                                                .child(source_link(
                                                    "AutoEq on GitHub",
                                                    autoeq::REPO.into(),
                                                    p,
                                                )),
                                        )
                                        .child(text(
                                            "Search headphone EQ profiles directly in yap. Pick one to load it.",
                                            11.5,
                                            p.text_secondary,
                                        )),
                                )
                                .child(
                                    icon_button(
                                        "close-autoeq",
                                        "icons/close.svg",
                                        p.text_secondary,
                                        p,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_autoeq_picker();
                                        cx.notify();
                                    })),
                                ),
                        )
                        .child(
                            div()
                                .id("autoeq-search")
                                .h(px(38.0))
                                .flex_none()
                                .px_3()
                                .rounded(px(10.0))
                                .bg(p.button_bg)
                                .cursor_text()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(icon("icons/search.svg", px(14.0), p.text_secondary))
                                .child(line.flex_1().min_w_0().truncate())
                                .when(!status.is_empty(), |el| {
                                    el.child(text(status, 11.5, p.text_tertiary).flex_none())
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.focus_autoeq_search();
                                    cx.notify();
                                })),
                        )
                        .child(
                            self.scrolling("autoeq-list", |el| el.child(list))
                                .flex_1()
                                .min_h_0(),
                        ),
                ),
        )
    }

    /// A flat EQ to shape by hand.
    pub fn start_advanced_eq(&mut self) {
        let shelf = |shape, frequency_hz| EqBand {
            shape,
            frequency_hz,
            q: 0.707,
            ..Default::default()
        };
        let bell = |frequency_hz| EqBand {
            frequency_hz,
            ..Default::default()
        };
        let bands = vec![
            shelf(EqShape::LowShelf, 100.0),
            bell(400.0),
            bell(1500.0),
            bell(4000.0),
            shelf(EqShape::HighShelf, 10_000.0),
        ];
        let effect = EffectConfig {
            kind: EffectKind::Equalizer,
            frequency_hz: 1000.0,
            bands: Some(bands),
            ..Default::default()
        };
        if self.hp_chain.effects.len() < 16 {
            self.insert_effect(&ChainTarget::Headphones, 0, effect);
        } else {
            self.say("A chain can have up to 16 effects.");
        }
    }

    /// The EQ card: five sliders, or every band.
    fn render_eq_card(&mut self, cx: &mut Context<Self>, p: Palette) -> gpui::Div {
        let advanced = self.prefs.text("HeadphoneEq") == Some("Advanced");
        let index = self.advanced_eq_index();
        let views = self.choices(
            "hp-eq",
            &["Quick", "Advanced"],
            Some(usize::from(advanced)),
            cx,
            p,
            |this, choice| {
                this.selected_band = 0;
                this.prefs
                    .set("HeadphoneEq", json!(["Quick", "Advanced"][choice]));
            },
        );
        let loaded = index
            .filter(|_| advanced)
            .and_then(|i| self.hp_chain.effects[i].label.clone());
        let can_turn_on = advanced
            && index.is_some()
            && !self.audio.settings.headphones.enabled
            && self.headphone_route().is_ok();
        let import = self.picker("import-eq", MenuKind::ImportEq, None, "AutoEq", cx, p);
        let header =
            div()
                .flex_none()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(views)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(title(loaded.unwrap_or_default(), 14.0, p).truncate()),
                )
                .when(!advanced, |el| {
                    el.child(button("flat", p).child("Flat").on_click(cx.listener(
                        |this, _, _, cx| {
                            if this.quick_eq_index().is_some() {
                                for band in 0..QUICK_EQ.len() {
                                    this.set_value(&ValueId::QuickEq(band), 0.0);
                                }
                            }
                            cx.notify();
                        },
                    )))
                })
                .when(can_turn_on, |el| {
                    el.child(
                        accent_button("hp-eq-enable", p)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Turn on")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.use_headphone_route();
                                cx.notify();
                            })),
                    )
                })
                .child(import);
        let frame = card(p).p_4().flex().flex_col().gap_3().child(header);
        if !advanced {
            return frame.child(self.render_quick_eq(cx, p));
        }
        match index.and_then(|index| Some((index, self.hp_chain.effects.get(index)?.clone()))) {
            Some((index, effect)) => frame.child(self.render_eq(&ChainTarget::Headphones, index, &effect, cx, p)),
            None => frame.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(icon("icons/eq.svg", px(28.0), p.text_tertiary))
                    .child(text("Correct your headphones with an AutoEq setup, or shape every band yourself.", 13.5, p.text_secondary).text_center())
                    .child(source_link("AutoEq on GitHub", "https://github.com/jaakkopasanen/AutoEq".into(), p))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .child(
                                accent_button("search-autoeq", p)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Search AutoEq")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.run(Action::SearchAutoEq, window, cx)
                                    })),
                            )
                            .child(button("start-eq", p).child("Start with a flat EQ").on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.run(Action::AdvancedEq, window, cx)
                                }),
                            )),
                    ),
            ),
        }
    }

    pub fn render_headphones(
        &mut self,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let compact = self.compact;
        let detail = self.detail_open;
        let target = ChainTarget::Headphones;
        let page = div()
            .id(id("headphones-page"))
            .size_full()
            .px_3()
            .pb_2()
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(p.accent.opacity(0.10)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.import_eq_file(paths.paths());
                cx.notify();
            }));
        if compact {
            if detail {
                return page
                    .flex()
                    .child(self.render_editor(&target, cx, p))
                    .into_any_element();
            }
            let advanced = self.prefs.text("HeadphoneEq") == Some("Advanced");
            let path = self.render_path(cx, p);
            let eq = self
                .render_eq_card(cx, p)
                .h(px(if advanced { 680.0 } else { 300.0 }))
                .flex_none();
            let effects = self.render_effect_list(&target, cx, p);
            let area = self.scrolling("headphones", |el| {
                el.flex().flex_col().gap_3().child(path).child(eq).child(
                    div()
                        .h(px(280.0))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .child(effects),
                )
            });
            return page.child(area).into_any_element();
        }
        let column = div()
            .w(px(300.0))
            .flex_none()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.render_path(cx, p))
            .child(self.render_effect_list(&target, cx, p));
        let main = if detail {
            self.render_editor(&target, cx, p)
        } else {
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .gap_3()
                .child(self.render_eq_card(cx, p).flex_1().min_h_0())
                .into_any_element()
        };
        page.flex()
            .gap_3()
            .child(column)
            .child(main)
            .into_any_element()
    }

    pub fn headphone_route(&self) -> Result<Route, &'static str> {
        let settings = &self.audio.settings;
        cables::headphone_route(
            &self.devices,
            settings.headphones.source_device_id.as_deref(),
            // Until some are chosen, those the user hears themselves in.
            settings
                .headphones
                .output_device_id
                .as_deref()
                .or(settings.monitor_device_id.as_deref()),
            settings.render_device_id.as_deref(),
        )
    }

    /// A virtual cable installed on this PC that is turned off in Windows and
    /// not used by the microphone.
    fn disabled_headphone_cable(&self) -> Option<(String, String)> {
        let mic = self.audio.settings.render_device_id.as_deref();
        self.cable_states
            .iter()
            .find(|cable| {
                !(cable.playback.enabled && cable.recording.enabled)
                    && !mic.is_some_and(|id| id.eq_ignore_ascii_case(&cable.playback.id))
            })
            .map(|cable| (cable.name.clone(), cable.playback.id.clone()))
    }

    /// Turns the effects on with devices that work together.
    pub fn use_headphone_route(&mut self) {
        match self.headphone_route() {
            Ok(route) => {
                let headphones = &mut self.audio.settings.headphones;
                // First time turning headphones on: route Windows audio automatically
                // so the user hears their EQ immediately without manual Windows settings.
                let first_time = headphones.source_device_id.is_none();
                headphones.enabled = true;
                headphones.source_device_id = Some(route.carrier.id.clone());
                headphones.output_device_id = Some(route.headphones.id.clone());
                if first_time {
                    headphones.route_windows_output = true;
                }
                let mut patch = json!({
                    "enabled": true,
                    "sourceDeviceId": route.carrier.id,
                    "outputDeviceId": route.headphones.id,
                });
                if first_time {
                    patch["routeWindowsOutput"] = json!(true);
                }
                self.engine
                    .send_fire_and_forget("headphones.configure", patch);
            }
            Err(problem) => self.say(problem),
        }
    }

    pub fn stop_headphone_effects(&mut self) {
        self.audio.settings.headphones.enabled = false;
        self.engine
            .send_fire_and_forget("headphones.configure", json!({ "enabled": false }));
    }

    /// Picks one end of the route, and another for the other end if it has to.
    pub fn pick_headphone_device(&mut self, patch: Value) {
        let settings = &mut self.audio.settings.headphones;
        let id = |key: &str| patch[key].as_str().map(str::to_owned);
        if let Some(source) = id("sourceDeviceId") {
            settings.source_device_id = Some(source);
        }
        if let Some(output) = id("outputDeviceId") {
            settings.output_device_id = Some(output);
        }
        if settings.enabled {
            self.use_headphone_route();
        } else {
            self.engine
                .send_fire_and_forget("headphones.configure", patch);
        }
    }

    /// How the headphone effects are doing, and what would put them right.
    fn path_state(&self, p: Palette) -> PathState {
        let settings = &self.audio.settings.headphones;
        let state = self.audio.headphones.clone().unwrap_or_default();
        let route = self.headphone_route();
        let label = |device: &AudioDeviceInfo| cables::split_name(&device.name).0.to_owned();
        let carrier_label = |device: &AudioDeviceInfo| {
            let (short, full) = cables::split_name(&device.name);
            if cables::is_cable_endpoint(device) && !full.is_empty() {
                full.to_owned()
            } else {
                short.to_owned()
            }
        };
        let is = |saved: &Option<String>, device: &AudioDeviceInfo| {
            saved
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(&device.id))
        };
        // Saved devices that cannot work, though others here can.
        let astray = settings.enabled
            && route.as_ref().is_ok_and(|r| {
                !is(&settings.source_device_id, &r.carrier)
                    || !is(&settings.output_device_id, &r.headphones)
            });
        let windows = self.default_device("render").map(label);
        let bypassed = settings.enabled
            && state.status == "running"
            && !self
                .default_device("render")
                .is_some_and(|d| is(&settings.source_device_id, d));
        let (status, ink) = match &route {
            Err(problem) => (
                (*problem).to_owned(),
                if settings.enabled {
                    p.amber
                } else {
                    p.text_secondary
                },
            ),
            Ok(_) if !settings.enabled => ("Ready · Off".into(), p.text_secondary),
            Ok(_) if astray => (
                "Effects on, but the sound has no way through yet".into(),
                p.amber,
            ),
            Ok(_) if state.error.is_some() => (state.error.clone().unwrap_or_default(), p.amber),
            Ok(_) if state.status != "running" => ("Starting…".into(), p.text_secondary),
            Ok(route) if bypassed && !settings.route_windows_output => (
                format!("Only apps sent to {}", carrier_label(&route.carrier)),
                p.amber,
            ),
            Ok(_) if bypassed => (
                format!("Windows plays to {} instead", windows.unwrap_or_default()),
                p.amber,
            ),
            Ok(_) => ("Effects on for everything you hear".into(), p.accent),
        };
        let fix = if route.is_err() {
            None
        } else if astray {
            Some(PathFix::Route)
        } else if bypassed && state.error.is_none() {
            Some(PathFix::Windows)
        } else {
            None
        };
        let (headphones, carrier) = match &route {
            Ok(route) => (
                label(&route.headphones),
                Some(carrier_label(&route.carrier)),
            ),
            Err(_) => (
                self.device_name("render", settings.output_device_id.as_deref()),
                None,
            ),
        };
        PathState {
            status,
            ink,
            fix,
            headphones,
            carrier,
            works: route.is_ok(),
            needs_cable: route.is_err()
                && self
                    .devices
                    .iter()
                    .any(|d| d.flow == "render" && !cables::is_silent(d)),
        }
    }

    fn fix_path(&mut self, fix: PathFix) {
        if fix == PathFix::Route {
            return self.use_headphone_route();
        }
        // Windows is asked again even if it was before.
        let headphones = &mut self.audio.settings.headphones;
        let was_on = std::mem::replace(&mut headphones.route_windows_output, true);
        for on in [false, true].into_iter().skip(usize::from(!was_on)) {
            self.engine
                .send_fire_and_forget("headphones.configure", json!({ "routeWindowsOutput": on }));
        }
    }

    fn render_path_fix(
        &self,
        fix: PathFix,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        accent_button("hp-fix", p)
            .font_weight(FontWeight::SEMIBOLD)
            .child(fix.label())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.fix_path(fix);
                cx.notify();
            }))
    }

    /// Gets the headphones the cable they need, and what there is to know
    /// about that one.
    fn render_cable_setup(&self, cx: &mut Context<Self>, p: Palette) -> CableSetup {
        if let Some((name, playback_id)) = self.disabled_headphone_cable() {
            let button = accent_button("hp-enable-cable", p)
                .font_weight(FontWeight::SEMIBOLD)
                .child(format!("Enable {name}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.engine.request(
                        "cable.prepared",
                        "cables.prepare",
                        json!({ "playbackId": playback_id }),
                    );
                    this.say(format!("Enabling {name}…"));
                    cx.notify();
                }));
            return CableSetup {
                button: button.into_any_element(),
                progress: None,
                offer: None,
            };
        }
        let offer = self.cable_offers().first().copied();
        let offer = offer.unwrap_or(Offer::VbCableMore);
        let progress = self.cable_installer.progress();
        let ours = offer == Offer::VbCable;
        let busy = ours && matches!(progress, Progress::Downloading | Progress::Installing);
        let label = match (offer, progress) {
            (Offer::VbCable, Progress::Downloading) => "Downloading VB-CABLE…",
            (Offer::VbCable, Progress::Installing) => "Finish VB-CABLE setup…",
            (Offer::VbCable, Progress::Installed) => "Open VB-CABLE setup again",
            (Offer::VbCable, _) => "Install VB-CABLE (free)",
            (Offer::VirtualAudioCable, _) => "Get Virtual Audio Cable Lite (free)",
            (Offer::VbCableMore, _) => "Get VB-CABLE A+B",
        };
        let told = ours && !matches!(progress, Progress::Idle);
        let button = accent_button("hp-install-cable", p)
            .font_weight(FontWeight::SEMIBOLD)
            .when(busy, |el| el.opacity(0.75))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.get_cable(offer, Purpose::Headphones, cx);
                this.say(if ours {
                    "Opening VB-CABLE setup. Once installed, yap turns headphone effects on automatically."
                } else {
                    "Once the virtual cable is installed, yap picks it up automatically."
                });
                cx.notify();
            }));
        CableSetup {
            button: button.into_any_element(),
            progress: told.then(|| self.offer_detail(offer)),
            offer: Some(offer),
        }
    }

    /// What goes through the effects, and the cable it takes.
    fn path_scope(&self) -> &'static str {
        let headphones = &self.audio.settings.headphones;
        let untouched = !headphones.enabled && headphones.source_device_id.is_none();
        if headphones.route_windows_output || untouched {
            "All Windows audio"
        } else {
            "Selected apps only"
        }
    }

    fn render_path_switch(&mut self, cx: &mut Context<Self>, p: Palette) -> Stateful<Div> {
        let on = self.audio.settings.headphones.enabled;
        self.switch("headphones", on, cx, p, |this, on| {
            if on {
                this.use_headphone_route();
            } else {
                this.stop_headphone_effects();
            }
        })
    }

    /// The headphone effects under the headphones on the page for devices:
    /// how they are doing, and all it takes to set them up.
    pub fn render_headphone_setup(&mut self, cx: &mut Context<Self>, p: Palette) -> Div {
        let state = self.path_state(p);
        let foot = div().flex().flex_col().items_center().gap_2();
        let says = |line: String, ink| {
            text(line, 11.5, ink)
                .max_w(px(230.0))
                .text_center()
                .line_height(px(15.0))
        };
        if state.needs_cable {
            let setup = self.render_cable_setup(cx, p);
            let why = setup.progress.unwrap_or_else(|| {
                "Effects on what you hear need a virtual cable of their own.".into()
            });
            return foot
                .child(says(why, p.text_secondary))
                .child(setup.button)
                .when(setup.offer == Some(Offer::VbCable), |el| {
                    el.child(source_link(
                        "By VB-Audio",
                        "https://vb-audio.com/Cable/".into(),
                        p,
                    ))
                });
        }
        if !state.works {
            return foot.child(says(state.status, state.ink));
        }
        let switch = self.render_path_switch(cx, p);
        foot.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(text("Effects on what you hear", 12.5, p.text_primary))
                .child(switch),
        )
        .child(match state.fix {
            Some(fix) => div()
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .child(says(state.status, state.ink))
                .child(self.render_path_fix(fix, cx, p)),
            None => div().child(
                quiet("device-source", p)
                    .relative()
                    .h(px(26.0))
                    .px_2()
                    .gap(px(5.0))
                    .child(self.track("device-source"))
                    .child(text(self.path_scope(), 11.5, p.text_secondary))
                    .child(icon("icons/chevron-down.svg", px(9.0), p.text_tertiary))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_menu(MenuKind::HeadphoneSource, "device-source", window);
                        cx.notify();
                    })),
            ),
        })
    }

    /// On or off, and which headphones. How the sound gets there is worked
    /// out, and only shown.
    fn render_path(&mut self, cx: &mut Context<Self>, p: Palette) -> impl IntoElement + use<> {
        let state = self.path_state(p);
        let enabled = self.audio.settings.headphones.enabled;
        let mic_uses_cable = self.cable_in_use().is_some();
        let source_open = self.menu.as_ref().is_some_and(|m| m.anchor == "hp-source");
        let switch = state.works.then(|| self.render_path_switch(cx, p));
        let setup_card = state.needs_cable.then(|| {
            let why = if mic_uses_cable {
                "Your mic already uses one virtual cable. Headphone effects need a separate cable so Windows can pass sound through yap first."
            } else {
                "Headphone effects need one free virtual cable so Windows can pass sound through yap before your headphones."
            };
            let setup = self.render_cable_setup(cx, p);
            div()
                .p_3()
                .rounded(px(12.0))
                .bg(p.track_bg)
                .flex()
                .flex_col()
                .gap_2()
                .child(title("1-step headphone setup", 12.5, p))
                .child(text(why, 11.5, p.text_secondary))
                .child(setup.button)
                .children(setup.progress.map(|note| text(note, 11.5, p.accent)))
                .when(setup.offer == Some(Offer::VbCable), |el| {
                    el.child(text(NOTICE, 10.5, p.text_tertiary))
                })
        });
        // It stands on the page itself. What can be picked shows so under the
        // pointer.
        div()
            .flex_none()
            .pb_2()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        quiet("hp-output", p)
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .min_h(px(48.0))
                            .h_auto()
                            .py_1()
                            .rounded(px(12.0))
                            .px_2()
                            .gap_3()
                            .child(icon(
                                "icons/headphones.svg",
                                px(17.0),
                                if enabled { p.accent } else { p.text_secondary },
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                title(state.headphones, 13.5, p)
                                                    .min_w_0()
                                                    .truncate(),
                                            )
                                            .child(icon(
                                                "icons/chevron-down.svg",
                                                px(11.0),
                                                p.text_tertiary,
                                            )),
                                    )
                                    .child(text(state.status, 11.5, state.ink)),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_devices(Part::Headphones, window);
                                cx.notify();
                            })),
                    )
                    .children(switch),
            )
            .children(setup_card)
            .children(state.fix.map(|fix| self.render_path_fix(fix, cx, p)))
            .child(
                div()
                    .pl_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon("icons/speaker.svg", px(15.0), p.text_tertiary))
                    .child(self.slider(ValueId::HeadphoneGain, cx, p).flex_1())
                    .child(self.value_chip(&ValueId::HeadphoneGain, 12.0, cx, p)),
            )
            .children(state.carrier.map(|name| {
                let scope = self.path_scope();
                quiet("hp-source", p)
                    .relative()
                    .h(px(30.0))
                    .px_2()
                    .justify_between()
                    .gap_2()
                    .when(source_open, |el| el.bg(p.quiet_hover_bg))
                    .child(self.track("hp-source"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(icon("icons/cable.svg", px(13.0), p.text_tertiary).flex_none())
                            .child(
                                text(format!("{scope} · {name}"), 11.5, p.text_secondary)
                                    .min_w_0()
                                    .truncate(),
                            ),
                    )
                    .child(icon("icons/chevron-down.svg", px(10.0), p.text_tertiary).flex_none())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_menu(MenuKind::HeadphoneSource, "hp-source", window);
                        cx.notify();
                    }))
            }))
    }

    fn render_quick_eq(&mut self, cx: &mut Context<Self>, p: Palette) -> gpui::Div {
        let mut sliders = div().flex_1().min_h_0().flex().justify_around().gap_1();
        for (band, (name, _)) in QUICK_EQ.iter().enumerate() {
            let value = ValueId::QuickEq(band);
            sliders = sliders.child(
                div()
                    .h_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(self.value_chip(&value, 12.5, cx, p))
                    .child(self.fader(value, 0.0, p.accent, cx, p).flex_1().min_h_0())
                    .child(text(*name, 12.0, p.text_secondary)),
            );
        }
        sliders
    }
}
