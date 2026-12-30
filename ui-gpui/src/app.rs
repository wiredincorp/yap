//! The window's state, its link to the engine and the frame around the pages.
//! Each page, the menus and the footer are `impl YapApp` blocks of their own.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{
    Bounds, Context, DispatchPhase, FocusHandle, FontWeight, Hsla, KeyDownEvent, Modifiers,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, RenderImage,
    ScrollHandle, SharedString, Subscription, WeakEntity, Window, WindowAppearance,
    WindowControlArea, actions, canvas, div, linear_color_stop, linear_gradient, prelude::*, rgb,
    size,
};
use serde_json::{Value, json};

use crate::agent_page::AgentPage;
use crate::autoeq;
use crate::cable_install::{CableStatus, Installer};
use crate::cables::{self, Cable};
use crate::chain_types::{ChainConfig, EffectConfig, EffectKind, EqBand, EqShape};
use crate::community::{Community, Field, Trial};
use crate::community_api::Backend;
use crate::controls::{Meter, SLIDER_INSET, peak_to_meter};
use crate::delay_card::Delay;
use crate::device_page::{DevicePage, WheelDrag};
use crate::eq_editor::{EqDrag, EqView};
use crate::footer::{FooterView, Module, ModuleDrag};
use crate::guide::Guide;
use crate::headphones::AutoEqPicker;
use crate::hotkeys;
use crate::icons::icon;
use crate::ipc::{
    AnalysisFrame, AppInfo, AppOutput, AudioDeviceInfo, ChannelInfo, ChannelList, EngineAudioState,
    EngineClient, EngineEvent, EngineInfo, LevelReading, MeterSnapshot, SoundCheck, SoundPlaying,
    SoundboardState,
};
use crate::key_detector::KeyDetector;
use crate::levels::{LevelStyle, Trace};
use crate::link_page::LinkPage;
use crate::menu::MenuKind;
use crate::menu::{Action, Menu, Search};
use crate::motion;
use crate::new_input::NewInputs;
use crate::plugin_host::PluginHost;
use crate::plugins::Library;
use crate::routing::Warnings;
use crate::rows::{RowDrag, Rows, index_after_move};
use crate::scale::{dp, px, title_height};
use crate::scenes::SILENT;
use crate::screens::{ScreenDrag, ScreenState};
use crate::store::{Prefs, Soundboard};
use crate::strips::{StripDrag, Strips};
use crate::theme::{BackdropKind, Palette, ThemeMode, Tint, apply_window_backdrop, take_keyboard};
use crate::theme_editor::{ColorPart, ThemeEditor};
use crate::theme_page::ThemeStore;
use crate::themes::{OWN, Theme, Themes};
use crate::tune_editor::TuneView;
use crate::ui::{Tip, quiet, text};
use crate::update::{RELEASES, Stage, Updater};
use crate::values::{QUICK_EQ, ValueId};
use crate::voice_page::VoicePage;
use crate::window_pipe;

actions!(
    yap_gpui,
    [
        TogglePalette,
        OpenSettings,
        CloseOverlay,
        Larger,
        Smaller,
        NormalSize
    ]
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainTab {
    Mic,
    Headphones,
    Mixer,
    Soundboard,
    /// Presets from other people. Shown in the title logo and the page menu.
    Community,
}

impl MainTab {
    /// The pages that always have a tab, unless they are turned off.
    pub const ALL: [Self; 4] = [Self::Mic, Self::Headphones, Self::Mixer, Self::Soundboard];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mic => "Mic",
            Self::Headphones => "Headphones",
            Self::Mixer => "Mixer",
            Self::Soundboard => "Soundboard",
            Self::Community => "Community",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Mic => "icons/mic.svg",
            Self::Headphones => "icons/headphones.svg",
            Self::Mixer => "icons/sliders.svg",
            Self::Soundboard => "icons/grid.svg",
            Self::Community => "icons/store.svg",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Appearance,
    Audio,
    Hotkeys,
    Plugins,
    About,
}

impl SettingsTab {
    pub const ALL: [Self; 5] = [
        Self::Appearance,
        Self::Audio,
        Self::Hotkeys,
        Self::Plugins,
        Self::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Audio => "Audio",
            Self::Hotkeys => "Hotkeys",
            Self::Plugins => "Plugins",
            Self::About => "About",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Appearance => "icons/appearance.svg",
            Self::Audio => "icons/speaker.svg",
            Self::Hotkeys => "icons/keyboard.svg",
            Self::Plugins => "icons/plugin.svg",
            Self::About => "icons/info.svg",
        }
    }
}

/// Whose effects an editor changes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ChainTarget {
    Mic,
    Headphones,
    Channel(String),
}

/// What the pressed mouse is changing.
pub enum Drag {
    Knob {
        id: ValueId,
        y: f32,
        norm: f32,
        moved: bool,
        center: bool,
    },
    /// A slider or, when `vertical`, a fader, measured on the tracked element.
    Slider {
        id: ValueId,
        anchor: String,
        vertical: bool,
    },
    /// Something in the graph of an EQ.
    Eq(EqDrag),
    /// The picture of another effect.
    Screen(ScreenDrag),
    Trim {
        clip: String,
        end: bool,
    },
    Row(RowDrag),
    Strip(StripDrag),
    /// A part of the footer.
    Module(ModuleDrag),
    /// A field of the theme editor.
    Color(ColorPart),
    /// One of the wheels with devices.
    Wheel(WheelDrag),
}

#[derive(Debug, Clone, PartialEq)]
pub enum EditTarget {
    Value(ValueId),
    PresetName,
    /// The preset with this name gets a new one.
    PresetRename(String),
    PluginSearch,
    ClipName(String),
    /// A new app group, or the group with this ID.
    ChannelName(String),
    /// A new mix, or the mix with this ID.
    MixName(Option<String>),
    ThemeName(String),
    /// The colour the theme editor is on.
    ThemeColor,
    /// What to look for on Open VSX.
    StoreSearch,
    /// What to look for in AutoEq's headphone catalog.
    AutoEqSearch,
    /// A link to get a sound from, and where in it to start.
    LinkAddress,
    LinkStart,
    /// Something on the community page.
    Community(Field),
}

/// Text being typed in the window.
pub struct Edit {
    pub target: EditTarget,
    pub text: String,
    /// All of it is selected: typing replaces it.
    pub selected: bool,
}

pub type Anchors = Rc<RefCell<HashMap<String, Bounds<Pixels>>>>;

/// The key's source that is all the headphones play.
pub const EVERYTHING: &str = "headphones";

/// How long the engine's answers may lag behind what is being changed here.
const EDIT_SETTLE: Duration = Duration::from_millis(600);

pub struct YapApp {
    pub focus: FocusHandle,
    /// What other programs of the user ask of this window.
    pub requests: Option<std::sync::mpsc::Receiver<window_pipe::Request>>,
    pub engine: EngineClient,
    pub engine_info: Option<EngineInfo>,
    pub link: String,
    pub devices: Vec<AudioDeviceInfo>,
    pub audio: EngineAudioState,
    pub meters: MeterSnapshot,
    pub in_meter: Meter,
    pub out_meter: Meter,
    /// What the footer draws of both.
    pub in_trace: Trace,
    pub out_trace: Trace,
    /// Each mixer channel's newest peak and its meter.
    pub strip_meters: HashMap<String, (f32, Meter)>,
    pub analysis: Option<AnalysisFrame>,
    pub hp_analysis: Option<AnalysisFrame>,
    /// What the selected effect's display remembers.
    pub screen: ScreenState,

    pub tab: MainTab,
    pub settings_open: bool,
    pub settings_tab: SettingsTab,
    pub page_at: Instant,
    pub page_dir: f32,
    /// Values on their way to a target: pills, switches.
    glides: HashMap<String, f32>,
    pub dt: f32,
    /// Something is on its way to its place: every frame the screen has room
    /// for is drawn.
    pub animating: bool,
    /// Only levels move, which needs fewer frames: see [`LIVE_FRAME`].
    live: bool,
    /// The next frame of `live` is on its way.
    paced: bool,
    last_frame: Instant,

    pub prefs: Prefs,
    pub theme_choice: String,
    pub mode: ThemeMode,
    pub backdrop: BackdropKind,
    pub tint: Tint,
    pub themes: Themes,
    pub theme_editor: Option<ThemeEditor>,
    pub theme_store: Option<ThemeStore>,
    pub autoeq_catalog: Option<Arc<Vec<autoeq::Entry>>>,
    pub autoeq_picker: Option<AutoEqPicker>,
    /// The page the devices are chosen on, in place of all else.
    pub device_page: Option<DevicePage>,
    pub link_page: Option<LinkPage>,
    pub agent_page: Option<AgentPage>,
    pub voice_page: Option<VoicePage>,
    /// Where community presets are from. There are none without it.
    pub community_from: Option<Backend>,
    pub community: Option<Box<Community>>,
    /// Effects from someone else that are being tried.
    pub trial: Option<Trial>,
    /// The theme deleted last, for as long as its message shows.
    pub deleted_theme: Option<Theme>,
    /// The editor changed a theme, which is not saved yet.
    pub save_theme: bool,
    /// Windows has to be told of a change between light and dark.
    pub retheme: bool,

    pub mic_chain: ChainConfig,
    pub hp_chain: ChainConfig,
    pub channels: ChannelList,
    pub apps: Vec<AppInfo>,
    /// Where shared apps go that leave the speakers.
    pub app_output: AppOutput,
    /// Icons by executable; `None` while one is read, or when there is none.
    pub app_icons: HashMap<String, Option<Arc<RenderImage>>>,
    /// The mixer channel the engine was last asked to listen to.
    listening: Option<String>,
    /// The key of what the footer listens to.
    pub key_detector: KeyDetector,
    /// What `key_detector` listened to last.
    pub key_heard: String,
    key_sequence: u64,
    selected: HashMap<ChainTarget, usize>,
    /// How each effect list moves.
    pub rows: HashMap<ChainTarget, Rows>,
    /// The effect removed last, for as long as its message shows.
    pub undo: Option<(ChainTarget, usize, EffectConfig)>,
    pub editor_at: Instant,
    editor_dir: f32,
    pub selected_band: usize,
    pub eq: EqView,
    pub tune: TuneView,
    pub compact: bool,
    /// In the compact layout, the editor is open over its list.
    pub detail_open: bool,
    /// The mixer channel whose effects are open.
    pub mixer_fx: Option<String>,

    pub drag: Option<Drag>,
    pub anchors: Anchors,
    /// Where each scrolling area is.
    pub scrolls: HashMap<&'static str, ScrollHandle>,
    /// The window's width in this frame.
    pub width: f32,
    pub height: f32,
    pub updater: Updater,
    pub updating: bool,
    pub menu: Option<Menu>,
    pub search: Option<Search>,
    /// The window as it was when the search box opened, blurred.
    pub blurred: Option<Arc<RenderImage>>,
    pub edit: Option<Edit>,
    /// The action whose hotkey is being pressed.
    pub capturing: Option<String>,
    pub toast: Option<(String, Instant)>,

    pub plugin_host: PluginHost,
    pub library: Library,
    pub scan: Arc<Mutex<ScanState>>,
    pub presets: Vec<String>,
    pub preset: Option<String>,

