//! Presets for headphones: thousands from AutoEq, found by name, and the
//! user's own. The list and a preset are fetched only when asked for; what was
//! used once is kept, so the wheel over the dropdown switches at once.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Context, FontWeight, ScrollEvent, Stateful, Window, div, prelude::*};
use serde_json::json;

use crate::app::{ChainTarget, MainTab, YapApp};
use crate::autoeq;
use crate::chain_types::EffectConfig;
use crate::icons::icon;
use crate::menu::{Action, Item, MenuKind, item};
use crate::rows::Spring;
use crate::scale::{dp, px};
use crate::store::{data_folder, write_atomic};
use crate::theme::Palette;
use crate::ui::{Tip, button, text};
use crate::update::curl;

/// Every preset by name, and the presets themselves.
const RESULTS: &str = "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results/";
/// The list as it was last fetched, and how long it is used without asking.
const KEPT_LIST: &str = "autoeq-index.md";
const FRESH: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// A list shorter than this is something else.
const FEWEST: usize = 100;
/// How many search results show.
const MOST_FOUND: usize = 80;
/// The setting with the user's presets, and how many are kept.
const MINE: &str = "HeadphoneTunings";
const MOST_MINE: usize = 24;
const HEIGHT: f32 = 34.0;
const KEY: &str = "import-eq";
/// A page that began scrolling keeps scrolling for this long, though the
/// dropdown comes under the pointer.
const SAME_SCROLL: Duration = Duration::from_millis(350);

/// A preset AutoEq has: whose measurement of which headphones.
#[derive(Debug, Clone, PartialEq)]
pub struct Tuning {
    name: String,
    by: String,
    form: &'static str,
    /// Its folder, as part of an address.
    path: String,
    /// The first of its headphones, which is the one AutoEq recommends.
    best: bool,
    /// Others measured the same headphones.
    rivals: bool,
    /// What a search looks through.
    letters: String,
}

impl Tuning {
    fn label(&self) -> String {
        if self.best {
            self.name.clone()
        } else {
            format!("{} · {}", self.name, self.by)
        }
    }
}

#[derive(Debug, Clone)]
pub enum TuningAction {
    /// Opens the searchable preset dropdown on the Headphones page.
    Open,
    /// One of the user's own, or none.
    Use(Option<String>),
    Get(Arc<Tuning>),
    Forget(String),
    Retry,
}

#[derive(Default)]
pub struct Tunings {
    all: Vec<Arc<Tuning>>,
    fetching: bool,
    problem: Option<String>,
    /// The name of the one on its way, and how many were asked for: only the
    /// last one is wanted.
    getting: Option<String>,
    asked: usize,
    mine: Vec<EffectConfig>,
    /// Which name the dropdown shows, while it rolls to the next.
    roll: Option<Spring>,
    /// Parts of a notch, which touchpads send.
    wheel: f32,
    /// Where the page around it was scrolled to, and when that changed.
    page: Option<(f32, Instant)>,
}

impl Tunings {
    pub fn load(prefs: &crate::store::Prefs) -> Self {
        let mine: Option<Vec<EffectConfig>> = prefs
            .get(MINE)
            .and_then(|saved| serde_json::from_value(saved.clone()).ok());
        let mut mine = mine.unwrap_or_default();
        mine.retain(|effect| effect.label.is_some());
        Self {
            mine,
            ..Default::default()
        }
    }

    fn forget_wanted(&mut self) {
        self.asked += 1;
        self.getting = None;
    }
}

/// Only what tells names apart: "HD 650", "hd650" and "HD-650" are the same.
fn letters(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// `- [HD 650](./oratory1990/over-ear/HD%20650) by oratory1990`: the name, the
/// folder and who measured it.
fn read_line(line: &str) -> Option<(&str, &str, &str)> {
    let (name, rest) = line.strip_prefix("- [")?.split_once("](./")?;
    // Spaces in the address are written as %20.
    let (link, by) = rest.split_once(' ').unwrap_or((rest, ""));
    let path = link.strip_suffix(')')?;
    // It becomes part of an address: nothing that leads elsewhere.
    let plain = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "%+'.&!,$()_~-".contains(c))
    };
    let whole = path.split('/').count() == 3 && path.split('/').all(plain);
    (whole && !name.is_empty()).then(|| (name, path, by.strip_prefix("by ").unwrap_or(by)))
}

