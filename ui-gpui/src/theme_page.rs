//! Choosing a theme: the pictures of them in Settings, what can be done with
//! one, and the ones Open VSX has.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Div, FontWeight, MouseButton, MouseDownEvent, PathPromptOptions, div,
    prelude::*, size,
};

use crate::app::{Edit, EditTarget, YapApp};
use crate::icons::icon;
use crate::menu::{Action, Item, MenuKind, item};
use crate::open_vsx::{Offer, STORE, install, repository, search, themes_in};
use crate::preset_files::{documents, file_name};
use crate::scale::{dense, dp, px};
use crate::theme::{Palette, take_keyboard};
use crate::theme_editor::render_miniature;
use crate::themes::{OWN, Theme, from_file, own_theme, to_json};
use crate::ui::{button, icon_button, id, quiet, source_link, text, title};

/// How long typing rests before Open VSX is asked.
const REST: Duration = Duration::from_millis(400);

/// What a theme's menu does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ThemeEdit {
    Use,
    Edit,
    Copy,
    Rename,
    Export,
    Home,
    Delete,
}

/// The dialog with the themes of Open VSX.
pub struct ThemeStore {
    pub query: String,
    /// What was asked last, and what came back.
    asked: Option<String>,
    typed: Instant,
    waiting: bool,
    found: Result<Vec<Offer>, String>,
    /// The one being installed.
    busy: Option<String>,
}

impl ThemeStore {
    fn new() -> Self {
        Self {
            query: String::new(),
            asked: None,
            typed: Instant::now()
                .checked_sub(REST)
                .unwrap_or_else(Instant::now),
            waiting: false,
            found: Ok(Vec::new()),
            busy: None,
        }
    }

    pub fn typed(&mut self, query: &str) {
        self.query = query.to_owned();
        self.typed = Instant::now();
    }
}

pub fn thousands(count: u64) -> String {
    match count {
        0..1000 => count.to_string(),
        1000..1_000_000 => format!("{:.0}k", count as f64 / 1e3),
        _ => format!("{:.1}M", count as f64 / 1e6),
    }
}

impl YapApp {
    // ---- What is done with themes ----

    /// The theme with this ID, for a window as light as asked: yap's own has both.
    fn theme_named(&self, theme: &str, light: bool) -> Option<Theme> {
        if theme == OWN {
            return Some(own_theme(light, self.tint, self.backdrop));
        }
        self.themes.find(theme).cloned()
    }

    pub fn theme_items(&self, theme: &str, light: bool) -> Vec<Item> {
        let Some(found) = self.theme_named(theme, light) else {
            return Vec::new();
        };
        let act = |edit| Action::Theme(theme.to_owned(), light, edit);
        let edit = if found.built_in {
            "Change a copy…"
        } else {
            "Change colours…"
        };
        let mut items = vec![
            item("", "Use", act(ThemeEdit::Use)).icon("icons/check.svg"),
            item("", edit, act(ThemeEdit::Edit)).icon("icons/appearance.svg"),
            item("", "Duplicate", act(ThemeEdit::Copy)).icon("icons/copy.svg"),
        ];
        if !found.built_in {
            items.push(item("", "Rename", act(ThemeEdit::Rename)).icon("icons/edit.svg"));
        }
        items.push(item("", "Export…", act(ThemeEdit::Export)).icon("icons/popout.svg"));
        if let Some(home) = found.home() {
            let place = home.trim_start_matches("https://").to_owned();
            items.push(
                item("", "Who made it", act(ThemeEdit::Home))
                    .detail(place)
                    .icon("icons/link.svg"),
            );
        }
        if !found.built_in {
            items.push(
                item("", "Delete", act(ThemeEdit::Delete))
                    .icon("icons/trash.svg")
                    .danger(),
            );
        }
        items
    }

    pub fn change_theme(
        &mut self,
        theme: &str,
        light: bool,
        edit: ThemeEdit,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(found) = self.theme_named(theme, light) else {
            return;
        };
        match edit {
            ThemeEdit::Use => self.use_theme(theme, light),
            ThemeEdit::Edit => self.edit_theme(&found),
            ThemeEdit::Copy => {
                let copy = self.themes.copy(&found);
                self.use_theme(&copy, light);
            }
            ThemeEdit::Rename => {
                take_keyboard(window);
                self.edit = Some(Edit {
                    target: EditTarget::ThemeName(found.id),
                    text: found.name,
                    selected: true,
                });
            }
            ThemeEdit::Export => self.export_theme(found, cx),
            ThemeEdit::Home => {
                if let Some(home) = found.home() {
                    cx.open_url(&home);
                }
            }
            ThemeEdit::Delete => {
                if self.theme_editor.as_ref().is_some_and(|e| e.id == theme) {
                    self.theme_editor = None;
                }
                if let Some(gone) = self.themes.remove(theme) {
                    self.say(format!("Deleted “{}”", gone.name));
                    self.deleted_theme = Some(gone);
                }
            }
        }
    }