    pub board: Soundboard,
    pub save_board: bool,
    pub playing: Vec<SoundPlaying>,
    pub selected_clip: Option<String>,
    /// A trim preview asked for while audio was stopped, played once it runs.
    pub pending_preview: Option<String>,
    pub waves: HashMap<String, Vec<f32>>,
    /// The part of the wave that shows, as shares of the whole sound.
    pub wave_view: (f64, f64),
    pub importing: usize,

    pub hotkeys: hotkeys::Hotkeys,
    pub strips: Strips,
    /// Levels of apps that are being shared, by executable: others, you.
    pub raising: HashMap<String, (f32, f32)>,
    /// When each app was last heard.
    pub heard: HashMap<String, Instant>,
    pub guide: Option<Guide>,
    pub cable_installer: Installer,
    pub new_inputs: NewInputs,
    /// The installed cables and what is wrong with them.
    pub cable_states: Vec<CableStatus>,
    asked_cables: Instant,
    pub sound_check: SoundCheck,
    pub level_check: LevelReading,
    asked_checks: Instant,
    pub footer: FooterView,
    pub warnings: Warnings,
    asked_routing: Instant,
    /// The pointer is on the delay in the footer, and its card is to be seen.
    pub delay_hovered: bool,
    pub delay_card_open: bool,
    pub delay: Option<Delay>,
    asked_delay: Instant,
    pub window_active: bool,