fn read_list(text: &str) -> Vec<Arc<Tuning>> {
    let mut all: Vec<Tuning> = Vec::new();
    for (name, path, by) in text.lines().filter_map(read_line) {
        let form = ["Over-ear", "In-ear", "Earbud"].into_iter().find(|form| {
            let folder = path.split('/').nth(1).unwrap_or_default();
            folder.ends_with(&form.to_lowercase())
        });
        let form = form.unwrap_or("Headphones");
        let best = all.last().is_none_or(|before| before.name != name);
        if let Some(before) = all.last_mut().filter(|_| !best) {
            before.rivals = true;
        }
        all.push(Tuning {
            name: name.to_owned(),
            by: by.to_owned(),
            form,
            path: path.to_owned(),
            best,
            rivals: !best,
            letters: format!("{} {} {}", letters(name), letters(by), letters(form)),
        });
    }
    all.into_iter().map(Arc::new).collect()
}

/// The presets with every word of `query` in them, the shortest names first:
/// "HD 650" comes before "HD 650 (worn earpads)".
fn find(all: &[Arc<Tuning>], query: &str) -> Vec<Arc<Tuning>> {
    let words: Vec<String> = query.split_whitespace().map(letters).collect();
    let mut found: Vec<&Arc<Tuning>> = all
        .iter()
        .filter(|tuning| words.iter().all(|word| tuning.letters.contains(word)))
        .collect();
    found.sort_by_key(|tuning| tuning.name.chars().count());
    found.into_iter().take(MOST_FOUND).cloned().collect()
}

/// The list, from this PC while it is fresh. Slow.
fn fetch_list() -> Result<Vec<Arc<Tuning>>, String> {
    let kept: PathBuf = data_folder().join(KEPT_LIST);
    let read = || {
        let list = read_list(&std::fs::read_to_string(&kept).ok()?);
        (list.len() >= FEWEST).then_some(list)
    };
    let age = std::fs::metadata(&kept).and_then(|file| file.modified());
    let fresh = age.is_ok_and(|at| at.elapsed().is_ok_and(|age| age < FRESH));
    if let Some(list) = fresh.then(read).flatten() {
        return Ok(list);
    }
    let address = format!("{RESULTS}INDEX.md");
    let limits = [
        "--compressed",
        "--max-time",
        "60",
        "--max-filesize",
        "8000000",
    ];
    let arguments: Vec<&str> = limits.into_iter().chain([address.as_str()]).collect();
    let answer = curl(&arguments).ok();
    let text = answer.map(|answer| String::from_utf8_lossy(&answer).into_owned());
    let list = text.as_deref().map(read_list).unwrap_or_default();
    if list.len() < FEWEST {
        // An old list is better than none.
        return read().ok_or_else(|| "AutoEq can't be reached".into());
    }
    if let Some(text) = text {
        // Without the copy it is fetched again next time.
        let _ = write_atomic(&kept, &text);
    }
    Ok(list)
}

/// Where the text of a preset is: a file in its folder, with the same name.
fn address(tuning: &Tuning) -> String {
    let file = tuning.path.rsplit('/').next().unwrap_or_default();
    format!("{RESULTS}{}/{file}%20ParametricEQ.txt", tuning.path)
}

/// A preset as an effect. Slow.
fn fetch(tuning: &Tuning) -> Result<(EffectConfig, usize), String> {
    let name = &tuning.name;
    let address = address(tuning);
    // Brackets in an address mean something to curl.
    let arguments = [
        "--globoff",
        "--max-time",
        "30",
        "--max-filesize",
        "65536",
        &address,
    ];
    let answer =
        curl(&arguments).map_err(|_| format!("The preset for {name} can't be reached."))?;
    let profile = autoeq::parse(&String::from_utf8_lossy(&answer))
        .map_err(|_| format!("The preset for {name} could not be read."))?;
    let skipped = profile.skipped;
    Ok((autoeq::effect(profile, Some(tuning.label())), skipped))
}