    pub fn restore_theme(&mut self) {
        if let Some(theme) = self.deleted_theme.take() {
            self.themes.add(theme);
            self.toast = None;
        }
    }

    pub fn rename_theme(&mut self, theme: &str, name: &str) {
        if let Some(found) = self.themes.find_mut(theme) {
            found.name = crate::themes::tidy_name(name);
            self.themes.save(theme);
        }
    }

    fn export_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        let plain = |c: char| if r#"\/:*?"<>|"#.contains(c) { '-' } else { c };
        let name: String = theme.name.chars().map(plain).collect();
        let answer = cx.prompt_for_new_path(&documents(), Some(&format!("{name}.yap-theme.json")));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = answer.await {
                let written = std::fs::write(&path, format!("{:#}", to_json(&theme)));
                let _ = this.update(cx, |this, cx| {
                    this.say(match written {
                        Ok(()) => format!("Saved {}", file_name(&path)),
                        Err(error) => format!("Couldn't save the theme: {error}"),
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn choose_theme_files(&mut self, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = answer.await {
                let _ = this.update(cx, |this, cx| {
                    this.import_themes(&paths);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Adds the themes in files, and uses the first.
    pub fn import_themes(&mut self, paths: &[PathBuf]) {
        const LARGEST: u64 = 20 << 20;
        let read = |path: &Path| -> Result<Vec<Theme>, String> {
            let large = std::fs::metadata(path).is_ok_and(|file| file.len() > LARGEST);
            let bytes = std::fs::read(path).ok().filter(|_| !large);
            let bytes = bytes.ok_or("It can't be read.")?;
            if bytes.starts_with(b"PK") {
                return themes_in(&bytes, &file_name(path));
            }
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            from_file(&String::from_utf8_lossy(&bytes), &name)
        };
        let mut themes = Vec::new();
        let mut problem = None;
        for path in paths {
            match read(path) {
                Ok(found) => themes.extend(found),
                Err(error) => problem = Some(format!("{}: {error}", file_name(path))),
            }
        }
        self.take_themes(themes);
        if let Some(problem) = problem {
            self.say(problem);
        }
    }

    /// Adds themes and uses one of them, preferably as light as the window is.
    fn take_themes(&mut self, themes: Vec<Theme>) {
        let light = self.theme().light;
        let Some(first) = themes.iter().find(|t| t.light == light).or(themes.first()) else {
            return;
        };
        let (id, light) = (first.id.clone(), first.light);
        self.say(match themes.as_slice() {
            [one] => format!("Added “{}”", one.name),
            many => format!("Added {} themes", many.len()),
        });
        for theme in themes {
            self.themes.add(theme);
        }
        self.use_theme(&id, light);
    }

    // ---- Open VSX ----

    pub fn open_theme_store(&mut self, window: &gpui::Window) {
        take_keyboard(window);
        self.theme_store = Some(ThemeStore::new());
        self.search_store();
    }

    /// Puts the caret in the store's search box.
    pub fn search_store(&mut self) {
        let query = self.theme_store.as_ref().map(|store| store.query.clone());
        self.edit = query.map(|text| Edit {
            target: EditTarget::StoreSearch,
            text,
            selected: false,
        });
    }

    /// Asks Open VSX once typing rests. Whether there is something to wait for.
    pub fn poll_store(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(store) = &mut self.theme_store else {
            return false;
        };
        let current = store.asked.as_ref() == Some(&store.query);
        if store.waiting || current || store.typed.elapsed() < REST {
            return !current;
        }
        store.waiting = true;
        store.asked = Some(store.query.clone());
        let query = store.query.clone();
        let work = cx
            .background_executor()
            .spawn(async move { search(&query) });
        cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(store) = &mut this.theme_store {
                    store.waiting = false;
                    store.found = found;
                }
                cx.notify();
            });
        })
        .detach();
        true
    }

    fn install_theme(&mut self, offer: Offer, cx: &mut Context<Self>) {
        if let Some(store) = &mut self.theme_store {
            if store.busy.is_some() {
                return;
            }
            store.busy = Some(offer.source());
        }
        let work = cx
            .background_executor()
            .spawn(async move { install(&offer) });
        cx.spawn(async move |this, cx| {
            let installed = work.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(store) = &mut this.theme_store {
                    store.busy = None;
                }
                match installed {
                    Ok(themes) => this.take_themes(themes),
                    Err(error) => this.say(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_installed(&mut self, source: &str) {
        let from = |theme: &&Theme| theme.source.as_deref() == Some(source);
        let ids: Vec<String> = self
            .themes
            .all
            .iter()
            .filter(from)
            .map(|theme| theme.id.clone())
            .collect();
        for theme in &ids {
            self.themes.remove(theme);
        }
    }

    // ---- Drawing ----

    /// The pictures of the themes, those for the window as it is now first.
    pub fn render_themes(&mut self, cx: &mut Context<Self>, p: Palette) -> Div {
        let light = self.theme().light;
        let mut all = div().flex().flex_col().gap_3();
        for half in [light, !light] {
            let used = self.theme_for(half);
            let own = own_theme(half, self.tint, self.backdrop);
            let list: Vec<Theme> = std::iter::once(own)
                .chain(self.themes.all.iter().filter(|t| t.light == half).cloned())
                .collect();
            let mut cards = div().flex().flex_wrap().gap_2();
            for theme in &list {
                cards = cards.child(self.render_theme_card(theme, theme.id == used.id, cx, p));
            }
            let name = if half { "Light" } else { "Dark" };
            all = all.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(text(name, 11.5, p.text_tertiary).font_weight(FontWeight::SEMIBOLD))
                    .child(cards),
            );
        }
        all
    }

    fn render_theme_card(
        &self,
        theme: &Theme,
        used: bool,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> AnyElement {
        let across = self
            .anchors
            .borrow()
            .get("themes")
            .map_or(700.0, |b| dp(b.size.width));
        let least = if dense() { 124.0 } else { 150.0 };
        let columns = ((across + 8.0) / (least + 8.0)).floor().max(1.0);
        let width = ((across + 8.0) / columns - 8.0).floor();
        let anchor = format!("theme {} {}", theme.id, theme.light);
        let (choose, menu) = (theme.id.clone(), theme.id.clone());
        let (light, at) = (theme.light, anchor.clone());
        let naming = EditTarget::ThemeName(theme.id.clone());
        let editing = self.theme_editor.is_some();
        let name = match self.typing(&naming).filter(|_| !editing) {
            Some(line) => Self::typed_line(line, 12.5, p),
            None => text(theme.name.clone(), 12.5, p.text_primary)
                .truncate()
                .when(used, |el| el.font_weight(FontWeight::SEMIBOLD)),
        };
        div()
            .id(id(anchor.clone()))
            .w(px(width))
            .p(px(6.0))
            .rounded(px(13.0))
            .bg(if used { p.card_selected_bg } else { p.track_bg })
            .when(!used, |el| el.hover(move |s| s.bg(p.button_hover_bg)))
            .cursor_pointer()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(render_miniature(theme))
            .child(
                div()
                    .h(px(20.0))
                    .px(px(3.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(div().min_w_0().child(name))
                    .when(used, |el| {
                        el.child(icon("icons/check.svg", px(13.0), p.accent))
                    }),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.use_theme(&choose, light);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    let place = gpui::Bounds::new(event.position, size(px(0.0), px(0.0)));
                    this.anchors.borrow_mut().insert(at.clone(), place);
                    this.menu = None;
                    this.open_menu(MenuKind::Theme(menu.clone(), light), &at, window);
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    pub fn render_theme_tools(&self, cx: &mut Context<Self>, p: Palette) -> Div {
        let tool = |key: &'static str, glyph: &'static str, label: &'static str| {
            button(key, p)
                .child(icon(glyph, px(13.0), p.accent))
                .child(label)
        };
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(
                tool("make-theme", "icons/appearance.svg", "Change colours").on_click(cx.listener(
                    |this, _, _, cx| {
                        let theme = this.theme();
                        this.edit_theme(&theme);
                        cx.notify();
                    },
                )),
            )
            .child(
                tool("theme-store", "icons/search.svg", "Browse Open VSX").on_click(cx.listener(
                    |this, _, window, cx| {
                        this.open_theme_store(window);
                        cx.notify();
                    },
                )),
            )
            .child(
                tool("import-theme", "icons/folder.svg", "Import…").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.choose_theme_files(cx);
                        cx.notify();
                    },
                )),
            )
    }

    pub fn render_theme_store(
        &mut self,
        window: &gpui::Window,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Option<impl IntoElement + use<>> {
        let store = self.theme_store.as_ref()?;
        let viewport = window.viewport_size();
        let width = (dp(viewport.width) - 24.0).min(620.0);
        let height = (dp(viewport.height) - 60.0).min(600.0);
        let (found, busy) = (store.found.clone(), store.busy.clone());
        let waiting = store.waiting || store.asked.as_ref() != Some(&store.query);
        let hint = "Search themes";
        let line = match self.typing(&EditTarget::StoreSearch) {
            Some((typed, _)) if typed.is_empty() => {
                Self::typed_line((typed, false), 13.0, p).child(text(hint, 13.0, p.text_tertiary))
            }
            Some(line) => Self::typed_line(line, 13.0, p),
            None if store.query.is_empty() => text(hint, 13.0, p.text_tertiary),
            None => text(store.query.clone(), 13.0, p.text_primary),
        };
        let mut list = div().flex().flex_col().gap_1();
        let note = |says: String| {
            text(says, 13.0, p.text_secondary)
                .p_4()
                .flex()
                .justify_center()
        };
        match &found {
            Err(error) => list = list.child(note(error.clone())),
            Ok(found) if found.is_empty() => {
                let says = if waiting {
                    "Looking…"
                } else {
                    "Nothing found"
                };
                list = list.child(note(says.into()));
            }
            Ok(found) => {
                for offer in found {
                    list = list.child(self.render_offer(offer, busy.as_deref(), cx, p));
                }
            }
        }
        Some(
            div()
                .id("store-behind")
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
                        this.close_theme_store();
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
                                                .child(title("Themes from Open VSX", 15.0, p))
                                                .child(source_link("open-vsx.org", STORE.into(), p)),
                                        )
                                        .child(text(
                                            "VS Code themes, made by other people. yap only takes their colours.",
                                            11.5,
                                            p.text_secondary,
                                        )),
                                )
                                .child(
                                    icon_button("close-store", "icons/close.svg", p.text_secondary, p)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.close_theme_store();
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .id("store-search")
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
                                .child(line.flex_1())
                                .when(waiting && found.as_ref().is_ok_and(|f| !f.is_empty()), |el| {
                                    el.child(text("Looking…", 11.5, p.text_tertiary))
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.search_store();
                                    cx.notify();
                                })),
                        )
                        .child(self.scrolling("store", |el| el.child(list)).flex_1().min_h_0()),
                ),
        )
    }

    pub fn close_theme_store(&mut self) {
        self.theme_store = None;
        self.edit = None;
    }

    /// Opens the code of an extension, which the list itself doesn't name.
    fn render_offer_source(
        &self,
        offer: &Offer,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let offer = offer.clone();
        quiet(id(format!("source {}", offer.source())), p)
            .h(px(20.0))
            .px(px(5.0))
            .flex_none()
            .gap(px(4.0))
            .child(text("Source", 11.0, p.accent))
            .child(icon("icons/popout.svg", px(10.0), p.accent))
            .on_click(cx.listener(move |_, _, _, cx| {
                let offer = offer.clone();
                let work = cx
                    .background_executor()
                    .spawn(async move { repository(&offer) });
                cx.spawn(async move |_, cx| {
                    let page = work.await;
                    cx.update(|cx| cx.open_url(&page));
                })
                .detach();
            }))
    }

    fn render_offer(
        &self,
        offer: &Offer,
        busy: Option<&str>,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let source = offer.source();
        let installed: Vec<&Theme> = self
            .themes
            .all
            .iter()
            .filter(|theme| theme.source.as_ref() == Some(&source))
            .take(5)
            .collect();
        let working = busy == Some(source.as_str());
        let pictures = installed.iter().map(|theme| {
            let (choose, light) = (theme.id.clone(), theme.light);
            div()
                .id(id(format!("offered {}", theme.id)))
                .w(px(88.0))
                .cursor_pointer()
                .hover(|s| s.opacity(0.8))
                .child(render_miniature(theme))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.use_theme(&choose, light);
                    cx.notify();
                }))
        });
        let pictures: Vec<_> = pictures.collect();
        let (take, remove) = (offer.clone(), source.clone());
        let action = if working {
            quiet(id(format!("get {source}")), p).px_3().child(text(
                "Installing…",
                12.5,
                p.text_secondary,
            ))
        } else if installed.is_empty() {
            button(id(format!("get {source}")), p)
                .child("Install")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.install_theme(take.clone(), cx);
                    cx.notify();
                }))
        } else {
            quiet(id(format!("remove {source}")), p)
                .px_3()
                .child(text("Remove", 12.5, p.text_secondary))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.remove_installed(&remove);
                    cx.notify();
                }))
        };
        div()
            .p_3()
            .rounded(px(11.0))
            .bg(p.button_bg)
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(title(offer.title.clone(), 13.0, p).truncate())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        text(
                                            format!(
                                                "{} · {} downloads",
                                                offer.namespace,
                                                thousands(offer.downloads)
                                            ),
                                            11.0,
                                            p.text_tertiary,
                                        )
                                        .min_w_0()
                                        .truncate(),
                                    )
                                    .child(self.render_offer_source(offer, cx, p)),
                            )
                            .when(!offer.about.is_empty(), |el| {
                                el.child(
                                    text(offer.about.clone(), 11.5, p.text_secondary).truncate(),
                                )
                            }),
                    )
                    .child(action),
            )
            .when(!pictures.is_empty(), |el| {
                el.child(div().flex().flex_wrap().gap_2().children(pictures))
            })
    }
}