    /// Changes waiting to be sent: method, what they change, parameters.
    queued: Vec<(&'static str, String, Value)>,
    changed_chains: Vec<ChainTarget>,
    last_flush: Instant,
    last_edit: Instant,
    resync: bool,
    asked_channels: Instant,
    /// Since when the mixer shows; the engine listens to apps for it.
    pub mixer_since: Option<Instant>,
    asked_levels: Instant,
    asked_sounds: Instant,
    _subscriptions: Vec<Subscription>,
}

/// A plugin scan's progress, written by its thread.
#[derive(Default)]
pub struct ScanState {
    pub running: bool,
    pub message: String,
    pub finished: bool,
}

/// What the command line asked for.
pub struct Launch {
    pub pipe: String,
    pub engine: Option<PathBuf>,
    pub ephemeral: bool,
    pub theme: Option<ThemeMode>,
    /// The theme to show, for screenshots.
    pub theme_id: Option<String>,
    pub tab: MainTab,
    pub settings: Option<SettingsTab>,
    /// Opens the setup guide at this step.
    pub guide: Option<usize>,
    /// An update to show for a screenshot.
    pub update: Option<(crate::update::Version, Option<f32>)>,
    /// Where community presets are from, if there are any.
    pub community: Option<Backend>,
}

fn quick_eq_band(index: usize) -> EqBand {
    let shape = match index {
        0 => EqShape::LowShelf,
        4 => EqShape::HighShelf,
        _ => EqShape::Bell,
    };
    let q = if shape == EqShape::Bell { 1.0 } else { 0.707 };
    EqBand {
        shape,
        frequency_hz: QUICK_EQ[index].1,
        q,
        ..Default::default()
    }
}

impl YapApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, launch: Launch) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut prefs = Prefs::load(!launch.ephemeral);
        let themes = Themes::load(!launch.ephemeral);
        let shown = launch.theme_id.and_then(|id| themes.find(&id));
        if let Some(theme) = shown {
            prefs.set(Self::theme_key(theme.light), json!(theme.id));
        }
        let theme_choice = match launch.theme {
            _ if let Some(theme) = shown => if theme.light { "Light" } else { "Dark" }.into(),
            Some(ThemeMode::Light) => "Light".into(),
            Some(ThemeMode::Dark) => "Dark".into(),
            None => prefs.text("Theme").unwrap_or("Dark").to_owned(),
        };
        let tint = Tint {
            rgb: prefs
                .text("Tint")
                .and_then(|hex| u32::from_str_radix(hex.trim_start_matches('#'), 16).ok())
                .unwrap_or(crate::theme::TINTS[0].1),
            strength: prefs.number("TintStrength").unwrap_or(40.0) as f32 / 100.0,
        };
        let subscriptions = vec![
            cx.observe_window_activation(window, |this, window, cx| {
                this.window_active = window.is_window_active();
                if this.window_active {
                    PluginHost::allow_foreground(this.engine_info.as_ref().map(|i| i.pid));
                }
                this.follow_popup(cx);
                cx.notify();
            }),
            cx.observe_window_appearance(window, |this, window, cx| {
                this.apply_theme(window);
                cx.notify();
            }),
        ];
        // Answers, hotkeys and periodic questions; drawing runs on its own.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(25))
                    .await;
                if this.update(cx, |app, cx| app.poll(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        let long_ago = Instant::now()
            .checked_sub(Duration::from_secs(60))
            .unwrap_or_else(Instant::now);
        let preset = prefs.text("Preset").map(str::to_owned);
        let automatic = prefs
            .get("AutoUpdate")
            .and_then(Value::as_bool)
            .unwrap_or(true)
            && !launch.ephemeral;
        let mut updater = Updater::new(prefs.text("UpdateChannel"), automatic);
        if let Some((version, progress)) = launch.update {
            updater.pretend(version, progress);
        }
        let mut app = Self {
            scrolls: HashMap::new(),
            width: 0.0,
            height: 780.0,
            updater,
            updating: false,
            focus,
            requests: window_pipe::serve(format!("{}-window", launch.pipe)).ok(),
            engine: EngineClient::start(launch.pipe, launch.engine, launch.ephemeral),
            engine_info: None,
            link: "Starting the engine…".into(),
            devices: Vec::new(),
            audio: EngineAudioState::default(),
            meters: MeterSnapshot::default(),
            in_meter: Meter::default(),
            out_meter: Meter::default(),
            in_trace: Trace::default(),
            out_trace: Trace::default(),
            strip_meters: HashMap::new(),
            analysis: None,
            hp_analysis: None,
            screen: ScreenState::default(),
            tab: launch.tab,
            settings_open: launch.settings.is_some(),
            settings_tab: launch.settings.unwrap_or(SettingsTab::Appearance),
            page_at: long_ago,
            page_dir: 0.0,
            glides: HashMap::new(),
            dt: 0.016,
            animating: false,
            live: false,
            paced: false,
            last_frame: Instant::now(),
            theme_choice,
            mode: ThemeMode::Dark,
            backdrop: BackdropKind::from_label(prefs.text("Background").unwrap_or("Mica")),
            tint,
            themes,
            theme_editor: None,
            theme_store: None,
            autoeq_catalog: None,
            autoeq_picker: None,
            device_page: None,
            link_page: None,
            agent_page: None,
            voice_page: None,
            community_from: launch.community,
            community: None,
            trial: None,
            deleted_theme: None,
            save_theme: false,
            retheme: false,
            prefs,
            mic_chain: ChainConfig::default(),
            hp_chain: ChainConfig::default(),
            channels: ChannelList::default(),
            apps: Vec::new(),
            app_output: AppOutput::default(),
            selected: HashMap::new(),
            rows: HashMap::new(),
            undo: None,
            editor_at: long_ago,
            editor_dir: 0.0,
            selected_band: 0,
            eq: EqView::default(),
            tune: TuneView::default(),
            compact: false,
            detail_open: false,
            mixer_fx: None,
            drag: None,
            anchors: Anchors::default(),
            menu: None,
            search: None,
            blurred: None,
            edit: None,
            capturing: None,
            toast: None,
            plugin_host: PluginHost::default(),
            library: Library::load(!launch.ephemeral),
            scan: Arc::default(),
            presets: Vec::new(),
            preset,
            board: Soundboard::load(),
            save_board: false,
            playing: Vec::new(),
            selected_clip: None,
            pending_preview: None,
            waves: HashMap::new(),
            wave_view: (0.0, 1.0),
            importing: 0,
            // A test run must not take the user's keys.
            hotkeys: hotkeys::Hotkeys::new(!launch.ephemeral),
            strips: Strips::default(),
            raising: HashMap::new(),
            heard: HashMap::new(),
            guide: None,
            cable_installer: Installer::default(),
            new_inputs: NewInputs::default(),
            cable_states: Vec::new(),
            asked_cables: long_ago,
            sound_check: SoundCheck::default(),
            level_check: LevelReading::default(),
            asked_checks: long_ago,
            footer: FooterView::default(),
            warnings: Warnings::default(),
            asked_routing: long_ago,
            delay_hovered: false,
            delay_card_open: false,
            delay: None,
            asked_delay: long_ago,
            window_active: window.is_window_active(),
            app_icons: HashMap::new(),
            listening: None,
            key_detector: KeyDetector::default(),
            key_heard: String::new(),
            key_sequence: 0,
            queued: Vec::new(),
            changed_chains: Vec::new(),
            last_flush: long_ago,
            last_edit: long_ago,
            resync: false,
            asked_channels: long_ago,
            mixer_since: None,
            asked_levels: long_ago,
            asked_sounds: long_ago,
            _subscriptions: subscriptions,
        };
        app.apply_theme(window);
        let first_run = !launch.ephemeral
            && app.prefs.get("SetupGuideSeen").and_then(Value::as_bool) == Some(false);
        if let Some(step) = launch.guide.or(first_run.then_some(0)) {
            app.open_guide(step);
        }
        app
    }

    // ---- Looks ----

    pub fn palette(&self) -> Palette {
        let theme = self.theme();
        let tint = (theme.id == OWN).then_some(self.tint.strength);
        Palette::build(&theme, self.backdrop, tint)
    }

    /// The theme the window has now.
    pub fn theme(&self) -> Theme {
        self.theme_for(self.mode == ThemeMode::Light)
    }

    pub fn apply_theme(&mut self, window: &Window) {
        self.mode = match self.theme_choice.as_str() {
            "Light" => ThemeMode::Light,
            "System" => match window.appearance() {
                WindowAppearance::Light | WindowAppearance::VibrantLight => ThemeMode::Light,
                _ => ThemeMode::Dark,
            },
            _ => ThemeMode::Dark,
        };
        apply_window_backdrop(window, self.mode, self.backdrop);
    }

    /// The rows changed places: their switches show their new effect at once.
    pub fn settle_switches(&mut self, target: &ChainTarget) {
        let rows = format!("switch {target:?} ");
        self.glides.retain(|key, _| !key.starts_with(&rows));
    }

    /// Eases a named value toward `target`, frame by frame.
    pub fn glide(&mut self, key: &str, target: f32) -> f32 {
        let step = 1.0 - (-self.dt / 0.050).exp();
        let value = self.glides.entry(key.to_owned()).or_insert(target);
        if !motion::on() {
            *value = target;
        }
        *value += (target - *value) * step;
        if (target - *value).abs() < 0.003 {
            *value = target;
        } else {
            self.animating = true;
        }
        *value
    }

    pub fn say(&mut self, message: impl Into<String>) {
        self.toast = Some((message.into(), Instant::now()));
        self.undo = None;
        self.deleted_theme = None;
    }

    /// How far the newly selected effect's editor has come in: its opacity
    /// and distance from its place.
    pub fn editor_turn(&mut self) -> (f32, f32) {
        let t = motion::progress(self.editor_at, 0.22);
        self.animating |= t < 1.0;
        let ease = 1.0 - (1.0 - t).powi(4);
        (ease, (1.0 - ease) * 26.0 * self.editor_dir)
    }

    // ---- Navigation ----

    pub fn set_scale(&mut self, percent: u32) {
        self.menu = None;
        self.prefs.set("Scale", json!(percent));
    }

    pub fn scale_choice(&self) -> u32 {
        // The WinUI app wrote 0 for 100 %.
        (self.prefs.number("Scale").unwrap_or(0.0) as u32).clamp(100, 150)
    }

    fn turn_page(&mut self, forward: bool) {
        self.page_at = Instant::now();
        self.page_dir = if forward { 1.0 } else { -1.0 };
        self.menu = None;
        self.edit = None;
        self.capturing = None;
        self.device_page = None;
    }

    pub fn show_tab(&mut self, tab: MainTab) {
        if tab == MainTab::Community {
            if self.community_from.is_none() {
                return;
            }
            self.enter_community();
        }
        self.close_devices(true);
        if self.tab != tab || self.settings_open {
            self.turn_page(self.settings_open || tab as usize > self.tab as usize);
        }
        if tab != MainTab::Mic {
            self.close_voice();
        }
        self.detail_open = false;
        self.mixer_fx = None;
        self.tab = tab;
        self.settings_open = false;
        self.asked_channels -= Duration::from_secs(5);
    }

    pub fn show_settings(&mut self, tab: SettingsTab) {
        self.close_devices(true);
        if self.settings_tab != tab {
            // Each page starts at its top.
            self.scrolls.remove("settings");
        }
        self.turn_page(!self.settings_open || tab as usize > self.settings_tab as usize);
        self.settings_tab = tab;
        self.settings_open = true;
    }

    pub fn close_settings(&mut self) {
        if self.settings_open {
            self.turn_page(false);
            self.settings_open = false;
        }
    }

    pub fn open_detail(&mut self) {
        if (self.compact || self.tab == MainTab::Headphones) && !self.detail_open {
            self.turn_page(true);
            self.detail_open = true;
        }
    }

    pub fn open_channel_effects(&mut self, channel: &str) {
        self.turn_page(true);
        self.detail_open = false;
        self.mixer_fx = Some(channel.to_owned());
    }

    pub fn go_back(&mut self) {
        if self.voice_page.is_some()
            && self.tab == MainTab::Mic
            && !self.settings_open
            && !(self.compact && !self.detail_open)
        {
            self.close_voice();
            if self.compact {
                self.turn_page(false);
                self.detail_open = false;
            }
        } else if self.detail_open
            && (self.compact || self.tab == MainTab::Headphones)
            && !self.settings_open
        {
            self.turn_page(false);
            self.detail_open = false;
        } else if self.mixer_fx.is_some() {
            self.turn_page(false);
            self.mixer_fx = None;
        } else if self.community_shown() {
            self.community_back();
        } else {
            self.close_settings();
        }
    }

    pub fn toggle_search(&mut self, window: &mut Window) {
        self.menu = None;
        if let Some(old) = self.blurred.take() {
            let _ = window.drop_image(old);
        }
        self.search = match self.search {
            Some(_) => None,
            None => {
                take_keyboard(window);
                self.blurred = crate::backdrop::blurred(window);
                Some(Search::new())
            }
        };
    }

    fn close_overlay(&mut self) {
        // A held row springs back to where it was.
        if matches!(self.drag, Some(Drag::Row(_) | Drag::Strip(_))) {
            self.drag = None;
            return;
        }
        if let Some(Drag::Module(drag)) = &mut self.drag {
            drag.cancelled = true;
            return;
        }
        if self.menu.is_none() && self.search.is_none() && self.device_page.is_some() {
            return self.close_devices(false);
        }
        if self.menu.is_none() && self.theme_store.is_some() {
            return self.close_theme_store();
        }
        if self.menu.is_none() && self.autoeq_picker.is_some() {
            return self.close_autoeq_picker();
        }
        if self.menu.is_none() && self.link_page.is_some() {
            return self.close_link_page();
        }
        if self.menu.is_none() && self.agent_page.take().is_some() {
            return;
        }
        if self
            .edit
            .as_ref()
            .is_some_and(|edit| edit.target == EditTarget::PluginSearch)
        {
            self.edit = None;
            self.library.query.clear();
            return;
        }
        if self.capturing.take().is_some()
            || self.edit.take().is_some()
            || self.menu.take().is_some()
            || self.search.take().is_some()
        {
            return;
        }
        if self.guide.is_some() {
            return self.close_guide();
        }
        if self.theme_editor.is_some() {
            return self.close_theme_editor();
        }
        if self.selected_clip.take().is_some() {
            return;
        }
        self.go_back();
    }

    // ---- Chains ----

    /// Whose effects the page on screen edits.
    pub fn target(&self) -> ChainTarget {
        match (self.tab, &self.mixer_fx) {
            (MainTab::Headphones, _) => ChainTarget::Headphones,
            (MainTab::Mixer, Some(id)) => ChainTarget::Channel(id.clone()),
            _ => ChainTarget::Mic,
        }
    }

    pub fn channel(&self, id: &str) -> Option<&ChannelInfo> {
        self.channels.channels.iter().find(|c| c.id == id)
    }

    pub fn chain(&self, target: &ChainTarget) -> &ChainConfig {
        match target {
            ChainTarget::Headphones => &self.hp_chain,
            ChainTarget::Channel(id) => self.channel(id).map_or(&self.mic_chain, |c| &c.chain),
            ChainTarget::Mic => &self.mic_chain,
        }
    }

    pub fn chain_mut(&mut self, target: &ChainTarget) -> &mut ChainConfig {
        match target {
            ChainTarget::Headphones => &mut self.hp_chain,
            ChainTarget::Channel(id) => {
                match self.channels.channels.iter_mut().find(|c| c.id == *id) {
                    Some(channel) => &mut channel.chain,
                    None => &mut self.mic_chain,
                }
            }
            ChainTarget::Mic => &mut self.mic_chain,
        }
    }

    pub fn chain_changed(&mut self, target: &ChainTarget) {
        if !self.changed_chains.contains(target) {
            self.changed_chains.push(target.clone());
        }
        self.last_edit = Instant::now();
    }

    pub fn selected(&self, target: &ChainTarget) -> usize {
        let last = self.chain(target).effects.len().saturating_sub(1);
        self.selected.get(target).copied().unwrap_or(0).min(last)
    }

    /// The same effect stays selected under a new index.
    pub fn keep_selected(&mut self, target: &ChainTarget, index: usize) {
        self.selected.insert(target.clone(), index);
    }

    pub fn select(&mut self, target: &ChainTarget, index: usize) {
        let before = self.selected.get(target).copied().unwrap_or(0);
        if *target == ChainTarget::Mic {
            self.close_voice();
        }
        self.editor_at = Instant::now();
        self.editor_dir =
            (index as f32 - before as f32).signum() * f32::from(u8::from(index != before));
        self.selected.insert(target.clone(), index);
        self.selected_band = 0;
        self.eq.group.clear();
        self.edit = None;
    }

    pub fn update_effect(
        &mut self,
        target: &ChainTarget,
        index: usize,
        change: impl FnOnce(&mut EffectConfig),
    ) {
        if let Some(effect) = self.chain_mut(target).effects.get_mut(index) {
            change(effect);
            self.chain_changed(target);
        }
    }

    /// Moves an effect so that it ends up at `to`.
    pub fn move_effect(&mut self, target: &ChainTarget, from: usize, to: usize) {
        let effects = &mut self.chain_mut(target).effects;
        if from >= effects.len() || from == to {
            return;
        }
        let effect = effects.remove(from);
        let to = to.min(effects.len());
        effects.insert(to, effect);
        self.rows.entry(target.clone()).or_default().moved(from, to);
        self.settle_switches(target);
        let selected = self.selected(target);
        self.keep_selected(target, index_after_move(selected, from, to));
        self.chain_changed(target);
    }

    /// The headphone EQ the quick sliders change: the first whose bands start with theirs.
    pub fn quick_eq_index(&self) -> Option<usize> {
        self.hp_chain.effects.iter().position(|effect| {
            effect.kind == EffectKind::Equalizer
                && effect.bands.as_ref().is_some_and(|bands| {
                    bands.len() >= QUICK_EQ.len()
                        && (0..QUICK_EQ.len()).all(|i| {
                            let flat = quick_eq_band(i);
                            bands[i].shape == flat.shape
                                && bands[i].frequency_hz == flat.frequency_hz
                        })
                })
        })
    }

    /// The headphone EQ the Advanced view edits: an imported correction, else
    /// the first that is not the quick one, which adds to it.
    pub fn advanced_eq_index(&self) -> Option<usize> {
        let quick = self.quick_eq_index();
        let equalizers = || {
            let effects = self.hp_chain.effects.iter().enumerate();
            effects.filter(|(index, e)| e.kind == EffectKind::Equalizer && Some(*index) != quick)
        };
        equalizers()
            .find(|(_, e)| e.label.is_some())
            .or_else(|| equalizers().next())
            .map(|(index, _)| index)
    }

    pub fn ensure_quick_eq(&mut self) -> usize {
        self.quick_eq_index().unwrap_or_else(|| {
            self.hp_chain.effects.push(EffectConfig {
                kind: EffectKind::Equalizer,
                frequency_hz: 1000.0,
                bands: Some((0..QUICK_EQ.len()).map(quick_eq_band).collect()),
                ..Default::default()
            });
            self.hp_chain.effects.len() - 1
        })
    }

    // ---- Engine ----

    pub fn is_running(&self) -> bool {
        self.audio.status == "running" || self.meters.running
    }

    pub fn configure(&mut self, patch: Value) {
        self.engine.send_fire_and_forget("audio.configure", patch);
    }

    /// Sends a change soon; a newer one to the same thing replaces it.
    pub fn queue(&mut self, method: &'static str, key: &str, params: Value) {
        self.last_edit = Instant::now();
        match self
            .queued
            .iter_mut()
            .find(|(m, k, _)| *m == method && k == key)
        {
            Some(entry) => entry.2 = params,
            None => self.queued.push((method, key.to_owned(), params)),
        }
    }

    /// Sends what is changed without waiting for the next round, so that what
    /// is asked next finds it.
    pub fn flush_now(&mut self) {
        self.last_flush -= Duration::from_secs(1);
        self.flush();
    }

    fn flush(&mut self) {
        if self.last_flush.elapsed() < Duration::from_millis(30) {
            return;
        }
        for target in std::mem::take(&mut self.changed_chains) {
            let chain = json!(self.chain(&target));
            let (method, params) = match &target {
                ChainTarget::Mic => ("chain.set", chain),
                ChainTarget::Headphones => ("headphones.setChain", chain),
                ChainTarget::Channel(id) => ("channels.set", json!({ "id": id, "chain": chain })),
            };
            self.engine.send_fire_and_forget(method, params);
            self.last_flush = Instant::now();
            self.resync = true;
        }
        for (method, _, params) in std::mem::take(&mut self.queued) {
            self.engine.send_fire_and_forget(method, params);
            self.last_flush = Instant::now();
            self.resync = true;
        }
    }

    /// Takes the state the engine answers when other effects were loaded.
    pub fn take_loaded(&mut self, value: Value) {
        if let Ok(state) = serde_json::from_value(value) {
            self.last_edit -= EDIT_SETTLE;
            self.take_state(state);
            self.plugin_host.forget();
            self.select(&ChainTarget::Mic, 0);
        }
    }

    fn take_state(&mut self, mut state: EngineAudioState) {
        if self.last_edit.elapsed() < EDIT_SETTLE {
            // The engine answers an older change than the one on screen.
            state.settings.gain_db = self.audio.settings.gain_db;
            state.settings.headphones.gain_db = self.audio.settings.headphones.gain_db;
            self.resync = true;
        } else {
            self.mic_chain = std::mem::take(&mut state.settings.chain);
            self.hp_chain = std::mem::take(&mut state.settings.headphones.chain);
        }
        self.audio = state;
    }

    /// Takes an answer, and tells whether there is something new to draw.
    fn take_reply(&mut self, tag: &str, result: Result<Value, String>) -> bool {
        let value = match result {
            Ok(value) => value,
            Err(error) => {
                if tag == "apps.shared" {
                    self.raising.clear();
                }
                // Questions asked over and over stay quiet; the link says enough.
                if tag == "hotkeys" {
                    // An engine from before it took them over.
                    self.hotkeys.refused.clear();
                } else if !matches!(
                    tag,
                    "channels"
                        | "levels"
                        | "apps"
                        | "sounds"
                        | "cables"
                        | "routing"
                        | "eq"
                        | "tune"
                        | "delay"
                        | "voice.state"
                ) {
                    self.say(error);
                }
                return true;
            }
        };
        match tag {
            "channels" | "channels.changed" => {
                if (tag == "channels.changed" || self.last_edit.elapsed() > EDIT_SETTLE)
                    && let Ok(list) = serde_json::from_value(value)
                {
                    self.channels = list;
                    self.settle_raised();
                }
            }
            "delay" => self.delay = serde_json::from_value(value).ok(),
            "eq" => {
                return serde_json::from_value(value).is_ok_and(|reading| self.take_eq(&reading));
            }
            "tune" => {
                return serde_json::from_value(value).is_ok_and(|reading| self.take_tune(&reading));
            }
            "levels" => {
                for (id, peak) in value["levels"].as_object().into_iter().flatten() {
                    self.strip_meters.entry(id.clone()).or_default().0 =
                        peak.as_f64().unwrap_or(0.0) as f32;
                }
                self.hear_apps();
            }
            "apps" | "apps.shared" => {
                if let Ok(output) = serde_json::from_value(value["output"].clone()) {
                    self.app_output = output;
                }
                let shared = tag == "apps.shared";
                if (shared || self.last_edit.elapsed() > EDIT_SETTLE)
                    && let Ok(apps) = serde_json::from_value(value["apps"].clone())
                {
                    self.apps = apps;
                    self.hear_apps();
                }
                if shared {
                    // Its channel, which may be new.
                    self.engine
                        .request("channels.changed", "channels.list", json!({}));
                }
            }
            "sounds" | "sound.played" => {
                if let Ok(state) = serde_json::from_value::<SoundboardState>(value) {
                    if state.running
                        && let Some(clip) = self.pending_preview.take()
                    {
                        self.play_region(&clip);
                    }
                    let before = std::mem::replace(&mut self.playing, state.playing);
                    for sound in &mut self.playing {
                        sound.reported = sound.progress;
                        // Small differences are evened out in `step`; a restart jumps.
                        if let Some(old) = before.iter().find(|old| old.id == sound.id)
                            && (old.progress - sound.progress).abs() < 0.12
                        {
                            sound.progress = old.progress;
                        }
                    }
                }
            }
            "presets" => {
                if let Ok(names) = serde_json::from_value(value["names"].clone()) {
                    self.presets = names;
                }
            }
            "hotkeys" => {
                self.hotkeys.refused =
                    serde_json::from_value(value["refused"].clone()).unwrap_or_default();
            }
            "soundCheck" => {
                if let Ok(check) = serde_json::from_value(value) {
                    self.sound_check = check;
                }
            }
            "voice" | "voice.state" => self.take_voice(value),
            "levelCheck" => {
                if let Ok(reading) = serde_json::from_value(value) {
                    self.level_check = reading;
                }
            }
            "cables" => {
                self.cable_states =
                    serde_json::from_value(value["cables"].clone()).unwrap_or_default();
            }
            "routing" | "routing.fixed" => {
                if let Ok(state) = serde_json::from_value(value) {
                    self.check_routing(&state);
                }
            }
            "cable.prepared" => {
                self.engine.request("cables", "cables.list", json!({}));
            }
            "preset.load" => {
                let left_out: Vec<String> =
                    serde_json::from_value(value["leftOut"].clone()).unwrap_or_default();
                if !left_out.is_empty() {
                    self.say(format!(
                        "Loaded without {}: not in your plugins. Scan for plugins, then pick the preset again.",
                        left_out.join(", ")
                    ));
                }
                if let Ok(state) = serde_json::from_value(value) {
                    self.last_edit -= EDIT_SETTLE;
                    self.take_state(state);
                    self.plugin_host.forget();
                }
            }
            "state" => {
                if let Ok(state) = serde_json::from_value(value) {
                    self.take_state(state);
                }
            }
            _ => {}
        }
        true
    }

    /// Runs many times a second, also while nothing is drawn.
    fn poll(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        for event in self.engine.drain_events() {
            changed |= !matches!(event, EngineEvent::Reply { .. });
            match event {
                EngineEvent::Connected {
                    info,
                    devices,
                    state,
                } => {
                    self.link = format!("Engine {}", info.version);
                    self.engine_info = Some(info);
                    self.devices = devices;
                    self.last_edit -= EDIT_SETTLE;
                    self.take_state(state);
                    self.plugin_host.forget();
                    self.listening = None;
                    self.raising.clear();
                    self.hotkeys.forget();
                    self.engine.request("presets", "presets.list", json!({}));
                    let volume = json!({ "volume": self.board.volume });
                    self.engine.send_fire_and_forget("sounds.volume", volume);
                    self.engine.request("cables", "cables.list", json!({}));
                    self.take_new_cable();
                    self.look_for_new_inputs();
                }
                EngineEvent::Disconnected(reason) => {
                    self.link = reason;
                    self.engine_info = None;
                    self.audio.status = String::new();
                    self.playing.clear();
                    self.plugin_host.forget();
                }
                EngineEvent::AudioState(state) => self.take_state(state),
                EngineEvent::DevicesChanged(devices) => {
                    self.devices = devices;
                    self.engine.request("cables", "cables.list", json!({}));
                    self.take_new_cable();
                    self.look_for_new_inputs();
                }
                EngineEvent::PluginEditorSize { id, width, height } => {
                    self.plugin_host.resized(&id, width, height);
                }
                EngineEvent::Hotkey(action, error) => self.hotkey_used(action, error),
                EngineEvent::Reply { tag, result } => {
                    // These come many times a second, and are drawn with the
                    // levels while those move.
                    let steady = self.live && matches!(tag, "eq" | "tune" | "levels" | "sounds");
                    changed |= self.take_reply(tag, result) && !steady;
                }
                EngineEvent::Error(error) => self.say(error),
            }
        }
        {
            let mut scan = self.scan.lock().unwrap();
            changed |= scan.running;
            if std::mem::take(&mut scan.finished) {
                self.library.rescanned();
                changed = true;
            }
        }
        changed |= self.answer_requests(cx);
        changed |= self.updater.poll();
        changed |= self.poll_cables();
        if self
            .toast
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(6))
        {
            self.toast = None;
            self.undo = None;
            self.deleted_theme = None;
            changed = true;
        }
        if self.engine.is_connected() {
            self.flush();
            self.ask();
        }
        if self.save_board && self.drag.is_none() {
            self.save_board = false;
            self.board.save();
        }
        if self.save_theme && self.drag.is_none() {
            self.save_theme = false;
            if let Some(editor) = &self.theme_editor {
                self.themes.save(&editor.id);
            }
        }
        changed |= self.poll_store(cx);
        changed |= self.poll_community(cx);
        self.follow_popup(cx);
        self.meters = self.engine.read_meters();
        // The frames follow each other by themselves once they began.
        let moves = self.meters.running || self.hears_headphones();
        let stuck = self.last_frame.elapsed() > Duration::from_millis(250);
        if changed || self.capturing.is_some() || moves && (!self.live || stuck) {
            cx.notify();
        }
    }

    fn hears_headphones(&self) -> bool {
        self.audio.settings.headphones.enabled
            && (self.tab == MainTab::Headphones && !self.settings_open
                || self.module_shown(Module::Key) && self.key_source() == EVERYTHING)
    }

    /// What the key in the footer is of: a strip's ID, or [`EVERYTHING`].
    /// Unless one was chosen, it is an app that plays.
    pub fn key_source(&self) -> &str {
        let chosen = self.prefs.text("MixerKey").unwrap_or_default();
        let everything = self.audio.settings.headphones.enabled;
        let open = |id: &str| self.open_channels().any(|c| c.id == id);
        if chosen == "mic" || chosen == EVERYTHING && everything || open(chosen) {
            return chosen;
        }
        let is_app = |c: &&ChannelInfo| !matches!(c.id.as_str(), "soundboard" | "input2");
        let heard = |c: &&ChannelInfo| self.apps_in(&c.id).any(|app| self.is_heard(app));
        let mut apps = self.open_channels().filter(is_app);
        // It stays with the last one through a pause.
        if let Some(playing) = apps.find(heard) {
            &playing.id
        } else if open(&self.key_heard) {
            &self.key_heard
        } else if everything {
            EVERYTHING
        } else {
            let first = self.open_channels().find(is_app);
            first.map_or("mic", |c| c.id.as_str())
        }
    }

    /// What the footer calls the key's source, and its icon.
    pub fn key_source_name(&self) -> (String, &'static str) {
        match self.key_source() {
            "mic" => ("Mic".into(), "icons/mic.svg"),
            EVERYTHING => ("Everything".into(), "icons/headphones.svg"),
            id => (
                self.channel(id).map(|c| c.name.clone()).unwrap_or_default(),
                crate::mixer::strip_icon(id),
            ),
        }
    }

    fn follow_key(&mut self, now: Instant) {
        // Tune asks for the key too.
        let shown = self.module_shown(Module::Key) || self.tune.is_shown();
        let source = shown.then(|| self.key_source().to_owned());
        let wanted = source.clone().filter(|id| id != "mic" && id != EVERYTHING);
        if self.listening != wanted && self.engine.is_connected() {
            self.engine
                .send_fire_and_forget("channels.listen", json!({ "id": wanted }));
            self.listening = wanted;
        }
        if let Some(source) = &source
            && *source != self.key_heard
        {
            self.key_heard = source.clone();
            self.key_detector.clear();
        }
        let frame = match source.as_deref() {
            None => None,
            Some("mic") => self.analysis.clone(),
            Some(EVERYTHING) => self.engine.read_headphone_analysis(),
            Some(_) => self.engine.read_mixer_analysis(),
        };
        match frame {
            Some(frame) if frame.sequence != self.key_sequence => {
                self.key_sequence = frame.sequence;
                self.key_detector.observe(&frame.input, now);
            }
            None => self.key_detector.rest(now),
            _ => {}
        }
    }

    /// Asks for what the engine does not announce, as often as the page needs it.
    fn ask(&mut self) {
        self.hand_over_hotkeys();
        if self.resync && self.last_edit.elapsed() > EDIT_SETTLE {
            self.resync = false;
            self.engine.request("state", "audio.getState", json!({}));
        }
        let due = |at: &mut Instant, every: u64| {
            let due = at.elapsed() > Duration::from_millis(every);
            if due {
                *at = Instant::now();
            }
            due
        };
        let mixer = self.tab == MainTab::Mixer && !self.settings_open;
        // Often at first, so what plays shows at once.
        self.mixer_since = mixer.then(|| self.mixer_since.unwrap_or_else(Instant::now));
        let every = match self.mixer_since {
            Some(since) if since.elapsed() < Duration::from_millis(1500) => 250,
            Some(_) => 1000,
            None => 6000,
        };
        if due(&mut self.asked_channels, every) {
            self.engine.request("channels", "channels.list", json!({}));
            let params = json!({ "listen": mixer });
            self.engine.request("apps", "apps.list", params);
        }
        self.ask_about_eq();
        self.ask_about_tune();
        self.ask_about_voice();
        // While nothing runs they only tell which apps are heard.
        let every = if self.meters.running { 40 } else { 250 };
        if mixer && due(&mut self.asked_levels, every) {
            self.engine.request("levels", "channels.levels", json!({}));
        }
        if (self.sound_check.is_active() || self.level_check.measuring)
            && due(&mut self.asked_checks, 60)
        {
            if self.sound_check.is_active() {
                self.engine
                    .request("soundCheck", "soundCheck.state", json!({}));
            }
            if self.level_check.measuring {
                self.engine.request("levelCheck", "level.check", json!({}));
            }
        }
        // Windows does not say when someone moves a cable's level.
        let watched = self.guide.is_some() || self.cable_problem().is_some();
        if due(&mut self.asked_cables, if watched { 3_000 } else { 60_000 }) {
            self.engine.request("cables", "cables.list", json!({}));
        }
        if self.warns_about_routing()
            && (self.is_running() || self.audio.settings.headphones.enabled)
            && due(&mut self.asked_routing, 3_000)
        {
            self.engine.request("routing", "routing.state", json!({}));
        }
        // At once when the pointer gets there, and only while it stays.
        let every = if self.delay.is_none() { 60 } else { 500 };
        let wanted = self.delay_hovered || self.tune.is_shown();
        if wanted && self.is_running() && due(&mut self.asked_delay, every) {
            self.engine.request("delay", "audio.delay", json!({}));
        }
        let board = self.tab == MainTab::Soundboard && !self.settings_open;
        if due(
            &mut self.asked_sounds,
            if board && self.meters.running {
                60
            } else {
                1000
            },
        ) {
            self.engine.request("sounds", "sounds.state", json!({}));
        }
    }

    pub fn toggle_audio(&mut self) {
        if self.is_running() {
            self.engine.stop_audio();
        } else {
            self.engine.start_audio();
        }
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.audio.settings.muted = muted;
        self.engine.set_muted(muted);
    }

    pub fn toggle_monitor(&mut self) {
        let on = !self.audio.settings.monitor_enabled;
        self.audio.settings.monitor_enabled = on;
        self.configure(json!({ "monitorEnabled": on }));
    }

    /// Hears the user through the interface's own driver, or through Windows.
    pub fn play_monitor_directly(&mut self, on: bool) {
        self.audio.settings.monitor_direct = on;
        self.configure(json!({ "monitorDirect": on }));
    }

    pub fn default_device(&self, flow: &str) -> Option<&AudioDeviceInfo> {
        self.devices.iter().find(|d| d.flow == flow && d.is_default)
    }

    pub fn device_name(&self, flow: &str, id: Option<&str>) -> String {
        match id {
            Some(id) => self
                .devices
                .iter()
                .find(|d| d.id.eq_ignore_ascii_case(id))
                .map_or_else(|| "Not connected".into(), |d| d.name.clone()),
            None => self
                .default_device(flow)
                .map_or_else(|| "Windows default".into(), |d| d.name.clone()),
        }
    }

    /// The cable yap plays into, which other apps hear as a microphone.
    pub fn cable_in_use(&self) -> Option<Cable> {
        let id = match &self.audio.settings.render_device_id {
            Some(id) => id.clone(),
            None => self.default_device("render")?.id.clone(),
        };
        cables::find(&self.devices)
            .into_iter()
            .find(|c| c.playback_id.eq_ignore_ascii_case(&id))
    }

    /// Sets a cable up, only where it needs it, and feeds it.
    pub fn use_cable(&mut self, playback_id: &str) {
        self.engine.request(
            "cable.prepared",
            "cables.prepare",
            json!({ "playbackId": playback_id }),
        );
        self.route_to_cable(playback_id);
    }

    /// Feeds a cable, and keeps the output used until now for listening.
    pub fn route_to_cable(&mut self, playback_id: &str) {
        let cables = cables::find(&self.devices);
        let is_cable = |id: &str| {
            cables
                .iter()
                .any(|c| c.playback_id.eq_ignore_ascii_case(id))
        };
        let before = self.audio.settings.render_device_id.clone();
        let mut patch = json!({ "renderDeviceId": playback_id, "muted": false });
        if self.cable_in_use().is_none() {
            self.prefs.set(
                "OutputBeforeCable",
                json!(before.clone().unwrap_or_default()),
            );
            if self
                .audio
                .settings
                .monitor_device_id
                .as_deref()
                .is_none_or(is_cable)
            {
                patch["monitorDeviceId"] = json!(before);
            }
        }
        self.configure(patch);
        self.engine.start_audio();
    }

    pub fn stop_cable(&mut self) {
        let before = self
            .prefs
            .text("OutputBeforeCable")
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        let known = before.filter(|id| self.devices.iter().any(|d| d.id.eq_ignore_ascii_case(id)));
        self.configure(json!({ "renderDeviceId": known }));
    }

    // ---- Pointer and keyboard ----

    fn drag_to(&mut self, position: Point<Pixels>, keys: Modifiers) {
        let Some(mut drag) = self.drag.take() else {
            return;
        };
        let fine = keys.shift;
        if let Drag::Eq(drag) = drag {
            return self.drag_eq(drag, position, keys);
        }
        match &mut drag {
            Drag::Knob {
                id, y, norm, moved, ..
            } => {
                let delta = *y - dp(position.y);
                if *moved || delta.abs() > 2.0 {
                    *moved = true;
                    *y = dp(position.y);
                    *norm = (*norm + delta / if fine { 1400.0 } else { 220.0 }).clamp(0.0, 1.0);
                    let value = self.spec(id).value(*norm);
                    self.set_value(id, value);
                }
            }
            Drag::Slider {
                id,
                anchor,
                vertical,
            } => {
                self.slide_to(id, anchor, *vertical, position);
            }
            Drag::Trim { clip, end } => {
                if let Some(at) = self.wave_share(position) {
                    self.trim(clip, *end, at);
                }
            }
            Drag::Screen(drag) => self.drag_screen(drag, position, fine),
            // Taken above.
            Drag::Eq(_) => {}
            Drag::Row(drag) => Self::drag_row(drag, position),
            Drag::Strip(drag) => drag.follow(position),
            Drag::Module(drag) => drag.follow(position),
            Drag::Color(part) => self.drag_color(*part, position),
            Drag::Wheel(drag) => self.drag_wheel(drag, position),
        }
        self.drag = Some(drag);
    }

    /// Sets a slider or fader from where the pointer is on it.
    pub fn slide_to(
        &mut self,
        id: &ValueId,
        anchor: &str,
        vertical: bool,
        position: Point<Pixels>,
    ) {
        let Some(bounds) = self.anchors.borrow().get(anchor).copied() else {
            return;
        };
        let norm = if vertical {
            let run = dp(bounds.size.height) - 2.0 * SLIDER_INSET;
            (dp(bounds.bottom() - position.y) - SLIDER_INSET) / run.max(1.0)
        } else {
            let run = dp(bounds.size.width) - 2.0 * SLIDER_INSET;
            (dp(position.x - bounds.origin.x) - SLIDER_INSET) / run.max(1.0)
        };
        let value = self.spec(id).value(norm);
        self.set_value(id, value);
    }

    fn end_drag(&mut self) {
        match self.drag.take() {
            // A click in the middle of a large knob types its value.
            Some(Drag::Knob {
                id,
                moved: false,
                center: true,
                ..
            }) => self.edit_value(id),
            Some(Drag::Row(drag)) => self.drop_row(drag),
            Some(Drag::Strip(drag)) => self.drop_strip(drag),
            Some(Drag::Module(drag)) => self.drop_module(&drag),
            Some(Drag::Wheel(drag)) => self.drop_wheel(&drag),
            _ => {}
        }
    }

    pub fn edit_value(&mut self, id: ValueId) {
        let text = self.spec(&id).format(self.value(&id));
        self.edit = Some(Edit {
            target: EditTarget::Value(id),
            text,
            selected: true,
        });
    }

    fn finish_edit(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.edit.take() else {
            return;
        };
        let name = edit.text.trim().to_owned();
        match edit.target {
            EditTarget::Value(id) => {
                if let Some(value) = self.spec(&id).parse(&name) {
                    self.set_value(&id, value);
                }
            }
            EditTarget::PluginSearch => self.library.query = name,
            EditTarget::StoreSearch => {
                if let Some(store) = &mut self.theme_store {
                    store.typed(&name);
                }
            }
            EditTarget::AutoEqSearch => {
                if let Some(picker) = &mut self.autoeq_picker {
                    picker.typed(&name);
                }
            }
            EditTarget::LinkAddress => {
                if let Some(page) = &mut self.link_page {
                    page.typed(&name);
                }
            }
            EditTarget::LinkStart => {
                if let Some(page) = &mut self.link_page {
                    page.from = name;
                }
            }
            EditTarget::Community(field) => self.community_typed(field, &edit.text),
            _ if name.is_empty() => {}
            EditTarget::PresetName => self.save_preset(&name, cx),
            EditTarget::PresetRename(from) => self.rename_preset(&from, &name, cx),
            EditTarget::ThemeName(id) => self.rename_theme(&id, &name),
            EditTarget::ThemeColor => self.type_color(&name),
            EditTarget::ClipName(id) => {
                if let Some(clip) = self.board.clip_mut(&id) {
                    clip.name = name;
                    self.board.save();
                }
            }
            EditTarget::ChannelName(id) => {
                self.engine.request(
                    "channels.changed",
                    "channels.set",
                    json!({ "id": id, "name": name }),
                );
            }
            EditTarget::MixName(None) => {
                self.add_mix(&name, cx);
            }
            EditTarget::MixName(Some(id)) => {
                let patch = json!({ "id": id, "name": name });
                self.engine.request("channels.changed", "mixes.set", patch);
            }
        }
    }

    /// Applies a key to a line of text. Returns whether it was used.
    fn type_into(
        line: &mut String,
        selected: &mut bool,
        event: &KeyDownEvent,
        cx: &Context<Self>,
    ) -> bool {
        let stroke = &event.keystroke;
        let command = stroke.modifiers.control && !stroke.modifiers.alt;
        let typed = match stroke.key.as_str() {
            "backspace" => {
                if std::mem::take(selected) || command {
                    line.clear();
                } else {
                    line.pop();
                }
                return true;
            }
            "a" if command => {
                *selected = true;
                return true;
            }
            "v" if command => cx.read_from_clipboard().and_then(|item| item.text()),
            _ if command => return false,
            _ => stroke.key_char.clone(),
        };
        let Some(typed) = typed.map(|t| t.chars().filter(|c| !c.is_control()).collect::<String>())
        else {
            return false;
        };
        if typed.is_empty() {
            return false;
        }
        if std::mem::take(selected) {
            line.clear();
        }
        line.push_str(&typed);
        true
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let key = event.keystroke.key.as_str();
        if let Some(action) = self.capturing.clone() {
            match hotkeys::from_keystroke(&event.keystroke) {
                Ok(Some(keys)) => self.capture(&action, keys),
                Ok(None) => {}
                Err(problem) => self.say(problem),
            }
            return;
        }
        let modifiers = event.keystroke.modifiers;
        if self.on_community_key(key, modifiers.shift, modifiers.control, window, cx) {
            return;
        }
        if let Some(edit) = &mut self.edit {
            if edit.target == EditTarget::AutoEqSearch {
                if matches!(key, "up" | "down") {
                    self.autoeq_step(key == "down");
                    return;
                }
                if key == "enter" {
                    self.autoeq_pick_selected(cx);
                    return;
                }
            }
            if key == "enter" {
                let link = matches!(edit.target, EditTarget::LinkAddress | EditTarget::LinkStart);
                self.finish_edit(cx);
                if link {
                    self.fetch_link(cx);
                }
            } else if Self::type_into(&mut edit.text, &mut edit.selected, event, cx) {
                match edit.target {
                    EditTarget::PluginSearch => self.library.show_top(),
                    EditTarget::StoreSearch => {
                        if let Some(store) = &mut self.theme_store {
                            store.typed(edit.text.trim());
                        }
                    }
                    EditTarget::AutoEqSearch => {
                        if let Some(picker) = &mut self.autoeq_picker {
                            picker.typed(edit.text.trim());
                        }
                    }
                    EditTarget::LinkAddress => {
                        if let Some(page) = &mut self.link_page {
                            page.typed(edit.text.trim());
                        }
                    }
                    EditTarget::Community(field) => {
                        let typed = edit.text.clone();
                        self.community_typed(field, &typed);
                    }
                    _ => {}
                }
            }
            return;
        }
        if self.search.is_some() || self.menu.is_some() {
            self.on_menu_key(key, event, window, cx);
            return;
        }
        if self.guide.is_none() && !modifiers.control && self.device_page.is_some() {
            self.on_device_key(key);
            return;
        }
        if self.guide.is_some() {
            if key == "enter" {
                self.guide_next();
            }
            return;
        }
        // On the plugins page, typing searches.
        if self.settings_open
            && self.settings_tab == SettingsTab::Plugins
            && !event.keystroke.modifiers.control
        {
            self.edit_library_search(window);
            let edit = self.edit.as_mut().expect("just set");
            if !Self::type_into(&mut edit.text, &mut edit.selected, event, cx) {
                self.edit = None;
            }
            return;
        }
        if event.keystroke.modifiers.control {
            if let Some(tab) = key
                .parse::<usize>()
                .ok()
                .and_then(|n| self.pages().get(n.wrapping_sub(1)).copied())
            {
                self.show_tab(tab);
            }
        } else if key == "delete" && !self.settings_open {
            let target = self.target();
            let index = self.selected(&target);
            if self
                .chain(&target)
                .effects
                .get(index)
                .is_some_and(|e| e.kind == EffectKind::Equalizer)
            {
                self.remove_band(&target, index, self.selected_band);
            }
        }
    }

    /// Types into a menu's or the search box's filter.
    pub fn type_filter(query: &mut String, event: &KeyDownEvent, cx: &Context<Self>) -> bool {
        Self::type_into(query, &mut false, event, cx)
    }

    // ---- Drawing ----

    /// Moves meters and other moving parts on by one frame.
    fn step(&mut self) {
        let now = Instant::now();
        self.dt = (now - self.last_frame).as_secs_f32().clamp(0.001, 0.1);
        self.last_frame = now;
        let dt = self.dt;
        self.animating = false;
        self.live = self.meters.running || self.hears_headphones();
        let live = |peak: f32| {
            if self.meters.running {
                peak_to_meter(peak)
            } else {
                0.0
            }
        };
        let (input, output) = (live(self.meters.input_peak), live(self.meters.output_peak));
        self.in_meter.advance(input, dt);
        self.out_meter.advance(output, dt);
        self.live |= !self.in_meter.is_resting() || !self.out_meter.is_resting();
        for (peak, meter) in self.strip_meters.values_mut() {
            meter.advance(
                if self.meters.running {
                    peak_to_meter(*peak)
                } else {
                    0.0
                },
                dt,
            );
        }
        for sound in &mut self.playing {
            let length = self
                .board
                .clip(&sound.id)
                .map_or(0.0, |clip| clip.length_ms() as f32);
            let moved = if length > 0.0 {
                dt * 1000.0 / length
            } else {
                0.0
            };
            sound.reported = (sound.reported + moved).min(1.0);
            sound.progress += moved;
            sound.progress += (sound.reported - sound.progress) * (1.0 - (-dt / 0.2).exp());
        }
        if self.meters.running {
            if let Some(frame) = self.engine.read_analysis() {
                self.analysis = Some(frame);
            }
        } else {
            self.analysis = None;
        }
        let traced = self.level_style() != LevelStyle::Bars && self.module_shown(Module::Levels);
        if traced || !self.in_trace.is_resting() || !self.out_trace.is_resting() {
            let frame = self.analysis.as_ref();
            self.in_trace
                .advance(input, frame.map(|f| f.input.as_slice()), dt);
            self.out_trace
                .advance(output, frame.map(|f| f.output.as_slice()), dt);
            self.live |= !self.in_trace.is_resting() || !self.out_trace.is_resting();
        }
        let headphones = self.tab == MainTab::Headphones;
        if headphones {
            self.hp_analysis = self.engine.read_headphone_analysis();
        }
        self.follow_key(now);
        let target = self.target();
        let index = self.selected(&target);
        let frame = if headphones {
            &self.hp_analysis
        } else {
            &self.analysis
        };
        // A mixer channel's chain is not measured stage by stage.
        let measured = frame
            .as_ref()
            .filter(|_| !matches!(target, ChainTarget::Channel(_)));
        let stage = |stages: &[f32], rest| stages.get(index).copied().unwrap_or(rest);
        let level = measured.map_or(SILENT, |f| stage(&f.stage_input_db, SILENT));
        let turned = measured.map_or(0.0, |f| -stage(&f.stage_reduction_db, 0.0));
        self.live |= self
            .screen
            .step(&target, index, [level, turned.max(0.0)], dt);
    }

    fn sync_plugin(&mut self, window: &Window) {
        let effect = self.mic_chain.effects.get(self.selected(&ChainTarget::Mic));
        let on_page = !self.settings_open
            && self.tab == MainTab::Mic
            && self.voice_page.is_none()
            && self.device_page.is_none()
            && (!self.compact || self.detail_open);
        let id = effect
            .filter(|e| on_page && e.kind == EffectKind::Plugin)
            .and_then(|e| e.plugin.as_ref())
            .map(|p| p.id.clone())
            .filter(|id| {
                let status = self.audio.plugins.iter().find(|p| p.id == *id);
                status.is_some_and(|s| s.loaded) && self.audio.plugins_suspended.is_none()
            });
        let slot = self.anchors.borrow().get("plugin").copied();
        // The editor is a window over ours: it must make way for anything on top of it.
        let covered = self.search.is_some()
            || self.compact && (self.new_inputs.is_asking() || self.is_warning())
            || self.guide.is_some()
            || self.theme_store.is_some()
            || self.autoeq_picker.is_some()
            || self.link_page.is_some()
            || self.agent_page.is_some()
            || self.theme_editor.is_some()
            || self
                .menu
                .as_ref()
                .is_some_and(|menu| match (menu.bounds.get(), slot) {
                    (Some(menu), Some(slot)) => menu.intersects(&slot),
                    _ => true,
                });
        let pid = self.engine_info.as_ref().map(|i| i.pid);
        self.plugin_host
            .sync(&self.engine, pid, window, id.as_deref(), slot, !covered);
        // Follows its place on the page, which is only known once drawn.
        self.animating |= id.is_some();
    }

    fn render_tabs(&mut self, cx: &mut Context<Self>, p: Palette) -> impl IntoElement + use<> {
        let settings = self.settings_open;
        let active = if settings {
            self.settings_tab as usize
        } else {
            let at = self.pages().iter().position(|tab| *tab == self.tab);
            at.unwrap_or(0)
        };
        let pages = self.pages();
        let names: Vec<&'static str> = if settings {
            SettingsTab::ALL.iter().map(|t| t.label()).collect()
        } else {
            pages.iter().map(|t| t.label()).collect()
        };
        let slot = 100.0;
        let position = self.glide(
            if settings { "settings-tab" } else { "main-tab" },
            active as f32,
        );
        // Windows moves the window where a drag area is under the pointer, even
        // beneath something else, so what can be clicked here blocks it.
        let mut row = div()
            .relative()
            .occlude()
            .flex()
            .items_center()
            .h(px(34.0))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let at = Bounds::new(event.position, size(px(0.0), px(0.0)));
                    this.anchors.borrow_mut().insert("tabs-menu".into(), at);
                    this.menu = None;
                    this.open_menu(MenuKind::Tabs, "tabs-menu", window);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(position * slot))
                    .w(px(slot))
                    .h(px(34.0))
                    .rounded(px(9.0))
                    .bg(p.accent),
            );
        for (index, name) in names.into_iter().enumerate() {
            let page = pages.get(index).copied().unwrap_or(MainTab::Mic);
            let on = index == active;
            let ink = if on { p.on_accent } else { p.text_secondary };
            row = row.child(
                div()
                    .id(name)
                    .relative()
                    .w(px(slot))
                    .h(px(34.0))
                    .rounded(px(9.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(13.5))
                    .text_color(ink)
                    .when(on, |el| el.font_weight(FontWeight::SEMIBOLD))
                    .when(!on, |el| el.hover(move |s| s.bg(p.quiet_hover_bg)))
                    .child(name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if settings {
                            this.show_settings(SettingsTab::ALL[index]);
                        } else {
                            this.show_tab(page);
                        }
                        cx.notify();
                    })),
            );
        }
        row
    }

    /// The page on screen and the way to every other one, for a window too
    /// narrow for the tabs.
    fn render_page_picker(
        &mut self,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let (name, glyph) = if self.settings_open {
            (self.settings_tab.label(), self.settings_tab.icon())
        } else {
            (self.tab.label(), self.tab.icon())
        };
        let open = self.menu.as_ref().is_some_and(|m| m.anchor == "pages");
        quiet("pages", p)
            .relative()
            .occlude()
            .min_w_0()
            .pl(px(5.0))
            .pr_2()
            .gap(px(6.0))
            .when(open, |el| el.bg(p.quiet_hover_bg))
            .child(self.track("pages"))
            .child(icon(glyph, px(16.0), p.accent))
            .child(
                text(name, 14.0, p.text_primary)
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(icon("icons/chevron-down.svg", px(11.0), p.text_secondary))
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_menu(MenuKind::Pages, "pages", window);
                cx.notify();
            }))
    }

    fn render_title_bar(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> impl IntoElement + use<> {
        let width = dp(window.viewport_size().width);
        let running = self.is_running();
        let (tile, ink) = if running {
            (p.accent, p.on_accent)
        } else {
            (p.text_primary, p.window_bg.alpha(1.0))
        };
        let update = self.render_update_button(cx, p);
        let updating = update.is_some();
        let choosing = self.device_page.is_some();
        let community = self.community_shown() && !choosing;
        let back = self.settings_open || community || choosing;
        let room = if self.settings_open {
            SETTINGS_ROOM
        } else {
            TABS_ROOM
        };
        let TitleStart {
            tabs_fit,
            inset,
            logo,
        } = TitleStart::new(width, room, back, updating);
        let show_logo = logo || community;
        let show_brand = tabs_fit || updating || community;
        let logo_open = self.menu.as_ref().is_some_and(|m| m.anchor == "logo");
        let left = div()
            .relative()
            .occlude()
            .flex()
            .map(|el| {
                if community {
                    el.min_w_0().flex_shrink(1.0)
                } else {
                    el.flex_none()
                }
            })
            .items_center()
            .gap_1()
            .pl(px(inset))
            .when(back, |el| {
                el.child(
                    quiet("back", p)
                        .relative()
                        .w(px(BACK_WIDTH))
                        .flex_none()
                        .child(icon("icons/back.svg", px(15.0), p.text_primary))
                        .children(self.community_leave_mark(p))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.device_page.is_some() {
                                this.close_devices(true);
                            } else if this.settings_open {
                                this.close_settings();
                            } else {
                                this.go_back();
                            }
                            cx.notify();
                        })),
                )
            })
            .children(update)
            .when(show_logo, |el| {
                el.child(
                    quiet("logo", p)
                        .relative()
                        .min_w_0()
                        // The page's name stands right beside it where there are no tabs.
                        .px(px(if tabs_fit {
                            8.0
                        } else if community {
                            6.0
                        } else {
                            LOGO_PAD
                        }))
                        .gap_2()
                        .when(logo_open, |el| el.bg(p.quiet_hover_bg))
                        .child(self.track("logo"))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                // The menu opens where the pointer is.
                                let at = Bounds::new(event.position, size(px(0.0), px(0.0)));
                                this.anchors.borrow_mut().insert("logo-menu".into(), at);
                                this.menu = None;
                                this.open_menu(MenuKind::Logo, "logo-menu", window);
                                cx.notify();
                            }),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_menu(MenuKind::Pages, "logo", window);
                            cx.notify();
                        }))
                        .when(!updating, |el| {
                            el.child(
                                div()
                                    .size(px(LOGO_SIZE))
                                    .flex_none()
                                    .rounded(px(6.0))
                                    .bg(tile)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("icons/yap-mark.svg", px(20.0), ink)),
                            )
                        })
                        // With the logo giving its place to an update, the name stays clickable.
                        .when(show_brand, |el| {
                            el.child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        text("yap", 16.5, p.text_primary)
                                            .flex_none()
                                            .font_weight(FontWeight::SEMIBOLD),
                                    )
                                    .when(community, |el| {
                                        el.child(
                                            text("community", 16.5, p.accent)
                                                .min_w_0()
                                                .truncate()
                                                .font_weight(FontWeight::SEMIBOLD),
                                        )
                                    }),
                            )
                        }),
                )
            });
        let settings_open = self.settings_open;
        let tools = div()
            .relative()
            .occlude()
            .flex()
            .flex_none()
            .items_center()
            .child(
                quiet("search", p)
                    .w(px(34.0))
                    .child(icon("icons/search.svg", px(15.0), p.text_secondary))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_search(window);
                        cx.notify();
                    })),
            )
            // The page menu has Settings in it.
            .when(tabs_fit && !settings_open, |el| {
                el.child(
                    quiet("settings", p)
                        .w(px(34.0))
                        .child(icon("icons/gear.svg", px(16.0), p.text_secondary))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_settings(this.settings_tab);
                            cx.notify();
                        })),
                )
            });

        let caption = |id: &'static str, area, glyph, hover: Hsla| {
            div()
                .id(id)
                .w(px(if width < 460.0 { 34.0 } else { 46.0 }))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .hover(move |s| s.bg(hover))
                .window_control_area(area)
                .child(icon(glyph, px(11.0), p.text_primary))
        };
        let size_glyph = if window.is_maximized() {
            "icons/win-restore.svg"
        } else {
            "icons/win-max.svg"
        };
        let tabs = (tabs_fit && !community && !choosing).then(|| {
            // In the middle of the window, or as near to it as the buttons at the right allow.
            let (all, buttons) = if settings_open {
                (100.0 * SettingsTab::ALL.len() as f32, 184.0)
            } else {
                (100.0 * self.pages().len() as f32, 218.0)
            };
            div()
                .absolute()
                .top_0()
                .left(px(((width - all) / 2.0).min(width - buttons - all)))
                .h_full()
                .flex()
                .items_center()
                .child(self.render_tabs(cx, p))
        });
        let menu = (!tabs_fit && !community && !choosing).then(|| self.render_page_picker(cx, p));
        div()
            .h(px(title_height()))
            .flex_none()
            .w_full()
            .flex()
            .items_center()
            .gap_1()
            .relative()
            .bg(p.title_bg)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(left)
            .child(
                // Leaves the rest of the bar to drag the window by.
                div().flex_1().min_w_0().flex().children(menu),
            )
            .children(tabs)
            .child(tools)
            .child(
                div()
                    .relative()
                    .occlude()
                    .h_full()
                    .flex()
                    .child(caption(
                        "min",
                        WindowControlArea::Min,
                        "icons/win-min.svg",
                        p.quiet_hover_bg,
                    ))
                    .child(caption(
                        "max",
                        WindowControlArea::Max,
                        size_glyph,
                        p.quiet_hover_bg,
                    ))
                    .child(caption(
                        "close",
                        WindowControlArea::Close,
                        "icons/win-close.svg",
                        rgb(0xC42B1C).into(),
                    )),
            )
    }

    /// In the logo's place while there is a newer yap: fills up as it
    /// downloads, then a click restarts into it.
    fn render_update_button(
        &mut self,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Option<impl IntoElement + use<>> {
        let (tip, done, glyph) = match self.updater.stage() {
            _ if self.updating => ("Updating…".to_owned(), 1.0, "icons/reset.svg"),
            Stage::Downloading(version) => {
                let done = self.updater.progress();
                (
                    format!("Downloading {version} · {:.0}%", done * 100.0),
                    done,
                    "icons/update.svg",
                )
            }
            Stage::Ready(version, _) => (
                format!("Restart to update to {version}"),
                1.0,
                "icons/reset.svg",
            ),
            Stage::Available(version) => (format!("Get yap {version}"), 1.0, "icons/update.svg"),
            _ => return None,
        };
        let ready = done >= 1.0 && !self.updating;
        let filled = self.glide("update", done);
        let ink = if ready { p.on_accent } else { p.text_primary };
        Some(
            div()
                .id("update")
                .relative()
                .size(px(28.0))
                .ml_2()
                .rounded(px(8.0))
                .bg(linear_gradient(
                    0.0,
                    linear_color_stop(p.monitor.opacity(if ready { 1.0 } else { 0.5 }), filled),
                    linear_color_stop(
                        p.monitor.opacity(if ready { 1.0 } else { 0.2 }),
                        filled + 0.001,
                    ),
                ))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .child(icon(glyph, px(16.0), ink))
                .tooltip(move |_, cx| cx.new(|_| Tip(tip.clone().into(), p)).into())
                .when(ready, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.opacity(0.85))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.update_now(cx);
                            cx.notify();
                        }))
                }),
        )
    }

    /// Restarts into the downloaded update, or shows where to get it.
    pub fn update_now(&mut self, cx: &mut Context<Self>) {
        match self.updater.stage() {
            Stage::Available(_) => cx.open_url(RELEASES),
            Stage::Ready(..) if !self.updating => {
                self.updating = true;
                self.plugin_host.close(&self.engine);
                // The installer closes what is still running; an engine cut off
                // while it plays can leave an audio driver stuck, so it goes first.
                let gone = self
                    .engine
                    .shut_down(self.engine_info.as_ref().map(|i| i.pid));
                let wait = cx.background_executor().spawn(async move { gone() });
                cx.spawn(async move |this, cx| {
                    let gone = wait.await;
                    let _ = this.update(cx, |this, cx| {
                        let started = if gone {
                            this.updater.install(true)
                        } else {
                            Err("The audio engine did not close. Restart yap and try again.".into())
                        };
                        match started {
                            Ok(()) => cx.quit(),
                            Err(error) => {
                                this.updating = false;
                                this.say(error);
                                cx.notify();
                            }
                        }
                    });
                })
                .detach();
            }
            _ => {}
        }
    }

    /// Closes the app and the audio engine, as Exit in the tray does.
    pub fn quit(&mut self, cx: &mut Context<Self>) {
        if self.updating {
            return;
        }
        self.plugin_host.close(&self.engine);
        // The engine goes first: cut off while it plays, it can leave an
        // audio driver stuck.
        let gone = self
            .engine
            .shut_down(self.engine_info.as_ref().map(|i| i.pid));
        let wait = cx.background_executor().spawn(async move { gone() });
        cx.spawn(async move |_, cx| {
            wait.await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    }

    /// A line across the window that something needs attention.
    fn render_banner(
        &mut self,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Option<impl IntoElement + use<>> {
        let (message, action): (String, Option<(&'static str, Action)>) =
            if !self.engine.is_connected() {
                (format!("{} Trying again…", with_stop(&self.link)), None)
            } else if self.audio.plugins_suspended.is_some() {
                let why =
                    "Plugins are paused because yap closed unexpectedly last time.".to_owned();
                (why, Some(("Resume plugins", Action::ResumePlugins(None))))
            } else if let (None, Some(problem)) = (&self.audio.error, self.cable_problem()) {
                (format!("{problem}."), Some(("Fix", Action::FixCable)))
            } else {
                let error = self.audio.error.clone()?;
                (
                    error,
                    Some(("Audio settings", Action::Settings(SettingsTab::Audio))),
                )
            };
        Some(
            div()
                .mx_3()
                .mb_2()
                .px_3()
                .py_1()
                .min_h(px(38.0))
                .flex_none()
                .rounded(px(10.0))
                .bg(p.card_selected_bg)
                .flex()
                .items_center()
                .gap_3()
                .child(div().size(px(7.0)).flex_none().rounded_full().bg(p.amber))
                .child(text(message, 12.5, p.text_primary).flex_1().min_w_0())
                .when_some(action, |el, (label, action)| {
                    el.child(
                        quiet("banner-action", p)
                            .px_3()
                            .flex_none()
                            .child(text(label, 12.5, p.accent).font_weight(FontWeight::SEMIBOLD))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.run(action.clone(), window, cx);
                            })),
                    )
                }),
        )
    }
}

impl YapApp {
    /// A passing message over the page, with a way back when there is one.
    fn render_toast(
        &mut self,
        cx: &mut Context<Self>,
        p: Palette,
    ) -> Option<impl IntoElement + use<>> {
        let (message, at) = self.toast.clone()?;
        let (age, left) = (at.elapsed().as_secs_f32(), 6.0 - at.elapsed().as_secs_f32());
        let moves = motion::on();
        self.animating |= moves && (age < 0.25 || left < 0.25);
        let ease = if moves {
            motion::ease_out(age.min(left) / 0.2)
        } else {
            1.0
        };
        let (label, action) = if self.undo.is_some() {
            ("Undo", Action::UndoRemove)
        } else if self.deleted_theme.is_some() {
            ("Undo", Action::RestoreTheme)
        } else {
            ("OK", Action::Dismiss)
        };
        Some(
            div()
                .absolute()
                .left_3()
                .bottom(px(10.0 - 12.0 * (1.0 - ease)))
                .w(px(300.0))
                .min_h(px(44.0))
                .pl_4()
                .pr_1()
                .py_1()
                .rounded(px(12.0))
                .bg(p.dialog_bg)
                .shadow_lg()
                .opacity(ease)
                .occlude()
                .flex()
                .items_center()
                .gap_2()
                .child(text(message, 12.5, p.text_primary).flex_1().min_w_0())
                .child(
                    quiet("toast-action", p)
                        .px_3()
                        .flex_none()
                        .child(text(label, 12.5, p.accent).font_weight(FontWeight::SEMIBOLD))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run(action.clone(), window, cx)
                        })),
                ),
        )
    }
}

