//! The plugin library: every scanned effect once, with its Mono and Stereo
//! builds together, and what the user keeps track of (plugin-library.json,
//! shared with the WinUI app). Its page lists them beside the ways to narrow
//! them down, or below those in a small window.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use gpui::{
    AnyElement, Bounds, Context, Div, FontWeight, MouseButton, MouseDownEvent, PathPromptOptions,
    Stateful, UniformListScrollHandle, div, prelude::*, uniform_list,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::app::{Edit, EditTarget, YapApp};
use crate::icons::icon;
use crate::menu::{Action, MenuKind};
use crate::scale::{dense, dp, pick, px};
use crate::store::{PluginEntry, plugin_folders, read_data, write_data};
use crate::theme::{Palette, take_keyboard};
use crate::ui::{Tip, button, card, hover_button, icon_button, id, quiet, text};

const SHELF: &str = "plugin-library.json";
const RECENT: usize = 6;
fn row_height() -> f32 {
    pick(50.0, 36.0)
}
/// From this width the ways to narrow the list have a side of their own.
const TWO_PANES: f32 = 860.0;

/// A plugin as people think of it: one name, whatever builds it comes in.
#[derive(Debug, Clone)]
pub struct PluginGroup {
    pub key: String,
    pub name: String,
    pub vendor: String,
    pub categories: Vec<String>,
    /// What each build is for, the one yap adds first.
    pub variants: Vec<(&'static str, Arc<PluginEntry>)>,
    /// Every file it was found in, in lower case.
    files: Vec<String>,
}

impl PluginGroup {
    pub fn preferred(&self) -> &Arc<PluginEntry> {
        &self.variants[0].1
    }

    fn has_format(&self, format: &str) -> bool {
        self.variants
            .iter()
            .any(|(_, entry)| self::format(entry) == format)
    }

    fn is_in(&self, folder: &str) -> bool {
        let folder = format!("{}\\", folder.trim_end_matches('\\').to_lowercase());
        self.files.iter().any(|file| file.starts_with(&folder))
    }

    /// Every word is in its name, vendor, kind or file; "proq" finds Pro-Q.
    fn matches(&self, query: &str) -> bool {
        let plain = |text: &str| text.to_lowercase().replace([' ', '-', '_', '.'], "");
        let all = plain(&format!(
            "{}|{}|{}|{}",
            self.name,
            self.vendor,
            self.categories.join("|"),
            self.files.join("|")
        ));
        query
            .split_whitespace()
            .all(|word| all.contains(&plain(word)))
    }
}

/// The engine's class IDs of VST2 plugins start with "VST2" in ASCII.
fn format(entry: &PluginEntry) -> &'static str {
    if entry.class_id.starts_with("56535432") {
        "VST2"
    } else {
        "VST3"
    }
}

/// The name without its channel layout, and that layout.
fn split_layout(name: &str) -> (&str, Option<&'static str>) {
    for (suffix, label) in [
        (" Mono/Stereo", "Mono in, stereo out"),
        (" Stereo", "Stereo"),
        (" Mono", "Mono"),
    ] {
        if let Some(name) = name.strip_suffix(suffix).filter(|name| !name.is_empty()) {
            return (name, Some(label));
        }
    }
    (name, None)
}

/// VST2 builds share one name and differ by file: "Pro-C 2 (Mono).dll".
fn file_layout(path: &str) -> Option<&'static str> {
    let file = path.rsplit('\\').next()?.to_lowercase();
    let stem = file
        .rsplit_once('.')
        .map_or(file.as_str(), |(stem, _)| stem)
        .replace("_x64", "");
    [
        ("(mono sc)", "Mono, side chain"),
        ("(sc)", "Side chain"),
        ("(mono)", "Mono"),
        ("(stereo)", "Stereo"),
        ("_mono", "Mono"),
        (" mono", "Mono"),
        ("_stereo", "Stereo"),
        (" stereo", "Stereo"),
    ]
    .iter()
    .find(|(suffix, _)| stem.ends_with(suffix))
    .map(|(_, label)| *label)
}

/// Builds for surround speakers do not suit a stereo mic chain.
fn is_surround(name: &str) -> bool {
    let name = name.to_lowercase();
    let last = name.rsplit(' ').next().unwrap_or_default();
    name.contains("ambix")
        || ["5.0", "5.1", "7.1", "quad"]
            .iter()
            .any(|format| last.contains(format))
}

/// What the effect does, from "Fx|Dynamics|Mastering".
fn categories(sub_categories: &str) -> Vec<String> {
    const LAYOUTS: [&str; 11] = [
        "fx",
        "mono",
        "stereo",
        "surround",
        "ambisonics",
        "up-downmix",
        "onlyrt",
        "onlyofflineprocess",
        "noofflineprocess",
        "onlyara",
        "network",
    ];
    let mut found: Vec<String> = Vec::new();
    for part in sub_categories.split('|').map(str::trim) {
        if part.is_empty() || LAYOUTS.contains(&part.to_lowercase().as_str()) {
            continue;
        }
        let part = if part.eq_ignore_ascii_case("eq") {
            "EQ"
        } else {
            part
        };
        if !found.iter().any(|known| known.eq_ignore_ascii_case(part)) {
            found.push(part.to_owned());
        }
    }
    if found.is_empty() {
        vec!["Other".into()]
    } else {
        found
    }
}

