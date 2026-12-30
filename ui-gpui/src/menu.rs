//! Dropdowns, which open attached to the button that was clicked, the search
//! box (Ctrl+K), and the actions both offer.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    Bounds, Context, FontWeight, KeyDownEvent, MouseButton, Pixels, RenderImage, ScrollHandle,
    SharedString, Window, canvas, div, img, prelude::*,
};
use serde_json::{Value, json};

use crate::app::{ChainTarget, EVERYTHING, Edit, EditTarget, MainTab, SettingsTab, YapApp};
use crate::cable_install::{Offer, Purpose};
use crate::cables;
use crate::chain_types::{ChainConfig, EffectConfig, EffectKind, PluginRef, Scale};
use crate::community::CommunityAction;
use crate::eq_editor::{EqEdit, EqSetting};
use crate::footer::Module;
use crate::hotkeys;
use crate::icons::icon;
use crate::idle_apps::idle_app;
use crate::ipc::AudioDeviceInfo;
use crate::levels::LevelStyle;
use crate::mixer::MixerView;
use crate::mixes::MAX_MIXES;
use crate::plugins::{Field, Library, PluginGroup, View};
use crate::presets::{STARTERS, VOCAL_CHAINS, new_effect, starter, vocal_chain};
use crate::scale::{dp, pick, px, title_height};
use crate::store::{PAD_COLORS, PluginEntry, new_id};
use crate::theme::{Palette, take_keyboard};
use crate::theme_page::ThemeEdit;
use crate::themes::OWN;
use crate::ui::{Tip, id, quiet, text};
use crate::update::{ISSUES, REPOSITORY, Stage};

#[derive(Debug, Clone, PartialEq)]
pub enum MenuKind {
    /// Every page of the window.
    Pages,
    /// Which pages there are.
    Tabs,
    /// How the soundboard shows its sounds.
    BoardView,
    Input,
    /// Ways to get another virtual mic.
    MoreCables,
    Output,
    Preset,
    AddEffect,
    Effect(usize),
    /// The key of a Tune effect.
    TuneKey(ChainTarget, usize),
    MonitorDevice,
    HeadphoneSource,
    HeadphoneOutput,
    /// What else the mixer can show: quiet apps, another input, a mix.
    MixerAdd,
    /// How the mixer is laid out.
    MixerView,
    /// What the footer has in it.
    Footer,
    /// Right-click on the logo: updates, settings, help and quitting.
    Logo,
    KeySource,
    ImportEq,
    /// A band of an EQ: whose, which effect and which band.
    EqBand(ChainTarget, usize, usize),
    /// How an EQ's graph shows the sound.
    EqView,
    EqRange,
    SecondInput,
    Channel(String),
    Clip(String),
    LibraryView,
    LibraryFilter(Field),
    /// A plugin in the library.
    Plugin(String),
    /// One of the user's own mixes.
    Mix(String),
    MixOutputs(String),
    /// Where apps go that leave the speakers.
    QuietOutput,
    /// A sound to give a hotkey.
    HotkeySound,
    /// A theme, and whether it is a light one.
    Theme(String, bool),
    /// How community presets are ordered, and which there are.
    CommunityView,
    CommunityTag,
    /// The effects to share.
    CommunitySource,
}

/// The section of the cables other apps hear yap through.
const VIRTUAL_MIC: &str = "Virtual mic";