fn with_stop(text: &str) -> String {
    let text = text.trim();
    if text.ends_with(['.', '…', '!']) {
        text.to_owned()
    } else {
        format!("{text}.")
    }
}

impl Drop for YapApp {
    fn drop(&mut self) {
        self.plugin_host.close(&self.engine);
        if self.save_board {
            self.board.save();
        }
        if self.save_theme
            && let Some(editor) = &self.theme_editor
        {
            self.themes.save(&editor.id);
        }
    }
}

/// The least time between frames in which only levels move: every frame of a
/// 60 Hz screen, and every second one of a 144 Hz screen, which looks the same.
const LIVE_FRAME: Duration = Duration::from_micros(10_500);

/// Draws on the first frame of the screen after [`LIVE_FRAME`].
fn draw_when_due(app: WeakEntity<YapApp>, window: &Window) {
    window.on_next_frame(move |window, cx| {
        let due = app.update(cx, |app, cx| {
            let due = app.last_frame.elapsed() >= LIVE_FRAME;
            if due {
                app.paced = false;
                cx.notify();
            }
            due
        });
        if due.is_ok_and(|due| !due) {
            draw_when_due(app, window);
        }
    });
}

/// The logo in the title bar, and the room at either side of it without tabs.
const LOGO_SIZE: f32 = 22.0;
const LOGO_PAD: f32 = 3.0;
/// How wide Settings' Back button is, all of which can be clicked.
const BACK_WIDTH: f32 = 34.0;