/// The same for every build of a plugin; the WinUI app makes the same keys.
pub fn group_key(vendor: &str, name: &str) -> String {
    format!(
        "{}|{}",
        vendor.trim().to_uppercase(),
        split_layout(name.trim()).0.to_uppercase()
    )
}

pub fn group(entries: Vec<PluginEntry>) -> Vec<Arc<PluginGroup>> {
    let mut groups: BTreeMap<String, Vec<Arc<PluginEntry>>> = BTreeMap::new();
    for entry in entries
        .into_iter()
        .filter(|entry| !is_surround(&entry.name))
    {
        groups
            .entry(group_key(&entry.vendor, &entry.name))
            .or_default()
            .push(Arc::new(entry));
    }
    let mut groups: Vec<Arc<PluginGroup>> = groups
        .into_iter()
        .map(|(key, entries)| {
            let mut files: Vec<String> = entries
                .iter()
                .map(|entry| entry.path.to_lowercase())
                .collect();
            files.sort();
            files.dedup();
            let mut variants: Vec<(&'static str, Arc<PluginEntry>)> = entries
                .into_iter()
                .map(|entry| {
                    (
                        split_layout(&entry.name)
                            .1
                            .or_else(|| file_layout(&entry.path))
                            .unwrap_or("Standard"),
                        entry,
                    )
                })
                .collect();
            // The plain build, then what suits a voice; VST3 before VST2.
            let rank = |label: &str| {
                ["Standard", "Mono in, stereo out", "Stereo", "Mono"]
                    .iter()
                    .position(|l| *l == label)
                    .unwrap_or(4)
            };
            variants.sort_by_key(|(label, entry)| {
                (
                    rank(label),
                    format(entry) == "VST2",
                    entry.path.to_lowercase(),
                )
            });
            let mut seen = HashSet::new();
            variants.retain(|(label, _)| seen.insert(*label));
            let first = &variants[0].1;
            Arc::new(PluginGroup {
                key,
                name: split_layout(first.name.trim()).0.to_owned(),
                vendor: if first.vendor.trim().is_empty() {
                    "Unknown vendor".into()
                } else {
                    first.vendor.trim().to_owned()
                },
                categories: categories(&first.sub_categories),
                files,
                variants,
            })
        })
        .collect();
    groups.sort_by_key(|group| group.name.to_lowercase());
    groups
}

/// Lists of [`group_key`]s.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shelf {
    pub favorites: Vec<String>,
    pub hidden: Vec<String>,
    pub recent: Vec<String>,
    pub new: Vec<String>,
}

impl Shelf {
    fn set(list: &mut Vec<String>, key: &str, on: bool) {
        list.retain(|known| known != key);
        if on {
            list.push(key.to_owned());
        }
    }

    fn favorite(&mut self, key: &str, on: bool) {
        Self::set(&mut self.favorites, key, on);
        if on {
            Self::set(&mut self.hidden, key, false);
        }
    }

    fn hide(&mut self, key: &str, on: bool) {
        Self::set(&mut self.hidden, key, on);
        if on {
            Self::set(&mut self.favorites, key, false);
        }
    }

    fn used(&mut self, key: &str) {
        self.recent.retain(|known| known != key);
        self.recent.insert(0, key.to_owned());
        self.recent.truncate(RECENT);
        Self::set(&mut self.new, key, false);
    }