pub struct Menu {
    pub kind: MenuKind,
    pub anchor: String,
    pub query: String,
    pub index: Option<usize>,
    /// The keyboard is on the star of the row at `index`, not on the row.
    on_star: bool,
    opened: Instant,
    scroll: ScrollHandle,
    /// Where it was last drawn.
    pub bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

pub struct Search {
    pub query: String,
    pub index: usize,
    opened: Instant,
    scroll: ScrollHandle,
}

impl Search {
    pub fn new() -> Self {
        Self {
            query: String::new(),
            index: 0,
            opened: Instant::now(),
            scroll: ScrollHandle::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Action {
    Configure(Value),
    /// One end of the headphone route.
    Headphones(Value),
    /// Whether everything Windows plays takes it.
    HeadphoneRouting(bool),
    Channel(Value),
    App(Value),
    /// Keeps an app in the mixer or out of it, or leaves that to its sound.
    ShowApp(String, Option<bool>),
    QuietApps(bool),
    FooterModule(Module),
    FooterLevels(LevelStyle),
    EqBand(ChainTarget, usize, usize, EqEdit),
    EqView(EqSetting),
    MixerView(MixerView),
    ResetFooter,
    CheckForUpdates,
    UpdateNow,
    Quit,
    UseCable(String),
    GetCable(Offer),
    FixCable,
    StopCable,
    LoadPreset(String),
    LoadStarter(usize),
    LoadVocalChain(usize),
    NamePreset,
    TuneVoice,
    RenamePreset(String),
    DuplicatePreset(String),
    ImportPreset,
    ExportPreset(String),
    DeletePreset(String),
    AddEffect(EffectKind),
    /// Closes a category of "Add effect" to its heading, or opens it again.
    Fold(&'static str),
    TuneKey(ChainTarget, usize, u8, Scale),
    AddPlugin(Arc<PluginEntry>),
    LibraryView(View),
    LibraryFilter(Field, Option<String>),
    AddPluginFolder,
    FavoritePlugin(String),
    HidePlugin(String, bool),
    ShowFile(String),
    CopyText(String),
    ToggleEffect(usize),
    DuplicateEffect(usize),
    ResetEffect(usize),
    MoveEffect(usize, usize),
    RemoveEffect(usize),
    UndoRemove,
    /// A theme, whether it is a light one, and what to do with it.
    Theme(String, bool, ThemeEdit),
    RestoreTheme,
    ThemeStore,
    Community(CommunityAction),
    ImportTheme,
    EditTheme,
    ResumePlugins(Option<String>),
    PopOut(String),
    Tab(MainTab),
    /// Turns a page on or off.
    Page(MainTab, bool),
    Settings(SettingsTab),
    ToggleAudio,
    ToggleMute,
    ToggleMonitor,
    ToggleBypass,
    StopSounds,
    BoardView(usize),
    SortSounds,
    PlaySound(String),
    RenameSound(String),
    ColorSound(String, Option<&'static str>),
    EditSound(String),
    DuplicateSound(String),
    DeleteSound(String),
    ImportSounds,
    /// Gets a sound from a web page.
    SoundLink,
    AgentSetup,
    SoundPicture(String),
    /// Takes the picture off a sound.
    PlainSound(String),
    KeySource(String),
    /// Whether keys are written as DJs do: 8A for A minor.
    Camelot(bool),
    SearchAutoEq,
    PasteEq,
    OpenEq,
    AdvancedEq,
    RenameChannel(String),
    NewMix,
    RenameMix(String),
    RemoveMix(String),
    Mix(Value),
    /// Takes a shared app off the speakers, or puts it back.
    HideApp(String, bool),
    QuietOutput(String, String),
    /// Opens another menu in this one's place.
    Open(MenuKind),
    SoundHotkey(String),
    ClearSoundHotkey(String),
    SetupGuide,
    SoundCheck,
    LevelCheck,
    Scale(u32),
    OpenUrl(&'static str),
    Dismiss,
}

pub struct Item {
    pub section: &'static str,
    pub title: String,
    pub detail: String,
    pub checked: bool,
    pub icon: Option<&'static str>,
    /// An app's own icon, in place of `icon`.
    image: Option<Arc<RenderImage>>,
    pub danger: bool,
    /// Shown, but it cannot be picked; its detail says why.
    taken: bool,
    /// A colour shown as a swatch; the inner `None` is no colour.
    swatch: Option<Option<u32>>,
    /// The star at its end: its key in the plugin library's favorites, and
    /// whether it is one.
    star: Option<(String, bool)>,
    /// The heading of a category that folds: whether it is open.
    heading: Option<bool>,
    pub action: Action,
}

pub fn item(section: &'static str, title: impl Into<String>, action: Action) -> Item {
    Item {
        section,
        title: title.into(),
        detail: String::new(),
        checked: false,
        icon: None,
        image: None,
        danger: false,
        taken: false,
        swatch: None,
        star: None,
        heading: None,
        action,
    }
}

impl Item {
    fn height(&self) -> f32 {
        if self.heading.is_some() {
            SECTION
        } else if self.detail.is_empty() {
            line_height()
        } else {
            row_height()
        }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn image(mut self, image: Option<Arc<RenderImage>>) -> Self {
        self.image = image;
        self
    }

    pub fn taken(mut self, taken: bool) -> Self {
        self.taken = taken;
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    fn star(mut self, key: String, on: bool) -> Self {
        self.star = Some((key, on));
        self
    }
}

/// A built-in effect's key among the favorites. Plugins have `VENDOR|NAME`.
fn built_in_key(kind: EffectKind) -> String {
    let name = json!(kind);
    format!("yap:{}", name.as_str().unwrap_or_default())
}

/// What "Add effect" offers: the favorites first, then the rest of what comes
/// with yap and, for the mic, the plugins. Without `vocal`, the vocal effects
/// are left out.
fn effect_choices(library: &Library, target: &ChainTarget, vocal: bool) -> Vec<Item> {
    let mic = *target == ChainTarget::Mic;
    let plugins = |section: &'static str, groups: &[Arc<PluginGroup>], on: bool| -> Vec<Item> {
        let row = |group: &Arc<PluginGroup>| {
            item(
                section,
                group.name.clone(),
                Action::AddPlugin(group.preferred().clone()),
            )
            .detail(group.vendor.clone())
            .icon("icons/plugin.svg")
            .star(group.key.clone(), on)
        };
        groups.iter().map(row).collect()
    };
    let (mut items, built_in): (Vec<Item>, Vec<Item>) = BUILT_INS
        .iter()
        .filter(|(kind, ..)| fits(*kind, target))
        .filter(|(kind, ..)| vocal || !kind.is_vocal())
        .map(|(kind, name, detail, glyph)| {
            let key = built_in_key(*kind);
            let on = library.is_favorite(&key);
            let section = match (on, kind.is_vocal()) {
                (true, _) => "Favorites",
                (false, true) => "Vocal effects",
                (false, false) => "Built in",
            };
            item(section, *name, Action::AddEffect(*kind))
                .detail(*detail)
                .icon(glyph)
                .star(key, on)
        })
        .partition(|item| item.section == "Favorites");
    if !mic {
        items.sort_by_key(|item| item.title.to_lowercase());
        items.extend(built_in);
        return items;
    }
    let [favorites, recent, rest] = library.offered();
    items.extend(plugins("Favorites", &favorites, true));
    items.sort_by_key(|item| item.title.to_lowercase());
    items.extend(built_in);
    items.extend(plugins("Recently used", &recent, false));
    items.extend(plugins("Plugins", &rest, false));
    items
}

/// Puts a heading above each named category, and leaves out the rows of the
/// `closed` ones. Unsectioned items stay un-folded where they are.
fn fold(items: Vec<Item>, closed: &[&str]) -> Vec<Item> {
    let mut folded: Vec<Item> = Vec::new();
    for group in split_sections(items) {
        let section = group[0].section;
        if section.is_empty() {
            folded.extend(group);
            continue;
        }
        let open = !closed.contains(&section);
        let mut heading = item(section, section, Action::Fold(section));
        heading.heading = Some(open);
        if !open {
            heading.detail = group.len().to_string();
        }
        folded.push(heading);
        if open {
            folded.extend(group);
        }
    }
    folded
}

fn split_sections(items: Vec<Item>) -> Vec<Vec<Item>> {
    let mut groups: Vec<Vec<Item>> = Vec::new();
    for item in items {
        match groups.last_mut() {
            Some(group) if group[0].section == item.section => group.push(item),
            _ => groups.push(vec![item]),
        }
    }
    groups
}

/// In the order "Add effect" shows them: the vocal effects last.
pub const BUILT_INS: [(EffectKind, &str, &str, &str); 13] = [
    (
        EffectKind::Equalizer,
        "Parametric EQ",
        "Shapes the tone",
        "icons/eq.svg",
    ),
    (
        EffectKind::Gain,
        "Gain",
        "Louder or quieter",
        "icons/gain.svg",
    ),
    (
        EffectKind::HighPass,
        "High-pass",
        "Cuts rumble",
        "icons/cut.svg",
    ),
    (
        EffectKind::NoiseSuppression,
        "Noise suppression",
        "AI, removes background noise",
        "icons/denoise.svg",
    ),
    (
        EffectKind::Gate,
        "Gate",
        "Silence between words",
        "icons/gate.svg",
    ),
    (
        EffectKind::Compressor,
        "Compressor",
        "Evens out loud and quiet",
        "icons/compress.svg",
    ),
    (
        EffectKind::Limiter,
        "Limiter",
        "Louder, never clips",
        "icons/limit.svg",
    ),
    (
        EffectKind::Pitch,
        "Pitch",
        "Higher or lower, up to two octaves",
        "icons/pitch.svg",
    ),
    (
        EffectKind::Tune,
        "Tune",
        "Keeps singing on the right notes",
        "icons/tune.svg",
    ),
    (
        EffectKind::Reverb,
        "Reverb",
        "Plate, hall or room",
        "icons/reverb.svg",
    ),
    (
        EffectKind::Delay,
        "Delay",
        "Slap, echo or ping-pong",
        "icons/delay.svg",
    ),
    (
        EffectKind::Doubler,
        "Doubler",
        "Wider, like two more takes",
        "icons/doubler.svg",
    ),
    (
        EffectKind::Saturation,
        "Saturation",
        "Warmth, tape, grit and air",
        "icons/saturation.svg",
    ),
];

/// Whether an effect can go into the chain of `target`.
fn fits(kind: EffectKind, target: &ChainTarget) -> bool {
    match kind {
        EffectKind::NoiseSuppression => *target == ChainTarget::Mic,
        // It follows one voice.
        EffectKind::Tune => match target {
            ChainTarget::Mic => true,
            ChainTarget::Channel(id) => id == "input2",
            ChainTarget::Headphones => false,
        },
        _ => true,
    }
}

/// Other names people know an effect by.
fn also_called(item: &Item) -> &'static str {
    match item.action {
        Action::AddEffect(EffectKind::Tune) => "autotune auto-tune retune pitch correction singing",
        _ => "",
    }
}

/// Every word of `query` appears in `text`.
fn matches(query: &str, text: &str) -> bool {
    let text = text.to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| text.contains(word))
}

fn row_height() -> f32 {
    pick(44.0, 38.0)
}

/// The height of a row without a second line.
fn line_height() -> f32 {
    pick(34.0, 28.0)
}

/// The row of colours.
const SWATCH: f32 = 22.0;
const SWATCHES: f32 = SWATCH + 12.0;
const SECTION: f32 = 28.0;
/// The gap, with a line in it, between two sections.
const DIVIDER: f32 = 13.0;
const PADDING: f32 = 6.0;
const MAX_HEIGHT: f32 = 600.0;
/// The setting with the closed categories of "Add effect".
const CLOSED: &str = "ClosedCategories";

impl YapApp {
    /// Whether the vocal effects and chains are offered. Ones that are in a
    /// chain already work either way.
    pub fn has_vocal_pack(&self) -> bool {
        self.prefs.flag("VocalEffects", true)
    }

    pub fn set_vocal_pack(&mut self, on: bool) {
        self.prefs.set("VocalEffects", json!(on));
    }

    /// The categories of "Add effect" that are closed.
    fn closed_categories(&self) -> Vec<&str> {
        let closed = self.prefs.get(CLOSED).and_then(Value::as_array);
        closed
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect()
    }

    fn fold_category(&mut self, section: &str) {
        let mut closed = self.closed_categories();
        let count = closed.len();
        closed.retain(|name| *name != section);
        if closed.len() == count {
            closed.push(section);
        }
        let closed = json!(closed);
        self.prefs.set(CLOSED, closed);
    }

    /// Puts a chain that comes with yap on the mic, in place of what is there.
    fn load_mic_chain(&mut self, chain: ChainConfig) {
        self.keep_trial();
        self.mic_chain = chain;
        self.preset = None;
        self.prefs.set("Preset", Value::Null);
        self.select(&ChainTarget::Mic, 0);
        self.chain_changed(&ChainTarget::Mic);
    }

    pub fn open_menu(&mut self, kind: MenuKind, anchor: &str, window: &Window) {
        let same = self.menu.as_ref().is_some_and(|menu| menu.anchor == anchor);
        self.menu = (!same).then(|| Menu {
            kind,
            anchor: anchor.to_owned(),
            query: String::new(),
            index: None,
            on_star: false,
            opened: Instant::now(),
            scroll: ScrollHandle::new(),
            bounds: Rc::default(),
        });
        self.edit = None;
        take_keyboard(window);
    }

    /// Rows for picking a device: Windows' default first.
    fn device_items(
        &self,
        section: &'static str,
        flow: &str,
        current: Option<&str>,
        keep: impl Fn(&AudioDeviceInfo) -> bool,
        action: impl Fn(Option<&str>) -> Action,
    ) -> Vec<Item> {
        let default = self
            .default_device(flow)
            .map_or("None", |d| d.name.as_str());
        let mut items = vec![
            item(section, "Windows default", action(None))
                .detail(default)
                .checked(current.is_none()),
        ];
        for device in self.devices.iter().filter(|d| d.flow == flow && keep(d)) {
            let checked = current.is_some_and(|id| id.eq_ignore_ascii_case(&device.id));
            let (label, name) = cables::split_name(&device.name);
            items.push(
                item(section, label, action(Some(&device.id)))
                    .detail(name)
                    .checked(checked),
            );
        }
        items
    }

    /// The virtual mics that can be had.
    fn cable_offer_items(&self) -> Vec<Item> {
        self.cable_offers()
            .into_iter()
            .map(|offer| {
                let title = format!("Get {}", offer.name());
                item(VIRTUAL_MIC, title, Action::GetCable(offer))
                    .detail(self.offer_detail(offer))
                    .icon("icons/popout.svg")
            })
            .collect()
    }

    /// Whether the heading of the virtual mics has a plus: with one installed,
    /// others are not suggested in the list itself.
    fn has_more_cables(&self) -> bool {
        !self.cable_choices().is_empty() && !self.cable_offers().is_empty()
    }

    fn cable_items(&self) -> Vec<Item> {
        const SECTION: &str = VIRTUAL_MIC;
        let used = self.cable_in_use();
        let mut items: Vec<Item> = self
            .cable_choices()
            .into_iter()
            .map(|cable| {
                item(SECTION, cable.name, Action::UseCable(cable.playback_id))
                    .detail(cable.detail)
                    .checked(cable.on)
                    .icon("icons/cable.svg")
            })
            .collect();
        if items.is_empty() {
            items = self.cable_offer_items();
        }
        if used.is_some() {
            items.push(
                item(SECTION, "Stop sending to it", Action::StopCable)
                    .detail("yap plays to your normal output again")
                    .icon("icons/close.svg"),
            );
        }
        items
    }

    pub fn menu_items(&self, menu: &Menu) -> Vec<Item> {
        let settings = &self.audio.settings;
        let target = self.target();
        let mut items = match &menu.kind {
            MenuKind::Pages => {
                let mut pages = self.pages();
                if self.community_from.is_some() {
                    pages.push(MainTab::Community);
                }
                let mut items: Vec<Item> = pages
                    .into_iter()
                    .map(|tab| {
                        item("Pages", tab.label(), Action::Tab(tab))
                            .icon(tab.icon())
                            .checked(!self.settings_open && self.tab == tab)
                    })
                    .collect();
                items.extend(SettingsTab::ALL.iter().map(|tab| {
                    item("Settings", tab.label(), Action::Settings(*tab))
                        .icon(tab.icon())
                        .checked(self.settings_open && self.settings_tab == *tab)
                }));
                items
            }
            MenuKind::Tabs => {
                let mut items = Vec::from(MainTab::OPTIONAL.map(|tab| {
                    let on = self.page_on(tab);
                    item("Show these pages", tab.label(), Action::Page(tab, !on))
                        .icon(tab.icon())
                        .checked(on)
                }));
                let more = Action::Settings(SettingsTab::Appearance);
                items.push(item("More", "What each page is for", more).icon("icons/settings.svg"));
                items
            }
            MenuKind::CommunityView | MenuKind::CommunityTag | MenuKind::CommunitySource => {
                self.community_items(&menu.kind)
            }
            MenuKind::BoardView => {
                let shown = self.board_view();
                let mut items: Vec<Item> = crate::soundboard::VIEWS
                    .iter()
                    .enumerate()
                    .map(|(index, name)| {
                        item("Show as", *name, Action::BoardView(index)).checked(index == shown)
                    })
                    .collect();
                items.push(
                    item("Order", "Sort by colour", Action::SortSounds).icon("icons/sort.svg"),
                );
                items
            }
            MenuKind::Input => {
                // A cable's recording side is where yap's own sound comes out.
                let mut items = self.cable_items();
                items.extend(self.device_items(
                    "Microphone",
                    "capture",
                    settings.capture_device_id.as_deref(),
                    |d| !cables::is_cable_endpoint(d),
                    |id| Action::Configure(json!({ "captureDeviceId": id })),
                ));
                items
            }
            MenuKind::MoreCables => self.cable_offer_items(),
            MenuKind::Output => {
                let mut items = self.device_items(
                    "Speakers and headphones",
                    "render",
                    settings.render_device_id.as_deref(),
                    |d| !cables::is_cable_endpoint(d),
                    |id| Action::Configure(json!({ "renderDeviceId": id })),
                );
                items.extend(self.cable_items());
                items
            }
            MenuKind::MonitorDevice => self.device_items(
                "",
                "render",
                settings.monitor_device_id.as_deref(),
                |d| !cables::is_cable_endpoint(d),
                |id| Action::Configure(json!({ "monitorDeviceId": id })),
            ),
            MenuKind::HeadphoneSource => {
                let headphones = &settings.headphones;
                let used = self.headphone_route().ok();
                let mut items: Vec<Item> = self
                    .devices
                    .iter()
                    .filter(|d| d.flow == "render")
                    .filter(|d| used.as_ref().is_none_or(|r| r.headphones.id != d.id))
                    .filter(|d| settings.render_device_id.as_deref() != Some(d.id.as_str()))
                    .map(|d| {
                        let (label, name) = cables::split_name(&d.name);
                        let action = Action::Headphones(json!({ "sourceDeviceId": d.id }));
                        item(
                            "Windows plays here, unheard, for yap to pick up",
                            label,
                            action,
                        )
                        .detail(name)
                        .checked(used.as_ref().is_some_and(|r| r.carrier.id == d.id))
                    })
                    .collect();
                let everything = headphones.route_windows_output;
                let what = |name, detail, on: bool| {
                    item("What goes through", name, Action::HeadphoneRouting(on))
                        .detail(detail)
                        .checked(everything == on)
                };
                items.push(what(
                    "Everything",
                    "yap points Windows there while it is on",
                    true,
                ));
                items.push(what(
                    "Only some apps",
                    "Pick it as their output in Windows",
                    false,
                ));
                items
            }
            MenuKind::HeadphoneOutput => {
                let used = self.headphone_route().ok();
                self.devices
                    .iter()
                    .filter(|d| d.flow == "render" && !cables::is_silent(d))
                    .map(|d| {
                        let (label, name) = cables::split_name(&d.name);
                        item(
                            "",
                            label,
                            Action::Headphones(json!({ "outputDeviceId": d.id })),
                        )
                        .detail(name)
                        .checked(used.as_ref().is_some_and(|r| r.headphones.id == d.id))
                    })
                    .collect()
            }
            MenuKind::SecondInput => {
                let current = self.channel("input2").and_then(|c| c.device_id.clone());
                self.devices
                    .iter()
                    .filter(|d| d.flow == "capture" && !cables::is_cable_endpoint(d))
                    .map(|d| {
                        let (label, name) = cables::split_name(&d.name);
                        let patch = json!({ "id": "input2", "enabled": true, "deviceId": d.id, "deviceName": d.name });
                        item("", label, Action::Channel(patch))
                            .detail(name)
                            .checked(current.as_deref() == Some(d.id.as_str()))
                    })
                    .collect()
            }
            MenuKind::Preset => {
                let mut items: Vec<Item> = self
                    .presets
                    .iter()
                    .map(|name| {
                        item(
                            "Your presets",
                            name.clone(),
                            Action::LoadPreset(name.clone()),
                        )
                        .checked(self.preset.as_ref() == Some(name))
                    })
                    .collect();
                let saved = self
                    .preset
                    .as_ref()
                    .filter(|name| self.presets.contains(name));
                if let Some(name) = saved {
                    items.extend([
                        item("Manage", "Rename", Action::RenamePreset(name.clone()))
                            .icon("icons/edit.svg"),
                        item("Manage", "Duplicate", Action::DuplicatePreset(name.clone()))
                            .icon("icons/copy.svg"),
                        item("Manage", "Export…", Action::ExportPreset(name.clone()))
                            .icon("icons/popout.svg"),
                    ]);
                }
                items
                    .push(item("Manage", "Import…", Action::ImportPreset).icon("icons/folder.svg"));
                if let Some(name) = saved {
                    items.push(
                        item("Manage", "Delete", Action::DeletePreset(name.clone()))
                            .icon("icons/trash.svg")
                            .danger(),
                    );
                }
                items.extend(STARTERS.iter().enumerate().map(|(index, (name, detail))| {
                    item("Comes with yap", *name, Action::LoadStarter(index)).detail(*detail)
                }));
                if self.has_vocal_pack() {
                    items.extend(VOCAL_CHAINS.iter().enumerate().map(|(index, chain)| {
                        item(
                            "Vocal chains",
                            chain.name.clone(),
                            Action::LoadVocalChain(index),
                        )
                        .detail(chain.detail.clone())
                    }));
                }
                items
            }
            MenuKind::AddEffect => {
                let mut items = Vec::new();
                if target == ChainTarget::Mic {
                    items.push(
                        item("", "Tune my voice", Action::TuneVoice)
                            .detail("Record a little and hear a suggestion")
                            .icon("icons/wave.svg")
                            .checked(self.voice_page.is_some()),
                    );
                }
                items.extend(effect_choices(&self.library, &target, self.has_vocal_pack()));
                items
            }
            MenuKind::Effect(index) => self.effect_items(&target, *index),
            MenuKind::ImportEq => vec![
                item("", "Search AutoEq…", Action::SearchAutoEq)
                    .detail("Find your headphones directly in yap")
                    .icon("icons/search.svg"),
                item("", "Paste", Action::PasteEq)
                    .detail("The copied text of a setup")
                    .icon("icons/paste.svg"),
                item("", "Choose a file", Action::OpenEq)
                    .detail("Or drop it on this page")
                    .icon("icons/folder.svg"),
                item(
                    "",
                    "Open autoeq.app",
                    Action::OpenUrl("https://www.autoeq.app/"),
                )
                .detail("For EqualizerAPO, then paste")
                .icon("icons/popout.svg"),
                item(
                    "",
                    "AutoEq on GitHub",
                    Action::OpenUrl("https://github.com/jaakkopasanen/AutoEq"),
                )
                .detail("Who measures and makes them")
                .icon("icons/link.svg"),
            ],
            MenuKind::KeySource => {
                let current = self.key_source();
                let mut sources = vec![("mic".to_owned(), "Mic".to_owned(), "icons/mic.svg")];
                sources.extend(self.open_channels().map(|c| {
                    let glyph = crate::mixer::strip_icon(&c.id);
                    (c.id.clone(), c.name.clone(), glyph)
                }));
                if self.audio.settings.headphones.enabled {
                    let name = "Everything you hear".to_owned();
                    sources.push((EVERYTHING.into(), name, "icons/headphones.svg"));
                }
                let camelot = self.prefs.text("KeyNotation") == Some("Camelot");
                let mut items: Vec<Item> = sources
                    .into_iter()
                    .map(|(id, name, glyph)| {
                        let on = id == current;
                        let picture = self
                            .apps_in(&id)
                            .find_map(|app| self.app_icon(app.path.as_deref()));
                        item("Key of", name, Action::KeySource(id))
                            .icon(glyph)
                            .image(picture)
                            .checked(on)
                    })
                    .collect();
                items.push(item("Written as", "A minor", Action::Camelot(false)).checked(!camelot));
                items.push(
                    item("Written as", "8A (Camelot)", Action::Camelot(true)).checked(camelot),
                );
                items
            }
            MenuKind::EqBand(target, index, band) => self.eq_band_items(target, *index, *band),
            MenuKind::EqView => self.eq_view_items(),
            MenuKind::MixerView => self.mixer_view_items(),
            MenuKind::EqRange => self.eq_range_items(),
            MenuKind::TuneKey(target, index) => self.tune_key_items(target, *index),
            MenuKind::MixerAdd => {
                let mut items = Vec::new();
                if self
                    .channel("input2")
                    .is_some_and(|c| c.enabled != Some(true))
                {
                    items.push(
                        item("Add", "Second input…", Action::Open(MenuKind::SecondInput))
                            .icon("icons/mic.svg"),
                    );
                }
                if self.channels.mixes.len() < MAX_MIXES {
                    items.push(item("Add", "Extra mix", Action::NewMix).icon("icons/sliders.svg"));
                }
                let quiet = self.shows_quiet_apps();
                items.push(
                    item("Other apps", "Show quiet apps", Action::QuietApps(!quiet)).checked(quiet),
                );
                items.extend(self.other_apps().map(|app| {
                    let status = match (app.enabled, app.running) {
                        (_, false) => "Not open",
                        (true, _) => "Quiet, shared",
                        _ if self.is_heard(app) => "Hidden, playing now",
                        _ if self.app_choice(&app.exe) == Some(false) => "Hidden",
                        _ => "Quiet",
                    };
                    let show = Action::ShowApp(app.exe.clone(), Some(true));
                    item("Other apps", app.name.clone(), show)
                        .detail(status)
                        .icon("icons/app.svg")
                        .image(self.app_icon(app.path.as_deref()))
                        .taken(!app.running)
                }));
                items
            }
            MenuKind::Footer => {
                let style = self.level_style();
                let mut items: Vec<Item> = LevelStyle::ALL
                    .map(|choice| {
                        item("Levels", choice.label(), Action::FooterLevels(choice))
                            .detail(choice.detail())
                            .checked(choice == style)
                    })
                    .into();
                items.extend(Module::ALL.map(|module| {
                    item("Show", module.label(), Action::FooterModule(module))
                        .icon(module.icon())
                        .checked(self.module_shown(module))
                }));
                items.push(
                    item("Layout", "Back to the original", Action::ResetFooter)
                        .detail("Drag any part of the bar to move it")
                        .icon("icons/reset.svg"),
                );
                items
            }
            MenuKind::Logo => {
                const YAP: &str = crate::update::SHOWN_NAME;
                let update = match self.updater.stage() {
                    Stage::Ready(version, _) => item(
                        YAP,
                        format!("Restart to update to {version}"),
                        Action::UpdateNow,
                    ),
                    Stage::Available(version) => {
                        item(YAP, format!("Download {version}"), Action::UpdateNow)
                    }
                    _ => item(YAP, "Check for updates", Action::CheckForUpdates),
                };
                vec![
                    update.icon("icons/update.svg"),
                    item(YAP, "What's new", Action::Settings(SettingsTab::About))
                        .icon("icons/info.svg"),
                    item(YAP, "Settings", Action::Settings(self.settings_tab))
                        .icon("icons/gear.svg"),
                    item("Help", "Report a problem", Action::OpenUrl(ISSUES))
                        .icon("icons/popout.svg"),
                    item("Help", "yap on GitHub", Action::OpenUrl(REPOSITORY))
                        .icon("icons/popout.svg"),
                    item("Quit", "Quit yap", Action::Quit)
                        .detail("Stops your mic effects too")
                        .icon("icons/close.svg")
                        .danger(),
                ]
            }
            MenuKind::LibraryView => {
                let current = &self.library.view;
                let mut items: Vec<Item> = self
                    .library_views()
                    .into_iter()
                    .map(|(view, name, glyph, count)| {
                        let on = view == *current;
                        item(
                            "Show",
                            format!("{name} ({count})"),
                            Action::LibraryView(view),
                        )
                        .icon(glyph)
                        .checked(on)
                    })
                    .collect();
                items.extend(
                    self.library_folders()
                        .into_iter()
                        .map(|(view, name, count)| {
                            let on = view == *current;
                            item(
                                "Folders",
                                format!("{name} ({count})"),
                                Action::LibraryView(view),
                            )
                            .icon("icons/folder.svg")
                            .checked(on)
                        }),
                );
                items.push(
                    item("Folders", "Add a folder", Action::AddPluginFolder).icon("icons/plus.svg"),
                );
                items
            }
            MenuKind::LibraryFilter(field) => {
                let any = match field {
                    Field::Vendor => "Any vendor",
                    Field::Category => "Any type",
                    Field::Format => "VST3 and VST2",
                };
                let current = self.library.chosen(*field);
                let mut items = vec![
                    item("", any, Action::LibraryFilter(*field, None)).checked(current.is_none()),
                ];
                items.extend(
                    self.library
                        .options(*field)
                        .into_iter()
                        .map(|(name, count)| {
                            let on = current == Some(name.as_str());
                            item(
                                "",
                                format!("{name} ({count})"),
                                Action::LibraryFilter(*field, Some(name)),
                            )
                            .checked(on)
                        }),
                );
                items
            }
            MenuKind::Plugin(key) => {
                let Some(group) = self.library.find(key) else {
                    return Vec::new();
                };
                let shelf = &self.library.shelf;
                let (favorite, hidden) =
                    (shelf.favorites.contains(key), shelf.hidden.contains(key));
                let one = group.variants.len() == 1;
                let mut items: Vec<Item> = group
                    .variants
                    .iter()
                    .map(|(label, entry)| {
                        let name = if one {
                            "Add to the mic chain".to_owned()
                        } else {
                            format!("Add {}", label.to_lowercase())
                        };
                        item("", name, Action::AddPlugin(entry.clone())).icon("icons/plus.svg")
                    })
                    .collect();
                let path = group.preferred().path.clone();
                items.extend([
                    item(
                        "",
                        if favorite {
                            "Remove from favorites"
                        } else {
                            "Add to favorites"
                        },
                        Action::FavoritePlugin(key.clone()),
                    )
                    .icon("icons/star.svg"),
                    item(
                        "",
                        if hidden {
                            "Offer in Add effect"
                        } else {
                            "Leave out of Add effect"
                        },
                        Action::HidePlugin(key.clone(), !hidden),
                    )
                    .icon("icons/power.svg"),
                    item("", "Show in File Explorer", Action::ShowFile(path.clone()))
                        .icon("icons/folder.svg"),
                    item("", "Copy file path", Action::CopyText(path)).icon("icons/copy.svg"),
                ]);
                items
            }
            MenuKind::Channel(channel) => self.channel_items(channel),
            MenuKind::Mix(mix) => vec![
                item("", "Rename", Action::RenameMix(mix.clone())).icon("icons/edit.svg"),
                item("", "Remove", Action::RemoveMix(mix.clone()))
                    .icon("icons/trash.svg")
                    .danger(),
            ],
            MenuKind::MixOutputs(mix) => self.mix_output_items(mix),
            MenuKind::HotkeySound => self
                .board
                .clips
                .iter()
                .filter(|clip| self.hotkey(&hotkeys::pad(&clip.id)).is_none())
                .map(|clip| {
                    item("", clip.name.clone(), Action::SoundHotkey(clip.id.clone()))
                        .icon("icons/grid.svg")
                })
                .collect(),
            MenuKind::QuietOutput => self.quiet_output_items(),
            MenuKind::Theme(theme, light) => self.theme_items(theme, *light),
            MenuKind::Clip(clip) => {
                let color = self.board.clip(clip).and_then(|c| c.color.clone());
                let mut none = item("", "No colour", Action::ColorSound(clip.clone(), None))
                    .checked(color.is_none());
                none.swatch = Some(None);
                let mut items = vec![none];
                items.extend(PAD_COLORS.iter().map(|(name, _, swatch)| {
                    let on = color
                        .as_deref()
                        .is_some_and(|c| c.eq_ignore_ascii_case(name));
                    let mut item =
                        item("", *name, Action::ColorSound(clip.clone(), Some(name))).checked(on);
                    item.swatch = Some(Some(*swatch));
                    item
                }));
                items.push(
                    item("", "Volume and trim", Action::EditSound(clip.clone()))
                        .icon("icons/wave.svg"),
                );
                items.push(
                    item(
                        "",
                        "Make another sound from this track",
                        Action::DuplicateSound(clip.clone()),
                    )
                    .icon("icons/plus.svg"),
                );
                let pictured = self.board.clip(clip).is_some_and(|c| c.image.is_some());
                let picture = if pictured {
                    "Change picture…"
                } else {
                    "Choose a picture…"
                };
                items.push(
                    item("", picture, Action::SoundPicture(clip.clone())).icon("icons/image.svg"),
                );
                if pictured {
                    items.push(
                        item("", "Remove picture", Action::PlainSound(clip.clone()))
                            .icon("icons/close.svg"),
                    );
                }
                match self.hotkey(&hotkeys::pad(clip)) {
                    Some(keys) => items.extend([
                        item(
                            "",
                            format!("Change hotkey ({keys})"),
                            Action::SoundHotkey(clip.clone()),
                        )
                        .icon("icons/keyboard.svg"),
                        item("", "Remove hotkey", Action::ClearSoundHotkey(clip.clone()))
                            .icon("icons/close.svg"),
                    ]),
                    None => items.push(
                        item("", "Set a hotkey", Action::SoundHotkey(clip.clone()))
                            .icon("icons/keyboard.svg"),
                    ),
                }
                items.extend([
                    item("", "Rename", Action::RenameSound(clip.clone())).icon("icons/edit.svg"),
                    item("", "Delete", Action::DeleteSound(clip.clone()))
                        .icon("icons/trash.svg")
                        .danger(),
                ]);
                items
            }
        };
        if !menu.query.is_empty() {
            items.retain(|item| {
                let also = also_called(item);
                matches(
                    &menu.query,
                    &format!("{} {} {also}", item.title, item.detail),
                )
            });
        } else if menu.kind == MenuKind::AddEffect {
            let mut categories = items
                .iter()
                .map(|item| item.section)
                .filter(|section| !section.is_empty());
            if let Some(first) = categories.next()
                && categories.any(|section| section != first)
            {
                // Searching looks into the closed ones too.
                items = fold(items, &self.closed_categories());
            }
        }
        items
    }

    fn effect_items(&self, target: &ChainTarget, index: usize) -> Vec<Item> {
        let effects = &self.chain(target).effects;
        let Some(effect) = effects.get(index) else {
            return Vec::new();
        };
        let mut items = vec![
            item(
                "",
                if effect.enabled {
                    "Turn off"
                } else {
                    "Turn on"
                },
                Action::ToggleEffect(index),
            )
            .icon("icons/power.svg"),
        ];
        if let Some(plugin) = &effect.plugin {
            items.push(
                item(
                    "",
                    "Open in its own window",
                    Action::PopOut(plugin.id.clone()),
                )
                .icon("icons/popout.svg"),
            );
        } else {
            items.push(item("", "Reset", Action::ResetEffect(index)).icon("icons/reset.svg"));
        }
        items.push(item("", "Duplicate", Action::DuplicateEffect(index)).icon("icons/copy.svg"));
        if index > 0 {
            items.push(
                item("", "Move up", Action::MoveEffect(index, index - 1)).icon("icons/up.svg"),
            );
        }
        if index + 1 < effects.len() {
            items.push(
                item("", "Move down", Action::MoveEffect(index, index + 1)).icon("icons/down.svg"),
            );
        }
        items.push(
            item("", "Remove", Action::RemoveEffect(index))
                .icon("icons/trash.svg")
                .danger(),
        );
        items
    }

    /// Whether an app stays in the mixer while it is quiet.
    fn keep_item(&self, exe: &str) -> Item {
        let kept = self.app_choice(exe) == Some(true);
        let choice = (!kept).then_some(true);
        item(
            "App",
            "Keep while quiet",
            Action::ShowApp(exe.into(), choice),
        )
        .icon("icons/star.svg")
        .checked(kept)
    }

    fn channel_items(&self, channel: &str) -> Vec<Item> {
        if let Some(exe) = idle_app(channel) {
            return vec![
                self.keep_item(exe),
                item(
                    "App",
                    "Hide from the mixer",
                    Action::ShowApp(exe.into(), Some(false)),
                )
                .icon("icons/close.svg"),
            ];
        }
        let mut items = Vec::new();
        if channel != "soundboard" && channel != "input2" {
            items.extend(self.speaker_items(channel));
            // Only the channel for apps there is no room for has more than one.
            let alone = channel != "apps";
            if alone {
                items.push(
                    item("App", "Rename", Action::RenameChannel(channel.into()))
                        .icon("icons/edit.svg"),
                );
            }
            for app in self.apps_in(channel).filter(|_| alone) {
                items.push(self.keep_item(&app.exe));
            }
            for app in self.apps_in(channel) {
                let name = if alone {
                    "Stop sharing".to_owned()
                } else {
                    format!("Stop sharing {}", app.name)
                };
                items.push(
                    item(
                        "App",
                        name,
                        Action::App(json!({ "exe": app.exe, "enabled": false })),
                    )
                    .icon("icons/close.svg")
                    .danger(),
                );
            }
        }
        if channel == "input2" {
            let buffer = |label, detail, value| {
                item(
                    "Delay",
                    label,
                    Action::Channel(json!({ "id": "input2", "buffer": value })),
                )
                .detail(detail)
            };
            items.push(buffer("Steady", "40 ms, safest", "steady"));
            items.push(buffer("Balanced", "25 ms", "balanced"));
            items.push(buffer("Quick", "15 ms, may crackle", "quick"));
            items.push(
                item(
                    "Input",
                    "Turn off",
                    Action::Channel(json!({ "id": "input2", "enabled": false })),
                )
                .icon("icons/power.svg")
                .danger(),
            );
        }
        items
    }

    fn search_items(&self, query: &str) -> Vec<Item> {
        let settings = &self.audio.settings;
        let mut items = vec![
            item(
                "Do",
                if self.is_running() {
                    "Stop audio"
                } else {
                    "Start audio"
                },
                Action::ToggleAudio,
            )
            .icon("icons/power.svg"),
            item(
                "Do",
                if settings.muted {
                    "Unmute microphone"
                } else {
                    "Mute microphone"
                },
                Action::ToggleMute,
            )
            .icon("icons/mic-off.svg"),
            item(
                "Do",
                if settings.monitor_enabled {
                    "Stop listening to yourself"
                } else {
                    "Listen to yourself"
                },
                Action::ToggleMonitor,
            )
            .icon("icons/headphones.svg"),
            item(
                "Do",
                if self.mic_chain.bypassed {
                    "Turn mic effects on"
                } else {
                    "Bypass mic effects"
                },
                Action::ToggleBypass,
            )
            .icon("icons/wave.svg"),
            item("Do", "Stop all sounds", Action::StopSounds).icon("icons/stop.svg"),
            item("Do", "Sound check", Action::SoundCheck)
                .detail("Record ten seconds and hear them back")
                .icon("icons/play.svg"),
            item("Do", "Check my mic level", Action::LevelCheck).icon("icons/gain.svg"),
            item("Do", "Tune my voice", Action::TuneVoice)
                .detail("Record a little and hear a suggestion")
                .icon("icons/wave.svg"),
            item("Do", "Setup guide", Action::SetupGuide).icon("icons/sparkle.svg"),
            item("Do", "Use yap in another app (MCP)", Action::AgentSetup)
                .icon("icons/sparkle.svg"),
            item("Do", "Import a preset…", Action::ImportPreset).icon("icons/folder.svg"),
            item("Do", "Save preset as…", Action::NamePreset).icon("icons/star.svg"),
            item("Do", "Change the theme's colours", Action::EditTheme)
                .icon("icons/appearance.svg"),
            item("Do", "Get a sound from a link", Action::SoundLink).icon("icons/link.svg"),
            item("Do", "Search AutoEq headphones…", Action::SearchAutoEq)
                .detail("Find and load a headphone EQ profile")
                .icon("icons/headphones.svg"),
            item("Do", "Browse themes on Open VSX", Action::ThemeStore)
                .icon("icons/appearance.svg"),
            item("Do", "Import a theme…", Action::ImportTheme).icon("icons/folder.svg"),
        ];
        if self.community_from.is_some() {
            let open = Action::Community(CommunityAction::Open);
            items.push(item("Do", "Browse community presets", open).icon("icons/store.svg"));
        }
        items.extend(
            self.pages()
                .into_iter()
                .map(|tab| item("Go to", tab.label(), Action::Tab(tab)).icon(tab.icon())),
        );
        items.extend(MainTab::OPTIONAL.map(|tab| {
            let on = self.page_on(tab);
            let turn = if on { "Turn off" } else { "Turn on" };
            item(
                "Pages",
                format!("{turn} {}", tab.label()),
                Action::Page(tab, !on),
            )
            .icon(tab.icon())
        }));
        items.extend(SettingsTab::ALL.map(|tab| {
            item(
                "Go to",
                format!("{} settings", tab.label()),
                Action::Settings(tab),
            )
            .icon("icons/settings.svg")
        }));
        if !query.is_empty() {
            items.extend(crate::scale::SCALES.map(|percent| {
                item(
                    "Interface size",
                    format!("{percent}%"),
                    Action::Scale(percent),
                )
                .checked(self.scale_choice() == percent)
                .icon("icons/appearance.svg")
            }));
            let theme = self.theme();
            let own = [("yap Dark", OWN, false), ("yap Light", OWN, true)];
            let all = self.themes.all.iter();
            let all = all.map(|t| (t.name.as_str(), t.id.as_str(), t.light));
            items.extend(own.into_iter().chain(all).map(|(name, id, light)| {
                item(
                    "Themes",
                    name,
                    Action::Theme(id.into(), light, ThemeEdit::Use),
                )
                .checked(theme.id == id && theme.light == light)
                .icon("icons/appearance.svg")
            }));
            items.extend(self.presets.iter().map(|name| {
                item("Presets", name.clone(), Action::LoadPreset(name.clone()))
                    .icon("icons/star.svg")
            }));
            items.extend(self.board.clips.iter().map(|clip| {
                item(
                    "Sounds",
                    clip.name.clone(),
                    Action::PlaySound(clip.id.clone()),
                )
                .icon("icons/play.svg")
            }));
            let vocal = self.has_vocal_pack();
            if vocal {
                items.extend(VOCAL_CHAINS.iter().enumerate().map(|(index, chain)| {
                    item(
                        "Vocal chains",
                        chain.name.clone(),
                        Action::LoadVocalChain(index),
                    )
                    .detail(chain.detail.clone())
                    .icon("icons/sparkle.svg")
                }));
            }
            let built_in = BUILT_INS
                .iter()
                .filter(|(kind, ..)| vocal || !kind.is_vocal());
            items.extend(built_in.map(|(kind, name, _, glyph)| {
                item("Add an effect", *name, Action::AddEffect(*kind)).icon(glyph)
            }));
            items.extend(self.library.offered().iter().flatten().map(|group| {
                item(
                    "Add an effect",
                    group.name.clone(),
                    Action::AddPlugin(group.preferred().clone()),
                )
                .detail(group.vendor.clone())
                .icon("icons/plugin.svg")
            }));
            items.retain(|item| {
                matches(
                    query,
                    &format!(
                        "{} {} {} {}",
                        item.section,
                        item.title,
                        item.detail,
                        also_called(item)
                    ),
                )
            });
        }
        items
    }

    pub fn on_menu_key(
        &mut self,
        key: &str,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let step = |index: usize, count: usize| match key {
            "up" => index.checked_sub(1).unwrap_or(count.saturating_sub(1)),
            _ => {
                if index + 1 < count {
                    index + 1
                } else {
                    0
                }
            }
        };
        if let Some(mut search) = self.search.take() {
            let items = self.search_items(&search.query);
            match key {
                "up" | "down" => {
                    search.index = step(search.index, items.len());
                    search.scroll.scroll_to_item(search.index);
                }
                "enter" => {
                    if let Some(item) = items.get(search.index).filter(|item| !item.taken) {
                        let action = item.action.clone();
                        self.run(action, window, cx);
                        return;
                    }
                }
                _ => {
                    if Self::type_filter(&mut search.query, event, cx) {
                        search.index = 0;
                    }
                }
            }
            self.search = Some(search);
        } else if let Some(mut menu) = self.menu.take() {
            let items = self.menu_items(&menu);
            match key {
                "up" | "down" => {
                    let next = match menu.index {
                        Some(index) => step(index, items.len()),
                        None => 0,
                    };
                    menu.index = Some(next);
                    menu.on_star = false;
                    menu.scroll.scroll_to_item(next);
                }
                "right" | "left" => {
                    let row = menu.index.and_then(|index| items.get(index));
                    menu.on_star = key == "right" && row.is_some_and(|item| item.star.is_some());
                }
                "enter" | "space" if menu.on_star => {
                    let row = menu.index.and_then(|index| items.get(index));
                    if let Some((star, _)) = row.and_then(|item| item.star.clone()) {
                        self.library.toggle_favorite(&star);
                        // The row moved; the keyboard goes with it.
                        menu.index = self
                            .menu_items(&menu)
                            .iter()
                            .position(|item| matches!(&item.star, Some((key, _)) if *key == star));
                        // It has none in a closed category.
                        menu.on_star = menu.index.is_some();
                        if let Some(index) = menu.index {
                            menu.scroll.scroll_to_item(index);
                        }
                    }
                }
                "enter" => {
                    let index = menu.index.unwrap_or(0);
                    if let Some(item) = items.get(index).filter(|item| {
                        !item.taken && (menu.index.is_some() || !menu.query.is_empty())
                    }) {
                        let action = item.action.clone();
                        self.run(action, window, cx);
                        return;
                    }
                }
                _ => {
                    if menu.kind == MenuKind::AddEffect
                        && Self::type_filter(&mut menu.query, event, cx)
                    {
                        menu.index = None;
                        menu.on_star = false;
                    }
                }
            }
            self.menu = Some(menu);
        }
    }

    fn add(&mut self, effect: EffectConfig) {
        let target = self.target();
        if self.chain(&target).effects.len() >= 16 {
            self.say("A chain can have up to 16 effects.");
            return;
        }
        let selected = self.selected(&target);
        let at = if self.chain(&target).effects.is_empty() {
            0
        } else {
            selected + 1
        };
        self.insert_effect(&target, at, effect);
        self.open_detail();
    }

    fn begin_edit(&mut self, target: EditTarget, text: String, window: &Window) {
        take_keyboard(window);
        self.edit = Some(Edit {
            target,
            text,
            selected: true,
        });
    }

    pub fn run(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let menu = self.menu.take();
        let anchor = menu.as_ref().map(|menu| menu.anchor.clone());
        self.search = None;
        let target = self.target();
        match action {
            Action::Configure(patch) => self.configure(patch),
            Action::Headphones(patch) => self.pick_headphone_device(patch),
            Action::HeadphoneRouting(on) => {
                self.audio.settings.headphones.route_windows_output = on;
                self.engine.send_fire_and_forget(
                    "headphones.configure",
                    json!({ "routeWindowsOutput": on }),
                );
            }
            Action::Channel(patch) => {
                self.engine
                    .request("channels.changed", "channels.set", patch)
            }
            Action::App(patch) => self.engine.request("apps", "apps.set", patch),
            Action::ShowApp(exe, choice) => self.show_app(&exe, choice),
            Action::QuietApps(on) => {
                self.prefs.set("MixerQuiet", json!(on));
                self.menu = menu;
            }
            Action::Fold(section) => {
                self.fold_category(section);
                self.menu = menu;
            }
            // These stay open, to try one after the other.
            Action::FooterModule(module) => {
                self.toggle_module(module);
                self.menu = menu;
            }
            Action::FooterLevels(style) => {
                self.set_level_style(style);
                self.menu = menu;
            }
            Action::MixerView(view) => {
                self.set_mixer_view(view);
                self.menu = menu;
            }
            Action::EqView(setting) => {
                self.set_eq_view(setting);
                if !matches!(setting, EqSetting::Range(_)) {
                    self.menu = menu;
                }
            }
            Action::EqBand(target, index, band, edit) => self.edit_eq(&target, index, band, edit),
            Action::ResetFooter => self.reset_footer(),
            Action::UseCable(id) => self.use_cable(&id),
            Action::GetCable(offer) => self.get_cable(offer, Purpose::Microphone, cx),
            Action::FixCable => self.fix_cable(),
            Action::StopCable => self.stop_cable(),
            Action::LoadPreset(name) => {
                self.keep_trial();
                self.engine
                    .request("preset.load", "presets.load", json!({ "name": name }));
                self.prefs.set("Preset", json!(name));
                self.preset = Some(name);
            }
            Action::LoadStarter(index) => self.load_mic_chain(starter(index)),
            Action::LoadVocalChain(index) => self.load_mic_chain(vocal_chain(index)),
            Action::TuneVoice => self.open_voice(),
            Action::NamePreset => {
                self.show_tab(MainTab::Mic);
                let name = self.preset.clone().unwrap_or_else(|| "My voice".into());
                self.begin_edit(EditTarget::PresetName, name, window);
            }
            Action::RenamePreset(name) => {
                self.begin_edit(EditTarget::PresetRename(name.clone()), name, window);
            }
            Action::DuplicatePreset(name) => self.duplicate_preset(&name, cx),
            Action::ImportPreset => self.import_preset(cx),
            Action::ExportPreset(name) => self.export_preset(&name, cx),
            Action::DeletePreset(name) => {
                self.engine
                    .request("presets", "presets.delete", json!({ "name": name }));
                self.preset = None;
                self.prefs.set("Preset", Value::Null);
            }
            Action::AddEffect(kind) => {
                if !matches!(self.tab, MainTab::Mic | MainTab::Headphones)
                    && self.mixer_fx.is_none()
                    || self.settings_open
                {
                    self.show_tab(MainTab::Mic);
                }
                if kind == EffectKind::Tune && self.target() == ChainTarget::Headphones {
                    self.show_tab(MainTab::Mic);
                }
                self.add(new_effect(kind));
            }
            Action::TuneKey(target, index, tonic, scale) => {
                self.set_tune_key(&target, index, tonic, scale);
            }
            Action::LibraryView(view) => self.library.show(view),
            Action::LibraryFilter(field, value) => self.library.choose(field, value),
            Action::AddPluginFolder => self.add_plugin_folder(cx),
            Action::FavoritePlugin(key) => self.library.toggle_favorite(&key),
            Action::HidePlugin(key, on) => self.library.hide(&key, on),
            Action::ShowFile(path) => cx.reveal_path(std::path::Path::new(&path)),
            Action::CopyText(text) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                self.say("Copied");
            }
            Action::AddPlugin(plugin) => {
                if target != ChainTarget::Mic
                    || self.settings_open
                    || !matches!(self.tab, MainTab::Mic | MainTab::Mixer)
                {
                    self.show_tab(MainTab::Mic);
                }
                self.library.used(&plugin);
                let plugin = PluginRef {
                    id: new_id(),
                    path: plugin.path.clone(),
                    class_id: plugin.class_id.clone(),
                    name: plugin.name.clone(),
                    vendor: plugin.vendor.clone(),
                    ..Default::default()
                };
                self.add(EffectConfig {
                    kind: EffectKind::Plugin,
                    plugin: Some(plugin),
                    ..Default::default()
                });
            }
            Action::ToggleEffect(index) => {
                self.update_effect(&target, index, |e| e.enabled = !e.enabled)
            }
            Action::DuplicateEffect(index) => {
                if let Some(mut effect) = self.chain(&target).effects.get(index).cloned() {
                    if let Some(plugin) = &mut effect.plugin {
                        plugin.id = new_id();
                    }
                    self.select(&target, index);
                    self.add(effect);
                }
            }
            Action::ResetEffect(index) => self.update_effect(&target, index, |effect| {
                let enabled = effect.enabled;
                *effect = new_effect(effect.kind);
                effect.enabled = enabled;
            }),
            Action::MoveEffect(from, to) => self.move_effect(&target, from, to),
            Action::RemoveEffect(index) => {
                self.remove_effect(&target, index, -1.0);
            }
            Action::ResumePlugins(plugin) => {
                let params = plugin.map_or_else(|| json!({}), |id| json!({ "id": id }));
                self.engine.request("state", "plugins.resume", params);
                self.plugin_host.forget();
            }
            Action::PopOut(id) => {
                self.plugin_host.close(&self.engine);
                self.plugin_host.popped_out = Some(id.clone());
                crate::plugin_host::PluginHost::allow_foreground(
                    self.engine_info.as_ref().map(|i| i.pid),
                );
                self.engine
                    .request("popout", "plugins.openEditor", json!({ "id": id }));
            }
            Action::Tab(tab) => self.show_tab(tab),
            Action::Page(tab, on) => {
                self.turn_page_on(tab, on);
                self.menu = menu.filter(|menu| menu.kind == MenuKind::Tabs);
            }
            Action::Settings(tab) => self.show_settings(tab),
            Action::ToggleAudio => self.toggle_audio(),
            Action::ToggleMute => self.set_muted(!self.audio.settings.muted),
            Action::ToggleMonitor => self.toggle_monitor(),
            Action::ToggleBypass => {
                self.mic_chain.bypassed = !self.mic_chain.bypassed;
                self.chain_changed(&ChainTarget::Mic);
            }
            Action::StopSounds => self.engine.request("sounds", "sounds.stop", json!({})),
            Action::BoardView(view) => {
                self.prefs
                    .set("SoundboardView", json!(crate::soundboard::VIEWS[view]));
            }
            Action::SortSounds => {
                self.board.sort_by_color();
                self.say("Sorted by colour");
            }
            Action::PlaySound(id) => self.play_sound(&id),
            Action::RenameSound(id) => {
                let name = self
                    .board
                    .clip(&id)
                    .map(|c| c.name.clone())
                    .unwrap_or_default();
                self.begin_edit(EditTarget::ClipName(id), name, window);
            }
            Action::ColorSound(id, color) => {
                if let Some(clip) = self.board.clip_mut(&id) {
                    clip.color = color.map(str::to_owned);
                    self.board.save();
                }
            }
            Action::EditSound(id) => self.edit_sound(&id, cx),
            Action::DuplicateSound(id) => self.duplicate_clip(&id, cx),
            Action::DeleteSound(id) => self.delete_sound(&id),
            Action::ImportSounds => self.choose_sounds(cx),
            Action::SoundLink => self.open_link_page(window),
            Action::AgentSetup => self.open_agent_page(window, cx),
            Action::SoundPicture(id) => self.choose_picture(id, cx),
            Action::PlainSound(id) => self.set_picture(&id, None),
            Action::SearchAutoEq => self.open_autoeq_picker(window, cx),
            Action::PasteEq => self.paste_eq(cx),
            Action::OpenEq => self.choose_eq(cx),
            Action::AdvancedEq => self.start_advanced_eq(),
            Action::RenameChannel(id) => {
                let name = self
                    .channel(&id)
                    .map(|c| c.name.clone())
                    .unwrap_or_default();
                self.begin_edit(EditTarget::ChannelName(id), name, window);
            }
            Action::NewMix => {
                let number = self.channels.mixes.len() + 1;
                self.begin_edit(EditTarget::MixName(None), format!("Mix {number}"), window);
            }
            Action::RenameMix(id) => {
                let name = self.mix(&id).map(|m| m.name.clone()).unwrap_or_default();
                self.begin_edit(EditTarget::MixName(Some(id)), name, window);
            }
            Action::RemoveMix(id) => {
                let params = json!({ "id": id });
                self.engine
                    .request("channels.changed", "mixes.remove", params);
            }
            Action::Mix(patch) => self.engine.request("channels.changed", "mixes.set", patch),
            Action::HideApp(exe, on) => self.hide_app(&exe, on),
            Action::QuietOutput(id, name) => self.engine.request(
                "apps",
                "apps.setOutput",
                json!({ "enabled": true, "deviceId": id, "deviceName": name }),
            ),
            Action::Open(kind) => {
                if let Some(anchor) = anchor {
                    self.open_menu(kind, &anchor, window);
                }
            }
            Action::SoundHotkey(id) => {
                take_keyboard(window);
                self.capturing = Some(hotkeys::pad(&id));
            }
            Action::ClearSoundHotkey(id) => self.set_hotkey(&hotkeys::pad(&id), None),
            Action::SetupGuide => self.open_guide(0),
            Action::SoundCheck => {
                self.show_settings(SettingsTab::Audio);
                self.toggle_sound_check();
            }
            Action::LevelCheck => {
                self.show_settings(SettingsTab::Audio);
                self.check_level();
            }
            Action::Scale(percent) => self.set_scale(percent),
            Action::KeySource(id) => {
                self.prefs.set("MixerKey", json!(id));
                self.key_detector.clear();
            }
            Action::Camelot(on) => {
                let notation = if on { "Camelot" } else { "Names" };
                self.prefs.set("KeyNotation", json!(notation));
            }
            Action::OpenUrl(url) => cx.open_url(url),
            Action::CheckForUpdates => {
                // The answer shows on the About page.
                self.show_settings(SettingsTab::About);
                self.updater.check();
            }
            Action::UpdateNow => self.update_now(cx),
            Action::Quit => self.quit(cx),
            Action::UndoRemove => self.undo_remove(),
            Action::Theme(theme, light, edit) => self.change_theme(&theme, light, edit, window, cx),
            Action::RestoreTheme => self.restore_theme(),
            Action::ThemeStore => self.open_theme_store(window),
            Action::Community(action) => self.run_community(action, window, cx),
            Action::ImportTheme => self.choose_theme_files(cx),
            Action::EditTheme => {
                let theme = self.theme();
                self.edit_theme(&theme);
            }
            Action::Dismiss => self.toast = None,
        }
        cx.notify();
    }

    fn render_row(
        &self,
        key: String,
        item: &Item,
        highlighted: bool,
        on_star: bool,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let action = item.action.clone();
        let ink = if item.danger { p.red } else { p.text_primary };
        let row = SharedString::from(key.clone());
        let star = item.star.as_ref().map(|(favorite, on)| {
            self.render_star(favorite, *on, highlighted, on_star, row.clone(), cx, p)
        });
        div()
            .id(id(key))
            .group(row)
            .h(px(item.height()))
            .flex_none()
            .px_2()
            .rounded(px(8.0))
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .when(highlighted, |el| el.bg(p.quiet_hover_bg))
            .map(|el| {
                if item.taken {
                    el.opacity(0.5).cursor_default()
                } else {
                    el.hover(move |s| s.bg(p.quiet_hover_bg))
                }
            })
            .map(|el| match (&item.image, item.icon) {
                (Some(image), _) => el.child(img(image.clone()).size(px(20.0)).flex_none()),
                // In the place of the icons above and below it.
                (None, Some("icons/app.svg")) => el.child(
                    div()
                        .size(px(20.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("icons/app.svg", px(16.0), p.text_secondary)),
                ),
                (None, Some(glyph)) => el.child(icon(
                    glyph,
                    px(15.0),
                    if item.danger { p.red } else { p.text_secondary },
                )),
                (None, None) => el,
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        text(item.title.clone(), 13.0, ink)
                            .line_height(px(17.0))
                            .truncate()
                            .when(item.checked, |el| el.font_weight(FontWeight::SEMIBOLD)),
                    )
                    .when(!item.detail.is_empty(), |el| {
                        el.child(
                            text(item.detail.clone(), 11.0, p.text_tertiary)
                                .line_height(px(15.0))
                                .truncate(),
                        )
                    }),
            )
            .when(item.checked, |el| {
                el.child(icon("icons/check.svg", px(14.0), p.accent))
            })
            .children(star)
            .when(!item.taken, |el| {
                el.on_click(
                    cx.listener(move |this, _, window, cx| this.run(action.clone(), window, cx)),
                )
            })
    }

    /// The heading of a category, which closes and opens it.
    fn render_heading(
        &self,
        item: &Item,
        open: bool,
        highlighted: bool,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let action = item.action.clone();
        let glyph = if open {
            "icons/chevron-down.svg"
        } else {
            "icons/chevron-right.svg"
        };
        div()
            .id(id(format!("category {}", item.section)))
            .h(px(item.height()))
            .px_2()
            .rounded(px(8.0))
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .when(highlighted, |el| el.bg(p.quiet_hover_bg))
            .hover(move |s| s.bg(p.quiet_hover_bg))
            .child(
                text(item.title.clone(), 11.0, p.text_tertiary)
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD),
            )
            // How many a closed one holds.
            .child(text(item.detail.clone(), 11.0, p.text_tertiary))
            .child(icon(glyph, px(11.0), p.text_secondary))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.run(action.clone(), window, cx);
                cx.notify();
            }))
    }

    /// The star at the end of a row. Only a favorite's shows by itself; the
    /// others come up with the row under the pointer or the keyboard.
    #[allow(clippy::too_many_arguments)]
    fn render_star(
        &self,
        favorite: &str,
        on: bool,
        highlighted: bool,
        on_star: bool,
        row: SharedString,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let (glyph, ink, tip) = if on {
            ("icons/star-full.svg", p.accent, "Remove from favorites")
        } else {
            ("icons/star.svg", p.text_secondary, "Add to favorites")
        };
        let key = favorite.to_owned();
        quiet(id(format!("favorite {favorite}")), p)
            .size(px(28.0))
            .px_0()
            .flex_none()
            .when(on_star, |el| el.bg(p.button_bg))
            .when(!on && !highlighted, |el| {
                el.opacity(0.0).group_hover(row, |s| s.opacity(1.0))
            })
            .child(icon(glyph, px(14.0), ink))
            .tooltip(move |_, cx| cx.new(|_| Tip(tip.into(), p)).into())
            // Not a click on the row, which adds the effect.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.library.toggle_favorite(&key);
                // Rows moved, so the keyboard's place is another row now.
                if let Some(menu) = &mut this.menu {
                    menu.index = None;
                    menu.on_star = false;
                }
                cx.stop_propagation();
                cx.notify();
            }))
    }

    /// The colours, side by side; they need no names.
    fn render_swatches(
        &self,
        items: &[Item],
        highlighted: Option<usize>,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let mut row = div()
            .h(px(SWATCHES))
            .flex_none()
            .flex()
            .items_center()
            .justify_between();
        for (index, item) in items.iter().enumerate() {
            let Some(color) = item.swatch else { continue };
            let action = item.action.clone();
            let fill = color.map_or(p.rail, |color| gpui::rgb(color).into());
            let mark = match (item.checked, color) {
                (true, Some(_)) => Some(("icons/check.svg", gpui::black().opacity(0.8))),
                (true, None) => Some(("icons/check.svg", p.text_primary)),
                (false, None) => Some(("icons/close.svg", p.text_secondary)),
                _ => None,
            };
            row =
                row.child(
                    div()
                        .id(id(format!("swatch {index}")))
                        .size(px(SWATCH))
                        .rounded(px(7.0))
                        .bg(fill)
                        .when(highlighted == Some(index), |el| el.opacity(0.75))
                        .hover(|s| s.opacity(0.75))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .children(mark.map(|(glyph, ink)| icon(glyph, px(12.0), ink)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run(action.clone(), window, cx)
                        })),
                );
        }
        row
    }

    /// The open dropdown, against its button: below it, or above when there is
    /// more room there, and at least as wide.
    pub fn render_menu(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Option<impl IntoElement + use<>> {
        let menu = self.menu.take()?;
        let items = self.menu_items(&menu);
        let anchor = self.anchors.borrow().get(&menu.anchor).copied();
        let (Some(button), viewport) = (anchor, window.viewport_size()) else {
            return None;
        };
        let (window_width, window_height) = (dp(viewport.width), dp(viewport.height));
        let (left, top) = (dp(button.left()), dp(button.top()));
        let (right, bottom) = (dp(button.right()), dp(button.bottom()));

        let (sections, named_sections) = {
            let mut names: Vec<&str> = items.iter().map(|i| i.section).collect();
            names.dedup();
            let named = names.iter().filter(|name| !name.is_empty()).count();
            (names.len(), named)
        };
        let folds = items.iter().any(|item| item.heading.is_some());
        let searchable = menu.kind == MenuKind::AddEffect;
        let filter = if searchable { row_height() + 2.0 } else { 0.0 };
        let wanted = 2.0 * PADDING
            + filter
            + items
                .iter()
                .filter(|i| i.swatch.is_none())
                .map(Item::height)
                .sum::<f32>()
                .max(line_height())
            + if items.iter().any(|i| i.swatch.is_some()) {
                SWATCHES
            } else {
                0.0
            }
            + if sections > 1 {
                (if folds {
                    0.0
                } else {
                    named_sections as f32 * SECTION
                }) + (sections - 1) as f32 * DIVIDER
            } else {
                0.0
            };
        let (below, above) = (window_height - bottom - 12.0, top - 12.0);
        let down = below >= wanted.min(MAX_HEIGHT) || below >= above;
        let height = wanted
            .min(MAX_HEIGHT)
            .min(if down { below } else { above })
            .max(row_height() + 2.0 * PADDING);
        let width = (right - left)
            .max(if searchable { 300.0 } else { 236.0 })
            .min(window_width - 16.0);
        // Its left edge on the button's, or its right edge when that runs out of the window.
        let x = if left + width <= window_width - 8.0 {
            left
        } else {
            (right - width).max(8.0)
        };
        // A small window has no room to look for an effect beside its chain.
        let full = searchable && self.compact;
        let t = (menu.opened.elapsed().as_secs_f32() / 0.12).min(1.0);
        self.animating |= t < 1.0;
        let ease = 1.0 - (1.0 - t).powi(3);
        let offset = (1.0 - ease) * 6.0;
        let y = if down {
            bottom + 4.0 - offset
        } else {
            top - 4.0 - height + offset
        };

        let mut list = div()
            .id("menu-list")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&menu.scroll)
            .flex()
            .flex_col();
        if items.iter().any(|item| item.swatch.is_some()) {
            list = list.child(self.render_swatches(&items, menu.index, cx, p));
        }
        let mut section = "";
        let more_cables = self.has_more_cables();
        for (index, item) in items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.swatch.is_none())
        {
            let header = sections > 1 && (index == 0 || item.section != section);
            section = item.section;
            let highlighted = menu.index == Some(index);
            // The header shares its row's element, so scrolling to a row counts rows.
            list = list.child(
                div()
                    .flex_none()
                    .when(header && index > 0, |el| {
                        let line = div().w_full().h(px(1.0)).bg(p.button_bg);
                        el.child(
                            div()
                                .h(px(DIVIDER))
                                .px_2()
                                .flex()
                                .items_center()
                                .child(line),
                        )
                    })
                    .when(header && !folds && !item.section.is_empty(), |el| {
                        let plus = more_cables && item.section == VIRTUAL_MIC;
                        el.child(
                            text(item.section, 11.0, p.text_tertiary)
                                .h(px(SECTION))
                                .pl_2()
                                .pr_1()
                                .flex()
                                .items_center()
                                .justify_between()
                                .font_weight(FontWeight::SEMIBOLD)
                                .when(plus, |el| el.child(self.render_more_cables(cx, p))),
                        )
                    })
                    .child(match item.heading {
                        Some(open) => self
                            .render_heading(item, open, highlighted, cx, p)
                            .into_any_element(),
                        None => self
                            .render_row(
                                format!("menu {index}"),
                                item,
                                highlighted,
                                highlighted && menu.on_star,
                                cx,
                                p,
                            )
                            .into_any_element(),
                    }),
            );
        }
        if items.is_empty() {
            let empty = match menu.kind {
                MenuKind::SecondInput => "No other inputs",
                MenuKind::QuietOutput => "No spare output. A virtual cable gives you one",
                _ => "Nothing found",
            };
            list = list.child(
                text(empty, 12.5, p.text_tertiary)
                    .h(px(line_height()))
                    .px_2()
                    .flex()
                    .items_center(),
            );
        }
        let bounds = menu.bounds.clone();
        let query = menu.query.clone();
        self.menu = Some(menu);
        Some(
            div()
                .id("menu-behind")
                .absolute()
                .inset_0()
                .when(full, |el| el.top(px(title_height())))
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id("menu")
                        .absolute()
                        .map(|el| {
                            if full {
                                return Self::filling(el, p);
                            }
                            el.left(px(x))
                                .top(px(y))
                                .w(px(width))
                                .h(px(height))
                                .p(px(PADDING))
                                .rounded(px(12.0))
                                .bg(p.dialog_bg)
                                .shadow_lg()
                        })
                        .opacity(ease)
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .flex()
                        .flex_col()
                        .child(
                            canvas(move |at, _, _| bounds.set(Some(at)), |_, _, _, _| {})
                                .absolute()
                                .inset_0(),
                        )
                        .when(searchable, |el| {
                            el.child(self.render_filter(
                                &query,
                                "Search effects and plugins",
                                cx,
                                p,
                            ))
                        })
                        .child(div().relative().flex_1().min_h_0().child(list)),
                ),
        )
    }

    /// The plus beside the virtual mics.
    fn render_more_cables(&self, cx: &mut Context<Self>, p: Palette) -> impl IntoElement + use<> {
        div()
            .id("more-cables")
            .size(px(24.0))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(p.quiet_hover_bg))
            .tooltip(move |_, cx| {
                cx.new(|_| crate::ui::Tip("Get another virtual mic".into(), p))
                    .into()
            })
            .child(icon("icons/plus.svg", px(14.0), p.text_secondary))
            .on_click(cx.listener(|this, _, window, cx| {
                this.run(Action::Open(MenuKind::MoreCables), window, cx);
                cx.notify();
            }))
    }

    fn render_filter(
        &self,
        query: &str,
        hint: &'static str,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let line = if query.is_empty() {
            text(hint, 13.0, p.text_tertiary)
        } else {
            Self::typed_line((query.to_owned(), false), 13.0, p)
        };
        div()
            .h(px(row_height() - 2.0))
            .mb(px(4.0))
            .flex_none()
            .px_2()
            .rounded(px(8.0))
            .bg(p.button_bg)
            .flex()
            .items_center()
            .gap_2()
            .child(icon("icons/search.svg", px(14.0), p.text_secondary))
            .child(line.flex_1().min_w_0().truncate())
            .child(
                quiet("close-list", p)
                    .size(px(24.0))
                    .flex_none()
                    .rounded(px(6.0))
                    .child(icon("icons/close.svg", px(12.0), p.text_secondary))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        this.search = None;
                        cx.stop_propagation();
                        cx.notify();
                    })),
            )
    }

    /// A list that has a small window to itself, under the title bar.
    fn filling<T: Styled>(list: T, p: Palette) -> T {
        list.inset_0()
            .px(px(12.0))
            .pb(px(8.0))
            .bg(p.window_bg.alpha(1.0))
    }

    pub fn render_search(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Option<impl IntoElement + use<>> {
        let search = self.search.take()?;
        let items = self.search_items(&search.query);
        let viewport = window.viewport_size();
        let width = (dp(viewport.width) - 24.0).min(560.0);
        let height = (dp(viewport.height) - 90.0).min(460.0);
        let t = (search.opened.elapsed().as_secs_f32() / 0.14).min(1.0);
        self.animating |= t < 1.0;
        let ease = 1.0 - (1.0 - t).powi(3);
        let mut list = div()
            .id("search-list")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&search.scroll)
            .flex()
            .flex_col();
        for (index, item) in items.iter().enumerate().take(120) {
            let highlighted = index == search.index;
            list = list.child(self.render_row(
                format!("search {index}"),
                item,
                highlighted,
                false,
                cx,
                p,
            ));
        }
        if items.is_empty() {
            list = list.child(
                text("Nothing found", 12.5, p.text_tertiary)
                    .h(px(row_height()))
                    .px_2()
                    .flex()
                    .items_center(),
            );
        }
        let query = search.query.clone();
        self.search = Some(search);
        let full = self.compact;
        Some(
            div()
                .id("search-behind")
                .absolute()
                .inset_0()
                .when(full, |el| el.top(px(title_height())))
                .occlude()
                .opacity(ease)
                .children(self.blurred.clone().filter(|_| !full).map(|image| {
                    img(image)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(gpui::ObjectFit::Fill)
                }))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(p
                            .scrim_bg
                            .opacity(if self.blurred.is_some() { 0.62 } else { 1.0 })),
                )
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.search = None;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .map(|el| {
                            if full {
                                return Self::filling(el.absolute(), p);
                            }
                            el.relative()
                                .top(px(8.0 * (1.0 - ease)))
                                .w(px(width))
                                .h(px(height))
                                .p_2()
                                .rounded(px(14.0))
                                .bg(p.dialog_bg)
                                .shadow_xl()
                        })
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .flex()
                        .flex_col()
                        .child(self.render_filter(
                            &query,
                            "Search pages, effects, presets and sounds",
                            cx,
                            p,
                        ))
                        .child(div().relative().flex_1().min_h_0().child(list)),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_filter_matches_every_word_anywhere() {
        assert!(matches("tune auto", "Auto-Tune Pro Antares"));
        assert!(!matches("tune waves", "Auto-Tune Pro Antares"));
    }

    #[test]
    fn favorites_stand_first_and_only_once() {
        let mut library = Library::default();
        let rows = |library: &Library, mic: bool| {
            let target = if mic {
                ChainTarget::Mic
            } else {
                ChainTarget::Headphones
            };
            effect_choices(library, &target, false)
                .into_iter()
                .map(|item| (item.section, item.title, item.star.unwrap().1))
                .collect::<Vec<_>>()
        };
        assert!(
            rows(&library, true)
                .iter()
                .all(|(section, _, on)| *section == "Built in" && !on)
        );

        library.toggle_favorite(&built_in_key(EffectKind::NoiseSuppression));
        library.toggle_favorite(&built_in_key(EffectKind::Gate));
        let mic = rows(&library, true);
        assert_eq!(mic[0], ("Favorites", "Gate".into(), true));
        assert_eq!(mic[1], ("Favorites", "Noise suppression".into(), true));
        assert_eq!(mic[2].0, "Built in");
        let vocal = BUILT_INS.iter().filter(|b| b.0.is_vocal()).count();
        assert_eq!(mic.len(), BUILT_INS.len() - vocal);

        // Headphones do not offer noise suppression, starred or not.
        let headphones = rows(&library, false);
        assert_eq!(headphones[0].1, "Gate");
        assert_eq!(headphones.len(), BUILT_INS.len() - vocal - 1);
        assert!(
            headphones
                .iter()
                .all(|(_, title, _)| title != "Noise suppression")
        );

        library.toggle_favorite(&built_in_key(EffectKind::Gate));
        assert_eq!(rows(&library, false)[0].0, "Built in");
    }

    #[test]
    fn a_closed_category_keeps_its_heading() {
        let all = || effect_choices(&Library::default(), &ChainTarget::Mic, true);
        let open = fold(all(), &[]);
        assert_eq!(open.len(), all().len() + 2);
        assert_eq!(open[0].heading, Some(true));

        let closed = fold(all(), &["Built in"]);
        let vocal = BUILT_INS.iter().filter(|b| b.0.is_vocal()).count();
        assert_eq!(closed[0].heading, Some(false));
        assert_eq!(closed[0].detail, (BUILT_INS.len() - vocal).to_string());
        assert_eq!(closed[1].title, "Vocal effects");
        assert_eq!(closed[1].heading, Some(true));
        assert_eq!(closed.len(), 2 + vocal);

        // An unsectioned top action like "Tune my voice" stays pinned and un-folded.
        let mut with_voice = vec![item("", "Tune my voice", Action::TuneVoice)];
        with_voice.extend(all());
        let folded = fold(with_voice, &["Built in"]);
        assert_eq!(folded[0].title, "Tune my voice");
        assert_eq!(folded[0].heading, None);
        assert_eq!(folded[1].title, "Built in");
        assert_eq!(folded[1].heading, Some(false));
    }

    #[test]
    fn vocal_effects_are_offered_unless_hidden() {
        let names = |vocal| {
            effect_choices(&Library::default(), &ChainTarget::Mic, vocal)
                .into_iter()
                .filter(|item| item.section == "Vocal effects")
                .map(|item| item.title)
                .collect::<Vec<_>>()
        };
        let vocal = ["Tune", "Reverb", "Delay", "Doubler", "Saturation"];
        assert_eq!(names(true), vocal);
        assert!(names(false).is_empty());
        let all = effect_choices(&Library::default(), &ChainTarget::Mic, true);
        assert_eq!(all.len(), BUILT_INS.len());
        // What everyone uses stands first.
        assert_eq!(all[0].title, "Parametric EQ");
        assert_eq!(all.last().unwrap().section, "Vocal effects");
    }
}