/// The width all tabs need, and those of Settings.
const TABS_ROOM: f32 = 730.0;
const SETTINGS_ROOM: f32 = 830.0;

/// How the title bar starts. Without tabs, a page to leave has its Back button in the
/// logo's place, so the page's name stands where it does on every other page.
#[derive(Debug, PartialEq)]
struct TitleStart {
    tabs_fit: bool,
    /// The room before the first button.
    inset: f32,
    /// Whether the logo shows, or the name in its place during an update.
    logo: bool,
}

impl TitleStart {
    /// `room` is the width the tabs need, `back` whether there is a Back button.
    fn new(width: f32, room: f32, back: bool, updating: bool) -> Self {
        let tabs_fit = width >= room;
        const NARROW: f32 = 13.0;
        Self {
            tabs_fit,
            inset: match (tabs_fit, back) {
                (true, _) => 8.0,
                (false, false) => NARROW,
                // Back is wider than the logo: both end at the same place.
                (false, true) => NARROW + LOGO_SIZE + 2.0 * LOGO_PAD - BACK_WIDTH,
            },
            logo: tabs_fit || !back || updating,
        }
    }
}

impl Render for YapApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.step();
        self.load_app_icons(cx);
        if std::mem::take(&mut self.retheme) {
            self.apply_theme(window);
        }
        let p = self.palette();
        motion::apply(self.prefs.get(motion::SETTING).and_then(Value::as_bool));
        crate::scale::apply(self.scale_choice(), window);
        let viewport = window.viewport_size();
        self.width = dp(viewport.width);
        self.height = dp(viewport.height);
        self.compact = self.width < 760.0;
        crate::scale::set_density(self.prefs.text("Lists"), self.width, dp(viewport.height));
        self.sync_plugin(window);

        let t = motion::progress(self.page_at, 0.18);
        let ease = motion::ease_out(t);
        let slide = (1.0 - ease) * 18.0 * self.page_dir;
        self.animating |= t < 1.0 || self.drag.is_some();

        // Page parts that are gone must not keep their place.
        self.anchors.borrow_mut().remove("plugin");
        let body = if self.device_page.is_some() {
            self.render_devices(cx, p)
        } else if self.settings_open {
            self.render_settings(window, cx, p).into_any_element()
        } else {
            match self.tab {
                MainTab::Mic => self.render_mic(cx, p).into_any_element(),
                MainTab::Headphones => self.render_headphones(cx, p).into_any_element(),
                MainTab::Mixer => self.render_mixer(cx, p).into_any_element(),
                MainTab::Soundboard => self.render_soundboard(cx, p).into_any_element(),
                MainTab::Community => self.render_community(cx, p),
            }
        };
        let title_bar = self.render_title_bar(window, cx, p);
        let banner = self.render_banner(cx, p);
        let toast = self.render_toast(cx, p);
        let new_input = self.render_new_input(cx, p);
        let warning = self.render_warning(cx, p);
        let footer = self
            .device_page
            .is_none()
            .then(|| self.render_footer(cx, p, dp(viewport.width)));
        let guide = self.render_guide(window, cx, p);
        let theme_editor = self.render_theme_editor(cx, p);
        let theme_store = self.render_theme_store(window, cx, p);
        let autoeq_picker = self.render_autoeq_picker(window, cx, p);
        let link_page = self.render_link_page(window, cx, p);
        let agent_page = self.render_agent_page(window, cx, p);
        let trial = self.render_trial(cx, p);
        let delay_card = self.render_delay_card(window, p);
        let menu = self.render_menu(window, cx, p);
        let search = self.render_search(window, cx, p);

        let dragging = self.drag.is_some();
        let app = cx.entity();
        let root =
            div()
                .track_focus(&self.focus)
                .size_full()
                .relative()
                .bg(p.window_bg)
                .text_color(p.text_primary)
                .flex()
                .flex_col()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    // Clicking elsewhere keeps what was typed.
                    cx.listener(|this, _, _, cx| {
                        if this.edit.is_some() {
                            this.finish_edit(cx);
                            cx.notify();
                        }
                    }),
                )
                // Buttons 4 and 5 of a mouse can be hotkeys.
                .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    if let Some(action) = this.capturing.clone()
                        && let Some(keys) = hotkeys::from_mouse(event.button, event.modifiers)
                    {
                        this.capture(&action, keys);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .on_action(cx.listener(|this, _: &TogglePalette, window, cx| {
                    if this.guide.is_none() {
                        this.toggle_search(window);
                    }
                    cx.notify();
                }))
                .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
                    this.search = None;
                    if this.guide.is_some() {
                        return;
                    }
                    if this.settings_open {
                        this.close_settings();
                    } else {
                        this.show_settings(this.settings_tab);
                    }
                    cx.notify();
                }))
                .on_action(cx.listener(|this, _: &Larger, _, cx| {
                    this.set_scale(crate::scale::step(this.scale_choice(), true));
                    cx.notify();
                }))
                .on_action(cx.listener(|this, _: &Smaller, _, cx| {
                    this.set_scale(crate::scale::step(this.scale_choice(), false));
                    cx.notify();
                }))
                .on_action(cx.listener(|this, _: &NormalSize, _, cx| {
                    this.set_scale(100);
                    cx.notify();
                }))
                .on_action(cx.listener(|this, _: &CloseOverlay, _, cx| {
                    this.close_overlay();
                    cx.notify();
                }))
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    this.on_key(event, window, cx)
                }))
                // Follows a drag anywhere, also outside the window.
                .child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            if !dragging {
                                return;
                            }
                            let moved = app.clone();
                            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture {
                                    moved.update(cx, |this, cx| {
                                        if event.pressed_button.is_some() {
                                            this.drag_to(event.position, event.modifiers);
                                        } else {
                                            this.end_drag();
                                        }
                                        cx.notify();
                                    });
                                }
                            });
                            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture {
                                    app.update(cx, |this, cx| {
                                        this.end_drag();
                                        cx.notify();
                                    });
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_0(),
                )
                .child(title_bar)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .relative()
                        .child(
                            div()
                                .size_full()
                                .relative()
                                .left(px(slide))
                                .opacity(0.2 + 0.8 * ease)
                                .child(body),
                        )
                        .children(new_input)
                        .children(warning)
                        .children(theme_editor)
                        .children(toast),
                )
                .children(banner)
                .children(trial)
                .children(footer)
                .children(delay_card)
                .children(guide)
                .children(theme_store)
                .children(autoeq_picker)
                .children(link_page)
                .children(agent_page)
                .children(menu)
                .children(search);
        if self.animating {
            window.request_animation_frame();
        } else if self.live && !self.paced {
            self.paced = true;
            draw_when_due(cx.weak_entity(), window);
        }
        root
    }
}