/// Puts `effect` among `mine`, in place of the one with its name. The oldest
/// leaves when there are too many.
fn keep(mine: &mut Vec<EffectConfig>, mut effect: EffectConfig) {
    effect.enabled = true;
    match mine.iter_mut().find(|old| old.label == effect.label) {
        Some(old) => *old = effect,
        None => {
            mine.push(effect);
            if mine.len() > MOST_MINE {
                mine.remove(0);
            }
        }
    }
}

impl YapApp {
    /// The preset in the headphones' chain.
    fn loaded_tuning(&self) -> Option<(usize, &EffectConfig)> {
        let mut effects = self.hp_chain.effects.iter().enumerate();
        effects.find(|(_, effect)| effect.label.is_some())
    }

    /// What the dropdown can show, "No preset" first, and which it does.
    fn tuning_names(&self) -> (Vec<String>, usize) {
        let mine = self.tunings.mine.iter().filter_map(|e| e.label.clone());
        let mut names: Vec<String> = std::iter::once("No preset".into()).chain(mine).collect();
        let Some((_, loaded)) = self.loaded_tuning() else {
            return (names, 0);
        };
        let label = loaded.label.clone().unwrap_or_default();
        let at = names.iter().skip(1).position(|name| *name == label);
        let at = at.map_or(names.len(), |at| at + 1);
        if at == names.len() {
            names.push(label);
        }
        (names, if loaded.enabled { at } else { 0 })
    }

    /// Keeps the loaded preset as it is now, with what was changed in it.
    fn keep_tuning(&mut self) {
        if let Some((_, loaded)) = self.loaded_tuning() {
            let loaded = loaded.clone();
            keep(&mut self.tunings.mine, loaded);
            self.prefs.set(MINE, json!(self.tunings.mine));
        }
    }

    /// Puts a preset in the chain, in place of the one before. Returns whether
    /// there was room.
    fn place_tuning(&mut self, effect: EffectConfig) -> bool {
        let target = ChainTarget::Headphones;
        match self.loaded_tuning().map(|(index, _)| index) {
            Some(index) => {
                self.update_effect(&target, index, |old| *old = effect);
                self.select(&target, index);
            }
            None if self.hp_chain.effects.len() >= 16 => {
                self.say("A chain can have up to 16 effects.");
                return false;
            }
            None => self.insert_effect(&target, 0, effect),
        }
        true
    }

    /// Loads a preset that is new here, and shows it.
    pub fn take_tuning(&mut self, effect: EffectConfig, skipped: usize) {
        self.tunings.forget_wanted();
        let name = effect.label.clone().unwrap_or_default();
        self.keep_tuning();
        if !self.place_tuning(effect) {
            return;
        }
        self.keep_tuning();
        self.prefs.set("HeadphoneEq", json!("Advanced"));
        self.say(if skipped > 0 {
            format!("Loaded {name}, without {skipped} filters yap cannot use")
        } else if self.audio.settings.headphones.enabled {
            format!("Loaded {name}")
        } else {
            format!("Loaded {name}. Turn on headphone effects to hear it")
        });
    }

    fn use_tuning(&mut self, name: Option<&str>) {
        self.tunings.forget_wanted();
        self.keep_tuning();
        match name {
            Some(name) => {
                let mine = self.tunings.mine.iter();
                let effect = mine.clone().find(|e| e.label.as_deref() == Some(name));
                if let Some(effect) = effect.cloned() {
                    self.place_tuning(effect);
                }
            }
            None => {
                if let Some(index) = self.loaded_tuning().map(|(index, _)| index) {
                    let off = |effect: &mut EffectConfig| effect.enabled = false;
                    self.update_effect(&ChainTarget::Headphones, index, off);
                }
            }
        }
    }

    /// Takes a preset out of the list, and out of the chain.
    fn forget_tuning(&mut self, name: &str) {
        let is = |effect: &EffectConfig| effect.label.as_deref() == Some(name);
        self.tunings.mine.retain(|effect| !is(effect));
        self.prefs.set(MINE, json!(self.tunings.mine));
        let loaded = self.loaded_tuning().filter(|(_, effect)| is(effect));
        if let Some(index) = loaded.map(|(index, _)| index) {
            self.remove_effect(&ChainTarget::Headphones, index, 1.0);
        }
    }