    /// The first scan finds everything; calling all of it new says nothing.
    fn scanned(&mut self, before: &[Arc<PluginGroup>], after: &[Arc<PluginGroup>]) {
        let known: HashSet<&str> = before.iter().map(|group| group.key.as_str()).collect();
        self.new = after
            .iter()
            .filter(|group| !known.is_empty() && !known.contains(group.key.as_str()))
            .map(|group| group.key.clone())
            .collect();
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum View {
    #[default]
    All,
    Favorites,
    Recent,
    New,
    Hidden,
    Folder(String),
    Problems,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Field {
    Vendor,
    Category,
    Format,
}

/// The library, and what its page shows of it.
#[derive(Default)]
pub struct Library {
    pub groups: Vec<Arc<PluginGroup>>,
    pub shelf: Shelf,
    /// Files a scan could not open, and why.
    problems: Vec<(String, String)>,
    pub view: View,
    pub query: String,
    vendor: Option<String>,
    category: Option<String>,
    format: Option<String>,
    persist: bool,
    scroll: UniformListScrollHandle,
}

impl Library {
    pub fn load(persist: bool) -> Self {
        let mut library = Self {
            shelf: read_data(SHELF).unwrap_or_default(),
            persist,
            ..Self::default()
        };
        library.read_scan();
        library
    }

    fn read_scan(&mut self) {
        #[derive(Deserialize)]
        struct Scanned {
            bundle: String,
            problem: Option<String>,
        }
        self.groups = group(read_data("plugin-scan.json").unwrap_or_default());
        let files: Vec<Scanned> = read_data("plugin-scan-cache.json").unwrap_or_default();
        self.problems = files
            .into_iter()
            .filter_map(|file| Some((file.bundle, file.problem?)))
            .collect();
    }

    /// Takes in what a scan found.
    pub fn rescanned(&mut self) {
        let before = std::mem::take(&mut self.groups);
        self.read_scan();
        let after = self.groups.clone();
        self.change(|shelf| shelf.scanned(&before, &after));
    }

    fn change(&mut self, change: impl FnOnce(&mut Shelf)) {
        let before = self.shelf.clone();
        change(&mut self.shelf);
        if self.persist && self.shelf != before {
            write_data(SHELF, &json!(self.shelf));
        }
    }

    pub fn is_favorite(&self, key: &str) -> bool {
        self.shelf.favorites.iter().any(|known| known == key)
    }

    pub fn toggle_favorite(&mut self, key: &str) {
        let on = !self.is_favorite(key);
        self.change(|shelf| shelf.favorite(key, on));
    }

    pub fn hide(&mut self, key: &str, on: bool) {
        self.change(|shelf| shelf.hide(key, on));
    }

    pub fn used(&mut self, entry: &PluginEntry) {
        let key = group_key(&entry.vendor, &entry.name);
        self.change(|shelf| shelf.used(&key));
    }

    pub fn find(&self, key: &str) -> Option<&Arc<PluginGroup>> {
        self.groups.iter().find(|group| group.key == key)
    }

    /// The groups in one of the shelf's lists, in its order.
    fn listed(&self, keys: &[String]) -> Vec<Arc<PluginGroup>> {
        keys.iter()
            .filter_map(|key| self.find(key).cloned())
            .collect()
    }

    /// What "Add effect" offers: favorites, those used lately, and the rest.
    pub fn offered(&self) -> [Vec<Arc<PluginGroup>>; 3] {
        let mut favorites = self.listed(&self.shelf.favorites);
        favorites.sort_by_key(|group| group.name.to_lowercase());
        let hidden = |key: &String| self.shelf.hidden.contains(key);
        let recent: Vec<_> = self
            .listed(&self.shelf.recent)
            .into_iter()
            .filter(|group| !self.shelf.favorites.contains(&group.key) && !hidden(&group.key))
            .collect();
        let rest = self
            .groups
            .iter()
            .filter(|group| {
                !hidden(&group.key)
                    && !self.shelf.favorites.contains(&group.key)
                    && !recent.iter().any(|known| known.key == group.key)
            })
            .cloned()
            .collect();
        [favorites, recent, rest]
    }

    fn in_view(&self, view: &View) -> Vec<Arc<PluginGroup>> {
        match view {
            View::All => self.groups.clone(),
            View::Favorites => self.listed(&self.shelf.favorites),
            View::Recent => self.listed(&self.shelf.recent),
            View::New => self.listed(&self.shelf.new),
            View::Hidden => self.listed(&self.shelf.hidden),
            View::Folder(folder) => self
                .groups
                .iter()
                .filter(|group| group.is_in(folder))
                .cloned()
                .collect(),
            View::Problems => Vec::new(),
        }
    }

    fn count(&self, view: &View) -> usize {
        if *view == View::Problems {
            self.problems.len()
        } else {
            self.in_view(view).len()
        }
    }

    fn passes(&self, group: &PluginGroup, skip: Option<Field>) -> bool {
        let is = |field: Field, wanted: &Option<String>, has: &dyn Fn(&str) -> bool| {
            skip == Some(field) || wanted.as_deref().is_none_or(has)
        };
        is(Field::Vendor, &self.vendor, &|vendor| {
            group.vendor.eq_ignore_ascii_case(vendor)
        }) && is(Field::Category, &self.category, &|category| {
            group
                .categories
                .iter()
                .any(|c| c.eq_ignore_ascii_case(category))
        }) && is(Field::Format, &self.format, &|format| {
            group.has_format(format)
        })
    }

    fn shown(&self, query: &str) -> Vec<Arc<PluginGroup>> {
        let mut shown = self.in_view(&self.view);
        shown.retain(|group| self.passes(group, None) && group.matches(query));
        shown
    }

    pub fn chosen(&self, field: Field) -> Option<&str> {
        match field {
            Field::Vendor => self.vendor.as_deref(),
            Field::Category => self.category.as_deref(),
            Field::Format => self.format.as_deref(),
        }
    }

    pub fn choose(&mut self, field: Field, value: Option<String>) {
        match field {
            Field::Vendor => self.vendor = value,
            Field::Category => self.category = value,
            Field::Format => self.format = value,
        }
        self.show_top();
    }

    pub fn show(&mut self, view: View) {
        self.view = view;
        self.show_top();
    }

    pub fn show_top(&mut self) {
        self.scroll = UniformListScrollHandle::new();
    }

    /// What `field` can narrow the current view to, with how many that leaves.
    pub fn options(&self, field: Field) -> Vec<(String, usize)> {
        let mut found: BTreeMap<String, (String, usize)> = BTreeMap::new();
        for group in self
            .in_view(&self.view)
            .iter()
            .filter(|group| self.passes(group, Some(field)))
        {
            let names: Vec<&str> = match field {
                Field::Vendor => vec![&group.vendor],
                Field::Category => group.categories.iter().map(String::as_str).collect(),
                Field::Format => ["VST3", "VST2"]
                    .into_iter()
                    .filter(|format| group.has_format(format))
                    .collect(),
            };
            for name in names {
                found
                    .entry(name.to_lowercase())
                    .or_insert_with(|| (name.to_owned(), 0))
                    .1 += 1;
            }
        }
        found.into_values().collect()
    }

    fn is_narrowed(&self) -> bool {
        self.vendor.is_some() || self.category.is_some() || self.format.is_some()
    }
}

/// The last two parts of a path, which tell the usual folders apart.
fn folder_name(path: &str) -> String {
    let mut parts: Vec<&str> = path.trim_end_matches('\\').rsplit('\\').take(2).collect();
    parts.reverse();
    parts.join("\\")
}

impl YapApp {
    /// The views to choose from: name, icon and how many are in each.
    pub fn library_views(&self) -> Vec<(View, String, &'static str, usize)> {
        let views = [
            (View::All, "All plugins", "icons/plugin.svg"),
            (View::Favorites, "Favorites", "icons/star.svg"),
            (View::Recent, "Recently used", "icons/reset.svg"),
            (View::New, "New", "icons/sparkle.svg"),
            (View::Hidden, "Switched off", "icons/power.svg"),
            (View::Problems, "Did not open", "icons/info.svg"),
        ];
        views
            .into_iter()
            .map(|(view, name, glyph)| {
                (
                    view.clone(),
                    name.to_owned(),
                    glyph,
                    self.library.count(&view),
                )
            })
            // Only worth a line when there is something in them.
            .filter(|(view, _, _, count)| {
                *count > 0
                    || matches!(view, View::All | View::Favorites)
                    || *view == self.library.view
            })
            .collect()
    }

    pub fn library_folders(&self) -> Vec<(View, String, usize)> {
        let extra = self.prefs.text("PluginPaths").unwrap_or_default();
        plugin_folders(extra)
            .into_iter()
            .filter(|folder| folder.is_dir() || self.is_own_folder(&folder.to_string_lossy()))
            .map(|folder| {
                let path = folder.to_string_lossy().into_owned();
                let view = View::Folder(path.clone());
                let count = self.library.count(&view);
                (view, folder_name(&path), count)
            })
            .collect()
    }

    /// Added by the user, rather than one of the usual places.
    fn is_own_folder(&self, path: &str) -> bool {
        self.prefs
            .text("PluginPaths")
            .unwrap_or_default()
            .lines()
            .any(|line| line.trim() == path)
    }

    pub fn library_view_name(&self) -> String {
        let view = &self.library.view;
        match view {
            View::Folder(path) => folder_name(path),
            _ => self
                .library_views()
                .into_iter()
                .find(|(v, ..)| v == view)
                .map_or_else(String::new, |(_, name, ..)| name),
        }
    }

    pub fn add_plugin_folder(&mut self, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = answer.await {
                let _ = this.update(cx, |this, cx| {
                    this.set_plugin_paths(|all| {
                        for path in paths {
                            let path = path.to_string_lossy().into_owned();
                            if !all.contains(&path) {
                                all.push(path);
                            }
                        }
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn edit_library_search(&mut self, window: &gpui::Window) {
        take_keyboard(window);
        let text = self.library.query.clone();
        self.edit = Some(Edit {
            target: EditTarget::PluginSearch,
            text,
            selected: false,
        });
    }

    fn render_library_side(&mut self, cx: &mut Context<Self>, p: Palette) -> Div {
        let current = self.library.view.clone();
        let line =
            |view: View, name: String, glyph: &'static str, count: usize, group: Option<String>| {
                let on = view == current;
                let key = format!("library {view:?}");
                let hover = if on {
                    p.card_selected_bg
                } else {
                    p.quiet_hover_bg
                };
                hover_button(id(key), hover)
                    .w_full()
                    .flex_none()
                    .px_2()
                    .gap_2()
                    .justify_start()
                    .when(on, |el| el.bg(p.card_selected_bg))
                    .child(icon(
                        glyph,
                        px(15.0),
                        if on { p.accent } else { p.text_secondary },
                    ))
                    .child(
                        text(name, 12.5, p.text_primary)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(on, |el| el.font_weight(FontWeight::SEMIBOLD)),
                    )
                    .child(
                        text(count.to_string(), 11.5, p.text_tertiary)
                            .flex_none()
                            // Makes way for the button to remove it.
                            .when_some(group, |el, group| {
                                el.group_hover(group, |s| s.opacity(0.0))
                            }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.library.show(view.clone());
                        cx.notify();
                    }))
            };
        let views: Vec<_> = self
            .library_views()
            .into_iter()
            .map(|(view, name, glyph, count)| line(view, name, glyph, count, None))
            .collect();
        let folders: Vec<_> = self
            .library_folders()
            .into_iter()
            .map(|(view, name, count)| {
                let View::Folder(path) = view.clone() else {
                    unreachable!()
                };
                let own = self.is_own_folder(&path);
                let group = format!("folder {path}");
                let tip = path.clone();
                let row = line(
                    view,
                    name,
                    "icons/folder.svg",
                    count,
                    own.then(|| group.clone()),
                )
                .relative()
                .tooltip(move |_, cx| cx.new(|_| Tip(tip.clone().into(), p)).into())
                .when(own, |el| {
                    let key = id(format!("remove {path}"));
                    el.child(
                        icon_button(key, "icons/close.svg", p.text_secondary, p)
                            .absolute()
                            .top(px(5.0))
                            .right(px(4.0))
                            .size(px(24.0))
                            .opacity(0.0)
                            .group_hover(group.clone(), |s| s.opacity(1.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if this.library.view == View::Folder(path.clone()) {
                                    this.library.show(View::All);
                                }
                                this.set_plugin_paths(|paths| paths.retain(|p| p.trim() != path));
                                cx.notify();
                            })),
                    )
                });
                div().group(group).flex_none().child(row)
            })
            .collect();
        let add = quiet("add-folder", p)
            .w_full()
            .flex_none()
            .px_2()
            .gap_2()
            .justify_start()
            .child(icon("icons/plus.svg", px(15.0), p.accent))
            .child(text("Add a folder", 12.5, p.accent))
            .on_click(cx.listener(|this, _, _, cx| this.add_plugin_folder(cx)));
        self.scrolling("library-side", move |el| {
            el.flex()
                .flex_col()
                .gap(px(2.0))
                .children(views)
                .child(
                    text("Folders", 11.5, p.text_tertiary)
                        .font_weight(FontWeight::SEMIBOLD)
                        .px_2()
                        .pt_4()
                        .pb_1(),
                )
                .children(folders)
                .child(add)
        })
        .w(px(236.0))
        .flex_none()
    }

    fn render_library_search(&mut self, cx: &mut Context<Self>, p: Palette) -> Stateful<Div> {
        let typing = self.typing(&EditTarget::PluginSearch);
        let query = typing
            .as_ref()
            .map_or(&self.library.query, |(text, _)| text)
            .clone();
        div()
            .id("library-search")
            .flex_1()
            .min_w(px(160.0))
            .h(px(36.0))
            .px_3()
            .rounded(px(9.0))
            .bg(p.button_bg)
            .cursor_text()
            .flex()
            .items_center()
            .gap_2()
            .child(icon("icons/search.svg", px(14.0), p.text_secondary))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(match typing {
                        Some(line) => Self::typed_line(line, 13.0, p),
                        None if query.is_empty() => text("Search plugins", 13.0, p.text_tertiary),
                        None => text(query.clone(), 13.0, p.text_primary),
                    }),
            )
            .when(!query.is_empty(), |el| {
                el.child(
                    icon_button("clear-search", "icons/close.svg", p.text_secondary, p)
                        .size(px(24.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.library.query.clear();
                            this.library.show_top();
                            this.edit_library_search(window);
                            cx.stop_propagation();
                            cx.notify();
                        })),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    if this.typing(&EditTarget::PluginSearch).is_none() {
                        this.edit_library_search(window);
                    }
                    cx.notify();
                }),
            )
    }

    pub fn render_library(&mut self, cx: &mut Context<Self>, p: Palette) -> AnyElement {
        let width = self
            .anchors
            .borrow()
            .get("library")
            .map_or(1000.0, |b| dp(b.size.width));
        let two = width >= TWO_PANES;
        let (scanning, message) = {
            let scan = self.scan.lock().unwrap();
            (scan.running, scan.message.clone())
        };
        let query = self
            .typing(&EditTarget::PluginSearch)
            .map_or_else(|| self.library.query.clone(), |(text, _)| text);
        let problems = self.library.view == View::Problems;
        let shown = self.library.shown(&query);
        let count = if problems {
            self.library.problems.len()
        } else {
            shown.len()
        };

        let rescan = button("rescan", p)
            .h(px(36.0))
            .child(icon("icons/reset.svg", px(13.0), p.text_secondary))
            .when(two, |el| {
                el.child(if scanning {
                    "Looking…"
                } else {
                    "Look for new plugins"
                })
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.scan();
                cx.notify();
            }));
        let status = if scanning || (!message.is_empty() && self.library.groups.is_empty()) {
            message
        } else if problems {
            "These files could not be opened. Update or reinstall them, then look again.".into()
        } else {
            format!("{count} {}", if count == 1 { "plugin" } else { "plugins" })
        };
        let mut filters = div().flex_none().flex().flex_wrap().items_center().gap_2();
        if !two {
            let label = self.library_view_name();
            filters = filters.child(
                self.picker("library-view", MenuKind::LibraryView, None, label, cx, p)
                    .w(px(168.0)),
            );
        }
        if !problems {
            let fields = [
                (Field::Vendor, "library-vendor", "Any vendor"),
                (Field::Category, "library-kind", "Any type"),
                (Field::Format, "library-format", "VST3 and VST2"),
            ];
            for (field, key, any) in fields {
                let chosen = self.library.chosen(field).map(str::to_owned);
                // Nothing to choose between.
                if chosen.is_none() && self.library.options(field).len() < 2 {
                    continue;
                }
                let on = chosen.is_some();
                let label = chosen.unwrap_or_else(|| any.into());
                filters = filters.child(
                    self.picker(key, MenuKind::LibraryFilter(field), None, label, cx, p)
                        .w(px(if two { 158.0 } else { 140.0 }))
                        .when(on, |el| el.text_color(p.accent)),
                );
            }
            if self.library.is_narrowed() {
                filters = filters.child(
                    quiet("clear-filters", p)
                        .px_3()
                        .child(text("Clear", 12.5, p.text_secondary))
                        .on_click(cx.listener(|this, _, _, cx| {
                            for field in [Field::Vendor, Field::Category, Field::Format] {
                                this.library.choose(field, None);
                            }
                            cx.notify();
                        })),
                );
            }
        }
        filters = filters.child(
            text(status, 12.0, p.text_secondary)
                .flex_1()
                .min_w(px(80.0))
                .truncate()
                .text_right()
                .pr_2(),
        );

        let empty = if count > 0 {
            None
        } else if self.library.groups.is_empty() {
            Some("No plugins found yet. Look for new plugins, or add the folder yours are in.")
        } else if !query.trim().is_empty() || self.library.is_narrowed() {
            Some("Nothing matches")
        } else {
            Some(match self.library.view {
                View::Favorites => "Star a plugin to keep it at the top of Add effect",
                View::Folder(_) => "No plugins in this folder",
                _ => "Nothing here",
            })
        };
        let wide = width - if two { 260.0 } else { 0.0 } >= 640.0;
        let scroll = self.library.scroll.clone();
        let rows = uniform_list(
            "library-rows",
            count,
            cx.processor(
                move |this, range: std::ops::Range<usize>, window: &mut gpui::Window, cx| {
                    let rows: Vec<AnyElement> = range
                        .filter_map(|index| {
                            if problems {
                                this.render_problem(index, cx, p)
                            } else {
                                Some(this.render_library_row(shown.get(index)?, wide, cx, p))
                            }
                        })
                        .collect();
                    // These are drawn after the page asked for its next frame.
                    if this.animating {
                        window.request_animation_frame();
                    }
                    rows
                },
            ),
        )
        .size_full()
        .track_scroll(&scroll);
        let list = card(p)
            .relative()
            .flex_1()
            .min_h_0()
            .p_1()
            .overflow_hidden()
            .map(|el| match empty {
                Some(message) => el.flex().items_center().justify_center().p_4().child(text(
                    message,
                    13.0,
                    p.text_secondary,
                )),
                None => el.child(rows),
            });
        let search = self.render_library_search(cx, p);
        let main = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(search)
                    .child(rescan),
            )
            .child(filters)
            .child(list);
        div()
            .size_full()
            .px_3()
            .pb_3()
            .child(
                div()
                    .relative()
                    .size_full()
                    .max_w(px(1240.0))
                    .mx_auto()
                    .child(self.track("library"))
                    .flex()
                    .gap_4()
                    .when(two, |el| el.child(self.render_library_side(cx, p)))
                    .child(main),
            )
            .into_any_element()
    }

    fn render_library_row(
        &mut self,
        group: &Arc<PluginGroup>,
        wide: bool,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> AnyElement {
        let has = |list: &[String]| list.contains(&group.key);
        let shelf = &self.library.shelf;
        let (favorite, hidden, new) = (has(&shelf.favorites), has(&shelf.hidden), has(&shelf.new));
        let anchor = format!("plugin {}", group.key);
        let hover = format!("hover {anchor}");
        let open = self
            .menu
            .as_ref()
            .is_some_and(|menu| menu.kind == MenuKind::Plugin(group.key.clone()));
        let ink = if hidden {
            p.text_tertiary
        } else {
            p.text_primary
        };
        let builds = (group.variants.len() > 1).then(|| {
            group
                .variants
                .iter()
                .map(|(label, _)| *label)
                .collect::<Vec<_>>()
                .join(" · ")
        });
        let kinds = group
            .categories
            .iter()
            .take(2)
            .cloned()
            .collect::<Vec<_>>()
            .join(" · ");
        let detail = if wide {
            builds.unwrap_or_default()
        } else {
            format!("{} · {kinds}", group.vendor)
        };
        let (star, add, more, right) = (
            group.key.clone(),
            group.preferred().clone(),
            group.key.clone(),
            group.key.clone(),
        );
        let (more_anchor, spot) = (anchor.clone(), format!("{anchor} spot"));
        let key = group.key.clone();
        let switch = self.switch(&anchor, !hidden, cx, p, move |this, on| {
            this.library.hide(&key, !on)
        });
        div()
            .id(id(format!("row {anchor}")))
            .group(hover.clone())
            .h(px(row_height()))
            .w_full()
            .px_2()
            .rounded(px(10.0))
            .flex()
            .items_center()
            .gap_3()
            .map(|el| {
                if open {
                    el.bg(p.quiet_hover_bg)
                } else {
                    el.hover(move |s| s.bg(p.quiet_hover_bg))
                }
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    let at = Bounds::new(event.position, gpui::size(px(1.0), px(1.0)));
                    this.anchors.borrow_mut().insert(spot.clone(), at);
                    this.menu = None;
                    this.open_menu(MenuKind::Plugin(right.clone()), &spot, window);
                    cx.notify();
                }),
            )
            .child(
                icon_button(
                    id(format!("star {anchor}")),
                    if favorite {
                        "icons/star-full.svg"
                    } else {
                        "icons/star.svg"
                    },
                    if favorite { p.accent } else { p.text_tertiary },
                    p,
                )
                .when(!favorite, |el| {
                    el.opacity(0.45)
                        .group_hover(hover.clone(), |s| s.opacity(1.0))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.library.toggle_favorite(&star);
                    cx.notify();
                })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                text(group.name.clone(), 13.5, ink)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .min_w_0()
                                    .truncate(),
                            )
                            .when(!detail.is_empty() && dense(), |el| {
                                el.child(
                                    text(detail.clone(), 11.0, p.text_tertiary)
                                        .min_w_0()
                                        .truncate(),
                                )
                            })
                            .when(new, |el| {
                                el.child(
                                    text("New", 10.5, p.accent)
                                        .flex_none()
                                        .px(px(6.0))
                                        .rounded(px(5.0))
                                        .bg(p.accent.opacity(0.14))
                                        .font_weight(FontWeight::SEMIBOLD),
                                )
                            }),
                    )
                    .when(!detail.is_empty() && !dense(), |el| {
                        el.child(text(detail.clone(), 11.5, p.text_tertiary).truncate())
                    }),
            )
            .when(wide, |el| {
                el.child(
                    text(group.vendor.clone(), 12.5, p.text_secondary)
                        .w(px(130.0))
                        .flex_none()
                        .truncate(),
                )
                .child(
                    text(kinds, 12.5, p.text_secondary)
                        .w(px(140.0))
                        .flex_none()
                        .truncate(),
                )
            })
            .child(
                quiet(id(format!("add {anchor}")), p)
                    .px_2()
                    .gap_1()
                    .flex_none()
                    .child(icon("icons/plus.svg", px(13.0), p.accent))
                    .when(wide, |el| {
                        el.child(text("Add", 12.5, p.accent).font_weight(FontWeight::SEMIBOLD))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run(Action::AddPlugin(add.clone()), window, cx);
                    })),
            )
            .child(
                icon_button(
                    id(format!("more {anchor}")),
                    "icons/more.svg",
                    p.text_secondary,
                    p,
                )
                .relative()
                .size(px(28.0))
                .when(!open, |el| {
                    el.opacity(0.0).group_hover(hover, |s| s.opacity(1.0))
                })
                .child(self.track(anchor))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_menu(MenuKind::Plugin(more.clone()), &more_anchor, window);
                    cx.notify();
                })),
            )
            .child(
                // Whether Add effect offers it.
                div()
                    .id(id(format!("offer {}", group.key)))
                    .flex_none()
                    .tooltip(move |_, cx| {
                        let help = if hidden {
                            "Left out of Add effect"
                        } else {
                            "Offered in Add effect"
                        };
                        cx.new(|_| Tip(help.into(), p)).into()
                    })
                    .child(switch),
            )
            .into_any_element()
    }

    fn render_problem(
        &self,
        index: usize,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Option<AnyElement> {
        let (path, reason) = self.library.problems.get(index)?.clone();
        let file = path.rsplit('\\').next().unwrap_or(&path).to_owned();
        Some(
            quiet(id(format!("problem {path}")), p)
                .h(px(row_height()))
                .w_full()
                .px_3()
                .gap_3()
                .justify_start()
                .child(icon("icons/info.svg", px(15.0), p.amber))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(text(file, 13.0, p.text_primary).truncate())
                        .child(text(reason, 11.5, p.text_tertiary).truncate()),
                )
                .child(icon("icons/folder.svg", px(14.0), p.text_tertiary))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run(Action::ShowFile(path.clone()), window, cx);
                }))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, class: &str, name: &str, vendor: &str, kinds: &str) -> PluginEntry {
        PluginEntry {
            path: path.into(),
            class_id: class.into(),
            name: name.into(),
            vendor: vendor.into(),
            sub_categories: kinds.into(),
            version: String::new(),
        }
    }

    fn library() -> Library {
        Library {
            groups: group(vec![
                entry(
                    r"C:\VST3\Waves.vst3",
                    "1",
                    "CLA-76 Mono",
                    "Waves",
                    "Fx|Dynamics",
                ),
                entry(
                    r"C:\VST3\Waves.vst3",
                    "2",
                    "CLA-76 Stereo",
                    "Waves",
                    "Fx|Dynamics",
                ),
                entry(
                    r"C:\VST3\Waves.vst3",
                    "3",
                    "CLA-76 Mono/Stereo",
                    "Waves",
                    "Fx|Dynamics",
                ),
                entry(
                    r"C:\VST3\Waves.vst3",
                    "4",
                    "B360 5.1/Quad",
                    "Waves",
                    "Fx|Surround",
                ),
                entry(
                    r"C:\VST2\FabFilter Pro-Q 3.dll",
                    "565354320001",
                    "FabFilter Pro-Q 3",
                    "FabFilter",
                    "Fx|Eq",
                ),
                entry(
                    r"C:\VST3\FabFilter Pro-Q 3.vst3",
                    "5",
                    "FabFilter Pro-Q 3",
                    "FabFilter",
                    "Fx|EQ|Mastering",
                ),
                entry(
                    r"C:\VST2\rnnoise_mono.dll",
                    "565354320002",
                    "RNNoise",
                    "werman",
                    "",
                ),
                entry(
                    r"C:\VST2\rnnoise_stereo.dll",
                    "565354320003",
                    "RNNoise",
                    "werman",
                    "",
                ),
            ]),
            ..Library::default()
        }
    }

    #[test]
    fn a_plugin_is_listed_once() {
        let library = library();
        let names: Vec<&str> = library.groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["CLA-76", "FabFilter Pro-Q 3", "RNNoise"]);
        let builds = |i: usize| {
            library.groups[i]
                .variants
                .iter()
                .map(|v| v.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(builds(0), ["Mono in, stereo out", "Stereo", "Mono"]);
        assert_eq!(library.groups[0].preferred().class_id, "3");
        assert_eq!(
            (builds(1), format(library.groups[1].preferred())),
            (vec!["Standard"], "VST3")
        );
        assert_eq!(builds(2), ["Stereo", "Mono"]);
        assert_eq!(library.groups[1].categories, ["EQ", "Mastering"]);
        // The key the WinUI app saved.
        assert_eq!(library.groups[1].key, "FABFILTER|FABFILTER PRO-Q 3");
    }

    #[test]
    fn narrows_by_words_folder_and_kind() {
        let mut library = library();
        let names = |library: &Library, query: &str| {
            library
                .shown(query)
                .iter()
                .map(|g| g.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&library, "proq fab"), ["FabFilter Pro-Q 3"]);
        assert_eq!(names(&library, "cla76"), ["CLA-76"]);
        assert_eq!(
            library.options(Field::Vendor),
            [
                ("FabFilter".into(), 1),
                ("Waves".into(), 1),
                ("werman".into(), 1)
            ]
        );
        library.show(View::Folder(r"c:\vst2".into()));
        assert_eq!(names(&library, ""), ["FabFilter Pro-Q 3", "RNNoise"]);
        library.choose(Field::Category, Some("Other".into()));
        assert_eq!(names(&library, ""), ["RNNoise"]);
        assert_eq!(
            folder_name(r"C:\Program Files\Common Files\VST3"),
            r"Common Files\VST3"
        );
    }

    #[test]
    fn the_shelf_keeps_track() {
        let mut library = library();
        let (cla, proq, rnn) = (
            "WAVES|CLA-76",
            "FABFILTER|FABFILTER PRO-Q 3",
            "WERMAN|RNNOISE",
        );
        library.toggle_favorite(cla);
        library.used(&entry("", "", "RNNoise", "werman", ""));
        library.hide(proq, true);
        let offered = library
            .offered()
            .map(|part| part.iter().map(|g| g.key.clone()).collect::<Vec<_>>());
        assert_eq!(
            offered,
            [vec![cla.to_owned()], vec![rnn.to_owned()], vec![]]
        );
        // Switched off is no favorite, and a favorite is not switched off.
        library.hide(cla, true);
        assert!(library.shelf.favorites.is_empty());
        library.toggle_favorite(cla);
        assert_eq!(library.shelf.hidden, [proq]);
        let after = library.groups.clone();
        library.shelf.scanned(&after[1..], &after);
        assert_eq!(library.shelf.new, [cla]);
        library.shelf.scanned(&[], &after);
        assert!(library.shelf.new.is_empty());
    }
}