/// The name of something being dragged, shown under the pointer.
pub struct Ghost(pub SharedString, pub Palette, pub Point<Pixels>);

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.1;
        div().pl(self.2.x + px(10.0)).pt(self.2.y + px(8.0)).child(
            div()
                .px_3()
                .py_2()
                .rounded(px(9.0))
                .bg(p.dialog_bg)
                .shadow_lg()
                .child(
                    text(self.0.clone(), 12.5, p.text_primary).font_weight(FontWeight::SEMIBOLD),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(width: f32, settings: bool, updating: bool) -> TitleStart {
        let room = if settings { SETTINGS_ROOM } else { TABS_ROOM };
        TitleStart::new(width, room, settings, updating)
    }

    /// Where the buttons before the page's name end, without an update.
    fn end(width: f32, settings: bool) -> f32 {
        let start = start(width, settings, false);
        assert_eq!(start.logo, !settings, "one of the two at {width}");
        let first = if settings {
            BACK_WIDTH
        } else {
            LOGO_SIZE + 2.0 * LOGO_PAD
        };
        start.inset + first
    }

    #[test]
    fn a_page_name_stands_in_one_place_in_settings_and_out() {
        // The narrowest window, both sides of 460, and the last without tabs.
        for width in [330.0, 420.0, 459.0, 460.0, 600.0, 729.0] {
            assert_eq!(end(width, true), end(width, false), "at {width}");
        }
        // Settings loses its tabs sooner, and starts the same until then.
        assert_eq!(end(829.0, true), end(729.0, false));
        assert!(start(420.0, true, false).inset >= 0.0);
    }

    #[test]
    fn wide_windows_and_updates_keep_the_logo() {
        for (width, settings) in [(730.0, false), (830.0, true), (1240.0, true)] {
            let start = start(width, settings, false);
            assert!(start.tabs_fit && start.logo, "at {width}");
            assert_eq!(start.inset, 8.0);
        }
        // During an update, the name yap is there in Settings too.
        assert!(start(420.0, true, true).logo);
    }
}