    fn open_tuning_picker(&mut self, window: &Window) {
        if self.settings_open || self.tab != MainTab::Headphones {
            self.show_tab(MainTab::Headphones);
        }
        self.detail_open = false;
        self.menu = None;
        self.open_menu(MenuKind::ImportEq, KEY, window);
    }

    pub fn run_tuning(&mut self, action: TuningAction, window: &Window, cx: &mut Context<Self>) {
        match action {
            TuningAction::Open => self.open_tuning_picker(window),
            TuningAction::Use(name) => self.use_tuning(name.as_deref()),
            TuningAction::Get(tuning) => self.get_tuning(tuning, cx),
            TuningAction::Forget(name) => self.forget_tuning(&name),
            TuningAction::Retry => self.tunings.problem = None,
        }
    }

    fn get_tuning(&mut self, tuning: Arc<Tuning>, cx: &mut Context<Self>) {
        self.tunings.forget_wanted();
        self.tunings.getting = Some(tuning.label());
        let asked = self.tunings.asked;
        let work = cx
            .background_executor()
            .spawn(async move { fetch(&tuning) });
        cx.spawn(async move |this, cx| {
            let answer = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.tunings.asked != asked {
                    return;
                }
                this.tunings.getting = None;
                match answer {
                    Ok((effect, skipped)) => this.take_tuning(effect, skipped),
                    Err(problem) => this.say(problem),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Fetches the list once the dropdown is open. Returns whether it began.
    pub fn poll_tunings(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self
            .menu
            .as_ref()
            .is_some_and(|m| m.kind == MenuKind::ImportEq);
        let tunings = &mut self.tunings;
        if !open {
            // The next time it opens, it asks again.
            tunings.problem = None;
        }
        if !open || tunings.fetching || tunings.problem.is_some() || !tunings.all.is_empty() {
            return false;
        }
        tunings.fetching = true;
        let work = cx.background_executor().spawn(async { fetch_list() });
        cx.spawn(async move |this, cx| {
            let answer = work.await;
            let _ = this.update(cx, |this, cx| {
                this.tunings.fetching = false;
                match answer {
                    Ok(all) => this.tunings.all = all,
                    Err(problem) => this.tunings.problem = Some(problem),
                }
                cx.notify();
            });
        })
        .detach();
        true
    }

    pub fn tuning_items(&self, query: &str) -> Vec<Item> {
        const YOURS: &str = "Your presets";
        const AUTO_EQ: &str = "AutoEq";
        const OWN: &str = "Another preset";
        let tunings = &self.tunings;
        let (names, at) = self.tuning_names();
        let looking = !query.trim().is_empty();
        let words: Vec<String> = query.split_whitespace().map(letters).collect();
        let mut items: Vec<Item> = Vec::new();
        if names.len() > 1 {
            for (index, name) in names.iter().enumerate() {
                let has = letters(name);
                if words.iter().all(|word| has.contains(word)) {
                    let choice = (index > 0).then(|| name.clone());
                    let action = Action::Tuning(TuningAction::Use(choice));
                    items.push(item(YOURS, name.clone(), action).checked(index == at));
                }
            }
        }
        let retry = || Action::Tuning(TuningAction::Retry);
        if let Some(problem) = &tunings.problem {
            items.push(
                item(AUTO_EQ, problem.clone(), retry())
                    .detail("Try again")
                    .icon("icons/reset.svg"),
            );
        } else if tunings.all.is_empty() {
            items.push(item(AUTO_EQ, "Getting the list…", retry()).taken(true));
        } else if looking {
            items.extend(find(&tunings.all, query).into_iter().map(|tuning| {
                let first = tuning.best && tuning.rivals;
                let best = if first { " · recommended" } else { "" };
                let detail = format!("{} · {}{best}", tuning.form, tuning.by);
                let action = Action::Tuning(TuningAction::Get(tuning.clone()));
                item(AUTO_EQ, tuning.name.clone(), action).detail(detail)
            }));
        } else {
            let models = tunings.all.iter().filter(|tuning| tuning.best).count();
            items.push(
                item(AUTO_EQ, "Type what your headphones are called", retry())
                    .detail(format!("{models} models have a preset"))
                    .icon("icons/headphones.svg")
                    .taken(true),
            );
        }
        if looking {
            return items;
        }
        items.extend([
            item(OWN, "Paste", Action::PasteEq)
                .detail("The copied text of a setup")
                .icon("icons/paste.svg"),
            item(OWN, "Choose a file", Action::OpenEq)
                .detail("Or drop it on this page")
                .icon("icons/folder.svg"),
            item(
                OWN,
                "Open autoeq.app",
                Action::OpenUrl("https://www.autoeq.app/"),
            )
            .detail("For EqualizerAPO, then paste")
            .icon("icons/popout.svg"),
            item(
                OWN,
                "AutoEq on GitHub",
                Action::OpenUrl("https://github.com/jaakkopasanen/AutoEq"),
            )
            .detail("Who measures and makes them")
            .icon("icons/link.svg"),
        ]);
        if at > 0 {
            let forget = Action::Tuning(TuningAction::Forget(names[at].clone()));
            items.push(
                item("Manage", format!("Remove {}", names[at]), forget)
                    .icon("icons/trash.svg")
                    .danger(),
            );
        }
        items
    }

    /// Whether the page is being scrolled, and the dropdown only came by.
    fn page_is_scrolling(&self) -> bool {
        let page = self.tunings.page;
        self.compact && page.is_some_and(|(_, at)| at.elapsed() < SAME_SCROLL)
    }

    /// The wheel over the dropdown: a notch down is the next preset. Returns
    /// whether it was for the dropdown.
    fn on_tuning_wheel(&mut self, event: &ScrollEvent) -> bool {
        let (names, at) = self.tuning_names();
        if names.len() < 2 || self.page_is_scrolling() {
            return false;
        }
        let lines = dp(event.delta.pixel_delta(px(1.0)).y);
        let notch = if event.delta.precise() { 40.0 } else { 3.0 };
        self.tunings.wheel -= lines / notch;
        let steps = self.tunings.wheel.trunc();
        if steps == 0.0 {
            return true;
        }
        self.tunings.wheel -= steps;
        let last = names.len() - 1;
        let next = (at as f32 + steps).clamp(0.0, last as f32) as usize;
        if next == at {
            // It gives a little at either end.
            if let Some(roll) = &mut self.tunings.roll {
                roll.speed += 9.0 * steps.signum();
            }
        } else {
            self.use_tuning((next > 0).then_some(names[next].as_str()));
        }
        true
    }

    /// The dropdown with the preset's name, which rolls to the next one.
    pub fn render_tuning_picker(
        &mut self,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Stateful<gpui::Div> {
        let scrolled = self.scrolls.get("headphones");
        let scrolled = scrolled.map_or(0.0, |scroll| dp(scroll.offset().y));
        match &mut self.tunings.page {
            Some((at, _)) if *at == scrolled => {}
            Some(page) => *page = (scrolled, Instant::now()),
            // Nothing scrolled yet.
            none => {
                *none = Instant::now()
                    .checked_sub(SAME_SCROLL)
                    .map(|at| (scrolled, at))
            }
        }

        let (names, at) = self.tuning_names();
        let roll = self.tunings.roll.get_or_insert(Spring::new(at as f32));
        self.animating |= roll.advance(at as f32, 18.0, self.dt);
        let rolled = roll.at;
        let line = |name: String, ink| {
            text(name, 12.5, ink)
                .w_full()
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
        };
        let mut names_shown = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden();
        if let Some(name) = &self.tunings.getting {
            names_shown = names_shown
                .flex()
                .items_center()
                .child(line(format!("Getting {name}…"), p.text_tertiary));
        } else if names.len() < 2 {
            names_shown = names_shown
                .flex()
                .items_center()
                .child(line("Choose your headphones".into(), p.text_primary));
        } else {
            for (index, name) in names.iter().enumerate() {
                let away = index as f32 - rolled;
                if away.abs() >= 1.0 {
                    continue;
                }
                let ink = if index == 0 {
                    p.text_secondary
                } else {
                    p.text_primary
                };
                names_shown = names_shown.child(
                    div()
                        .absolute()
                        .left_0()
                        .w_full()
                        .top(px(away * HEIGHT * 0.75))
                        .h(px(HEIGHT))
                        .flex()
                        .items_center()
                        .opacity(1.0 - away.abs())
                        .child(line(name.clone(), ink)),
                );
            }
        }
        let open = self.menu.as_ref().is_some_and(|menu| menu.anchor == KEY);
        let ink = if at > 0 { p.accent } else { p.text_secondary };
        button(KEY, p)
            .relative()
            .w(px(250.0))
            .h(px(HEIGHT))
            .when(open, |el| el.bg(p.button_hover_bg))
            .child(self.track(KEY))
            .child(icon("icons/headphones.svg", px(14.0), ink))
            .child(names_shown)
            .child(icon("icons/chevron-down.svg", px(12.0), p.text_secondary))
            .when(names.len() > 1 && !open, |el| {
                let tip = "Scroll to switch between your presets";
                el.tooltip(move |_, cx| cx.new(|_| Tip(tip.into(), p)).into())
            })
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                if this.on_tuning_wheel(event) {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_menu(MenuKind::ImportEq, KEY, window);
                cx.notify();
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "# Index
This is a list of all equalization profiles.

- [1MORE Aero (ANC Off)](./HypetheSonics/GRAS%20RA0045%20in-ear/1MORE%20Aero%20(ANC%20Off)) by HypetheSonics on GRAS RA0045
- [Sennheiser HD 650 (worn earpads)](./crinacle/GRAS%2043AG-7%20over-ear/Sennheiser%20HD%20650%20(worn%20earpads)) by crinacle on GRAS 43AG-7
- [Sennheiser HD 650](./oratory1990/over-ear/Sennheiser%20HD%20650) by oratory1990
- [Sennheiser HD 650](./crinacle/GRAS%2043AG-7%20over-ear/Sennheiser%20HD%20650) by crinacle on GRAS 43AG-7
- [Elsewhere](./../over-ear/x) by nobody
- [Elsewhere](./a/over-ear/x?y) by nobody
- [Elsewhere](https://example.com) by nobody
";

    fn effect(name: &str) -> EffectConfig {
        EffectConfig {
            label: Some(name.into()),
            ..Default::default()
        }
    }

    #[test]
    fn reads_the_list_and_nothing_that_leads_elsewhere() {
        let all = read_list(LIST);
        assert_eq!(all.len(), 4);
        let labels: Vec<String> = all.iter().map(|tuning| tuning.label()).collect();
        assert_eq!(labels[2], "Sennheiser HD 650");
        assert_eq!(labels[3], "Sennheiser HD 650 · crinacle on GRAS 43AG-7");
        assert_eq!((all[0].form, all[2].form), ("In-ear", "Over-ear"));
        // Only where there is a choice is one recommended.
        assert!(!all[1].rivals && all[2].rivals && all[3].rivals);
        assert_eq!(
            address(&all[0]),
            format!(
                "{RESULTS}HypetheSonics/GRAS%20RA0045%20in-ear/1MORE%20Aero%20(ANC%20Off)/1MORE%20Aero%20(ANC%20Off)%20ParametricEQ.txt"
            )
        );
    }

    #[test]
    fn finds_headphones_however_they_are_written() {
        let all = read_list(LIST);
        for query in ["hd650", "HD 650", "sennheiser hd-650", "650 senn"] {
            let found = find(&all, query);
            assert_eq!(found.len(), 3, "{query}");
            assert!(found[0].best && found[0].by == "oratory1990", "{query}");
        }
        assert_eq!(find(&all, "hd650 crinacle").len(), 2);
        assert_eq!(find(&all, "in-ear").len(), 1);
        assert!(find(&all, "hd 800").is_empty());
    }

    #[test]
    fn a_kept_preset_is_updated_and_the_oldest_leaves() {
        let mut mine = Vec::new();
        for index in 0..MOST_MINE + 1 {
            keep(&mut mine, effect(&index.to_string()));
        }
        assert_eq!(mine.len(), MOST_MINE);
        assert_eq!(mine[0].label.as_deref(), Some("1"));
        let mut changed = effect("5");
        (changed.output_db, changed.enabled) = (-3.0, false);
        keep(&mut mine, changed);
        assert_eq!(mine.len(), MOST_MINE);
        // Being off is not part of a preset.
        assert!(mine[4].output_db == -3.0 && mine[4].enabled);
    }
}
