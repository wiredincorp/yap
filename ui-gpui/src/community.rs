//! Community presets: what the page knows and does. community_page.rs draws
//! it, and docs/COMMUNITY-PRESETS.md says why it works like this.
//!
//! Whatever comes from others goes through [`Package::parse`] before anything
//! here looks at it, also what the service sends.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{Context, PathPromptOptions, ScrollStrategy, UniformListScrollHandle, Window};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use yap_community::package::{
    License, MOST_ABOUT, MOST_BYTES, MOST_TAGS, MOST_TITLE, Package, Plugin, TAGS, shareable,
};
use yap_community::service::{Card, Method, Need, Page, Request, Response, SORTS, Status};

use crate::app::{Edit, EditTarget, MainTab, YapApp};
use crate::community_api::{Backend, Client, SignIn};
use crate::menu::{Action, Item, MenuKind, item};
use crate::preset_files::{documents, file_name, free_name};
use crate::store::{PluginEntry, new_id, read_data};
use crate::theme::take_keyboard;

/// How long typing has to rest before a search.
const REST: Duration = Duration::from_millis(250);
const PAGE: usize = 30;
/// How many pages in a row it asks for by itself while they bring almost
/// nothing: a filter that few presets pass comes back a bit at a time.
const LOOKS: u8 = 4;
/// So many presets are enough for one list; then a search is the better way.
const MOST_LISTED: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Browse,
    Mine,
    Share,
}

impl Place {
    pub const ALL: [(Self, &'static str); 3] = [
        (Self::Browse, "Browse"),
        (Self::Share, "Share"),
        (Self::Mine, "Yours"),
    ];
}

/// What can be typed on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Query,
    Title,
    About,
    Handle,
}

impl Field {
    fn most(self) -> usize {
        match self {
            Self::Query => 80,
            Self::Title => MOST_TITLE,
            Self::About => MOST_ABOUT,
            Self::Handle => 20,
        }
    }
}

/// What is looked for.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Filter {
    pub query: String,
    pub tag: Option<&'static str>,
    /// Only presets with other plugins, or only those without.
    pub plugins: Option<bool>,
    /// An index into [`SORTS`].
    pub sort: usize,
    pub creator: Option<String>,
}

impl Filter {
    pub fn is_narrow(&self) -> bool {
        *self
            != Self {
                sort: self.sort,
                ..Self::default()
            }
    }

    fn request(&self, cursor: Option<&str>) -> Request {
        let plugins = match self.plugins {
            None => "",
            Some(true) => "some",
            Some(false) => "none",
        };
        Request::new(Method::Get, "/v1/presets")
            .with("q", self.query.trim())
            .with("tag", self.tag.unwrap_or_default())
            .with("plugins", plugins)
            .with("sort", SORTS[self.sort].0)
            .with("creator", self.creator.as_deref().unwrap_or_default())
            .with("limit", PAGE.to_string())
            .with("cursor", cursor.unwrap_or_default())
    }
}

/// The preset that is looked at.
pub struct Opened {
    pub card: Card,
    /// Its effects, once they are here.
    pub package: Option<Package>,
    pub problem: Option<String>,
    /// It is a file on this PC and not from the service.
    pub from_file: bool,
    /// What it is called among the user's presets, once added.
    pub added: Option<String>,
    pub at: Instant,
}

/// Something that is asked before it is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Question {
    /// Replacing the effects on the mic.
    Try,
    Delete,
    Report,
    DeleteAccount,
}

/// Where the effects to share come from.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    Mic,
    Preset(String),
    /// Those the shared preset has already.
    Kept,
}

pub struct Form {
    /// The shared preset that is changed, or a new one.
    pub editing: Option<String>,
    pub live: bool,
    pub source: Source,
    pub package: Package,
    /// The user says that it is theirs to share.
    pub mine: bool,
    pub problem: Option<String>,
    /// Tells the service that a second try is not a second preset.
    once: String,
}

impl Form {
    fn new() -> Self {
        Self {
            editing: None,
            live: false,
            source: Source::Mic,
            package: Package {
                title: String::new(),
                about: String::new(),
                tags: Vec::new(),
                license: License::default(),
                creator: String::new(),
                effects: Vec::new(),
            },
            mine: false,
            problem: None,
            once: new_id(),
        }
    }
}

/// Somebody else's effects on the mic, and the way back.
pub struct Trial {
    pub title: String,
    /// The preset with the effects from before.
    pub backup: String,
    /// The preset that was chosen then.
    preset: Option<String>,
}

type Act = Rc<dyn Fn(&mut YapApp, &mut Window, &mut Context<YapApp>)>;

/// Something the Tab key goes to.
pub struct Stop {
    pub key: String,
    /// Going there is enough: a line to type in.
    pub field: bool,
    pub act: Act,
}

/// The stop that is the whole grid; the arrow keys move in it.
pub const GRID: &str = "grid";
/// The way back in the title bar.
pub const LEAVE: &str = "leave";
/// The scrolling area of the opened preset, and of the form.
pub const SIDE_AREA: &str = "community-side";

pub struct Community {
    pub client: Client,
    /// The browser is out for a sign-in; setting it ends the waiting.
    pub signing_in: Option<Arc<AtomicBool>>,
    /// The name others see, once there is one.
    pub handle: Option<String>,
    /// Signed in, and the service says that there is no name yet.
    pub nameless: bool,
    pub handle_draft: String,
    /// The page to go back to.
    from: MainTab,
    pub place: Place,

    pub filter: Filter,
    asked: Option<Filter>,
    typed: Instant,
    pub waiting: bool,
    /// Which question an answer is for; older answers are dropped.
    turn: u64,
    /// Pages in a row that brought almost nothing.
    looks: u8,
    /// What the presets on screen were asked with.
    listed: Option<Filter>,
    /// When it tries again, as last shown.
    says: Option<String>,
    pub page: Page,
    pub problem: Option<String>,
    /// When the first presets of this list came.
    pub arrived: Instant,
    pub scroll: UniformListScrollHandle,
    pub columns: Cell<usize>,
    /// The preset the arrow keys are on.
    pub index: usize,

    pub mine: Option<Vec<Card>>,
    pub open: Option<Opened>,
    pub question: Option<Question>,
    pub form: Form,
    /// Waits for the service with something that must not go out twice.
    pub busy: bool,

    /// What the Tab key goes through, as last drawn.
    pub stops: RefCell<Vec<Stop>>,
    pub focus: Option<String>,
    /// Brings what the Tab key went to into view.
    pub reveal: Rc<Cell<bool>>,
    /// The user's own plugins.
    pub own: Vec<PluginEntry>,
}

impl Community {
    fn new(backend: Backend) -> Self {
        Self {
            client: Client::new(backend),
            signing_in: None,
            handle: None,
            nameless: false,
            handle_draft: String::new(),
            from: MainTab::Mic,
            place: Place::Browse,
            filter: Filter::default(),
            asked: None,
            typed: Instant::now(),
            waiting: false,
            turn: 0,
            looks: 0,
            listed: None,
            says: None,
            page: Page::default(),
            problem: None,
            arrived: Instant::now(),
            scroll: UniformListScrollHandle::new(),
            columns: Cell::new(1),
            index: 0,
            mine: None,
            open: None,
            question: None,
            form: Form::new(),
            busy: false,
            stops: RefCell::default(),
            focus: None,
            reveal: Rc::default(),
            own: Vec::new(),
        }
    }

    /// What to call this service as long as it isn't the real one, and why.
    pub fn label(&self) -> Option<(&'static str, &'static str)> {
        match &self.client.backend {
            Backend::Demo => Some((
                "Demo",
                "Made-up people and presets. Nothing leaves this PC, and what you share is gone \
                 when yap closes.",
            )),
            Backend::Http(address) if address.local => Some((
                "Local test",
                "A test service on this PC. Nothing you share leaves it.",
            )),
            Backend::Http(_) => None,
        }
    }

    /// There is more, but it takes the user to ask for it.
    pub fn is_paused(&self) -> bool {
        self.page.next.is_some() && self.looks >= LOOKS
    }

    /// The list is as long as it gets.
    pub fn is_full(&self) -> bool {
        self.page.next.is_some() && self.page.presets.len() >= MOST_LISTED
    }

    pub fn find(&self, plugin: &Plugin) -> Option<&PluginEntry> {
        let same = |entry: &&PluginEntry| {
            entry
                .class_id
                .eq_ignore_ascii_case(plugin.class_id.as_str())
        };
        self.own.iter().find(same)
    }

    /// Whether the user has every plugin a preset wants.
    pub fn has_all(&self, card: &Card) -> bool {
        card.needs
            .iter()
            .all(|need| self.find(&need.plugin).is_some())
    }

    /// Whether the presets on screen are not those asked for.
    pub fn is_behind(&self) -> bool {
        self.asked.as_ref() != Some(&self.filter)
    }

    /// Whether presets are on their way.
    pub fn is_looking(&self) -> bool {
        self.waiting || self.is_behind() && !self.client.rest.is_on()
    }
}

impl Community {
    /// Takes note of what a page brought.
    fn looked(&mut self, found: usize) {
        self.looks = if found * 3 > PAGE { 0 } else { self.looks + 1 };
    }
}

/// Opens the user's browser. A test says instead where to write the address.
fn open_browser(url: &str, cx: &Context<YapApp>) {
    if cfg!(debug_assertions)
        && let Some(file) = std::env::var_os("YAP_TEST_BROWSER")
    {
        let _ = std::fs::write(file, url);
        return;
    }
    cx.open_url(url);
}

/// The card of a file, which no service has seen.
fn card_of(package: &Package) -> Card {
    let need = |plugin| Need {
        plugin,
        verified: false,
    };
    Card {
        id: String::new(),
        title: package.title.clone(),
        about: package.about.clone(),
        tags: package.tags.clone(),
        creator: package.creator.clone(),
        license: package.license,
        effects: package.kinds().into_iter().map(str::to_owned).collect(),
        needs: package.plugins().into_iter().map(need).collect(),
        tone: package.tone(),
        adds: 0,
        updated: 0,
        revision: 1,
        status: Status::Live,
        note: String::new(),
    }
}

/// Reads a file somebody sent, but no more of it than one can have.
fn read_package(path: &std::path::Path) -> Result<Package, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut text = String::new();
    file.take(MOST_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|_| "It isn't a preset.".to_owned())?;
    Package::parse(&text)
}

/// Whether a document is a shared preset rather than one of the user's own.
pub fn is_package(document: &str) -> bool {
    document.len() <= MOST_BYTES
        && serde_json::from_str::<Value>(document.trim_start_matches('\u{feff}'))
            .is_ok_and(|value| value["format"] == yap_community::package::FORMAT)
}

fn names(plugins: &[Plugin]) -> String {
    let names: Vec<&str> = plugins.iter().map(|plugin| plugin.name.as_str()).collect();
    names.join(", ")
}

#[derive(Debug, Clone, PartialEq)]
pub enum CommunityAction {
    Open,
    Sort(usize),
    Plugins(Option<bool>),
    Tag(Option<&'static str>),
    Source(Source),
}

impl YapApp {
    /// Makes what the page needs, which nothing else does before it is opened.
    pub fn ready_community(&mut self) {
        if self.community.is_none()
            && let Some(backend) = self.community_from.clone()
        {
            let mut community = Box::new(Community::new(backend));
            community.own = read_data("plugin-scan.json").unwrap_or_default();
            self.community = Some(community);
        }
    }

    /// The page is about to be shown.
    pub fn enter_community(&mut self) {
        self.ready_community();
        let from = self.tab;
        if let Some(community) = &mut self.community {
            // Plugins may have been found since.
            community.own = read_data("plugin-scan.json").unwrap_or_default();
            community.focus = None;
            if from != MainTab::Community {
                community.from = from;
            }
        }
    }

    pub fn community_shown(&self) -> bool {
        self.tab == MainTab::Community && !self.settings_open
    }

    /// One step back: out of the question, the preset, the part of the page,
    /// and then to the page from before.
    pub fn community_back(&mut self) {
        self.edit = None;
        let Some(community) = &mut self.community else {
            return self.show_tab(MainTab::Mic);
        };
        if community.question.take().is_some() {
            return;
        }
        if community.open.take().is_some() {
            if community.focus.is_some() && community.place == Place::Browse {
                community.focus = Some(GRID.into());
            }
            return;
        }
        if community.place != Place::Browse {
            community.place = Place::Browse;
            return;
        }
        let from = community.from;
        self.show_tab(from);
    }

    /// Sends a request and runs `then` with its answer.
    fn ask_community<T: serde::de::DeserializeOwned + 'static>(
        &self,
        request: Request,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
    ) {
        let Some(community) = &self.community else {
            return;
        };
        let signed_in = community.client.is_signed_in();
        let send = community.client.send(request);
        let work = cx.background_executor().spawn(async move { send() });
        cx.spawn(async move |this, cx| {
            let answer = work.await;
            let _ = this.update(cx, |this, cx| {
                this.hear_community(&answer, signed_in);
                then(this, answer.read(), cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn hear_community(&mut self, answer: &Response, signed_in: bool) {
        let Some(community) = &mut self.community else {
            return;
        };
        community.client.heard(answer);
        if answer.status == 401 && signed_in {
            // The session is over; what is typed stays for the next one.
            community.client.set_token(None);
            community.nameless = false;
            community.handle = None;
            community.mine = None;
        }
    }

    /// Whether the user may ask right now, and says so if not.
    fn community_can(&mut self) -> bool {
        let rest = self.community.as_ref().map(|c| &c.client.rest);
        let can = rest.is_none_or(|rest| !rest.is_on() || rest.may_try());
        if !can {
            self.say("The community doesn't answer. Try again in a moment.");
        }
        can
    }

    // ---- Browsing ----

    /// Asks for presets once typing rests. Whether there is something to wait for.
    pub fn poll_community(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.community_shown() {
            return false;
        }
        let Some(community) = &mut self.community else {
            return false;
        };
        if community.client.rest.is_on() {
            // Asks for nothing meanwhile, whatever is typed.
            let says = community.client.rest.words();
            let mut changed = community.says != says;
            community.says = says;
            if community.is_behind() && community.listed.as_ref() != Some(&community.filter) {
                community
                    .problem
                    .get_or_insert_with(|| "The community doesn't answer right now.".into());
                changed |= !community.page.presets.is_empty();
                community.page = Page::default();
            }
            return changed;
        }
        if community.problem.is_some() && !community.waiting {
            // The rest is over: one quiet try. A list that is here stays, and
            // goes on when its end is in sight.
            community.says = None;
            if community.page.next.is_some() && !community.is_behind() {
                community.problem = None;
                return true;
            }
            community.asked = None;
        }
        if !community.is_behind() || community.waiting && community.problem.is_some() {
            return false;
        }
        if community.typed.elapsed() < REST {
            return true;
        }
        community.asked = Some(community.filter.clone());
        community.page.next = None;
        community.looks = 0;
        self.ask_page(None, cx);
        true
    }

    fn ask_page(&mut self, cursor: Option<String>, cx: &mut Context<Self>) {
        let Some(community) = &mut self.community else {
            return;
        };
        community.turn += 1;
        community.waiting = true;
        let turn = community.turn;
        let request = community.filter.request(cursor.as_deref());
        self.ask_community(request, cx, move |this, answer: Result<Page, String>, _| {
            let Some(community) = this.community.as_mut().filter(|c| c.turn == turn) else {
                return;
            };
            community.waiting = false;
            match answer {
                Ok(page) if cursor.is_some() => {
                    community.problem = None;
                    community.looked(page.presets.len());
                    community.page.presets.extend(page.presets);
                    community.page.next = page.next;
                }
                Ok(page) => {
                    community.problem = None;
                    community.looked(page.presets.len());
                    community.listed = community.asked.clone();
                    community.page = page;
                    community.arrived = Instant::now();
                    community.index = 0;
                    community.scroll.scroll_to_item(0, ScrollStrategy::Top);
                }
                Err(problem) => {
                    if cursor.is_none() && community.listed != community.asked {
                        community.page = Page::default();
                    }
                    community.problem = Some(problem);
                }
            }
        });
    }

    /// Gets the presets after those here, when the list is near its end.
    pub fn more_community(&mut self, cx: &mut Context<Self>) {
        let Some(community) = &self.community else {
            return;
        };
        let stops = community.is_paused() || community.is_full();
        if !stops && !community.waiting && !community.is_behind() && community.problem.is_none() {
            let next = community.page.next.clone();
            if next.is_some() {
                self.ask_page(next, cx);
            }
        }
    }

    /// Goes on where [`Community::is_paused`] stopped.
    pub fn look_further(&mut self, cx: &mut Context<Self>) {
        if let Some(community) = &mut self.community {
            community.looks = 0;
        }
        self.more_community(cx);
    }

    /// The user asks for it, so it doesn't wait until the rest is over.
    pub fn retry_community(&mut self, cx: &mut Context<Self>) {
        let Some(community) = &mut self.community else {
            return;
        };
        if community.waiting || !community.client.rest.may_try() {
            return;
        }
        let next = community.page.next.clone();
        let next = next.filter(|_| !community.is_behind());
        community.asked = Some(community.filter.clone());
        self.ask_page(next, cx);
    }

    pub fn filter_community(&mut self, change: impl FnOnce(&mut Filter)) {
        if let Some(community) = &mut self.community {
            change(&mut community.filter);
            community.place = Place::Browse;
        }
    }

    pub fn show_place(&mut self, place: Place, cx: &mut Context<Self>) {
        self.edit = None;
        let Some(community) = &mut self.community else {
            return;
        };
        community.place = place;
        community.open = None;
        community.question = None;
        self.scrolls.remove(SIDE_AREA);
        match place {
            Place::Browse => {}
            Place::Mine => {
                self.who_am_i(cx);
                self.load_mine(cx);
            }
            Place::Share => {
                self.who_am_i(cx);
                self.start_form(cx);
            }
        }
    }

    // ---- One preset ----

    pub fn open_card(&mut self, card: Card, cx: &mut Context<Self>) {
        self.edit = None;
        // Each preset starts at its top.
        self.scrolls.remove(SIDE_AREA);
        let Some(community) = &mut self.community else {
            return;
        };
        let id = card.id.clone();
        community.question = None;
        community.open = Some(Opened {
            card,
            package: None,
            problem: None,
            from_file: false,
            added: None,
            at: Instant::now(),
        });
        let request = Request::new(Method::Get, format!("/v1/presets/{id}"));
        self.ask_community(
            request,
            cx,
            move |this, answer: Result<Value, String>, _| {
                let Some(community) = &mut this.community else {
                    return;
                };
                let Some(open) = community.open.as_mut().filter(|open| open.card.id == id) else {
                    return;
                };
                // Checked here as well: a service can be wrong, or not be ours.
                let package =
                    answer.and_then(|value| Package::from_value(value["package"].clone()));
                match package {
                    Ok(package) => open.package = Some(package),
                    Err(problem) => open.problem = Some(problem),
                }
            },
        );
    }

    fn opened_package(&self) -> Option<Package> {
        self.community.as_ref()?.open.as_ref()?.package.clone()
    }

    /// Adds the preset to the user's own, under a name that is free.
    pub fn add_opened(&mut self, cx: &mut Context<Self>) {
        let Some(package) = self.opened_package() else {
            return;
        };
        let Some(community) = self.community.as_mut().filter(|c| !c.busy) else {
            return;
        };
        let name = free_name(&package.preset_name(), &self.presets);
        let find = |plugin: &Plugin| community.find(plugin).map(|entry| entry.path.clone());
        let (preset, missing) = package.to_preset(&name, find);
        let id = community.open.as_ref().map(|open| open.card.id.clone());
        self.ask_engine(
            "presets.import",
            json!({ "json": preset.to_string() }),
            cx,
            move |this, value, cx| {
                this.take_preset_names(&value);
                this.say(if missing.is_empty() {
                    format!("Added “{name}” to your presets.")
                } else {
                    format!("Added “{name}” without {}.", names(&missing))
                });
                let Some(community) = &mut this.community else {
                    return;
                };
                let open = community.open.as_mut();
                if let Some(open) = open.filter(|open| Some(&open.card.id) == id.as_ref()) {
                    open.added = Some(name);
                }
                // Only people count, once each.
                let counts = community.handle.is_some() && !community.client.rest.is_on();
                if let Some(id) = id.filter(|id| counts && !id.is_empty()) {
                    let request = Request::new(Method::Post, format!("/v1/presets/{id}/adds"));
                    this.ask_community(request, cx, |_, _: Result<Value, String>, _| {});
                }
            },
        );
    }

    /// Puts the preset's effects on the mic, after a copy of the present ones
    /// was saved as a preset.
    pub fn try_opened(&mut self, cx: &mut Context<Self>) {
        let Some(package) = self.opened_package() else {
            return;
        };
        let Some(community) = self.community.as_mut().filter(|c| !c.busy) else {
            return;
        };
        community.question = None;
        community.busy = true;
        let find = |plugin: &Plugin| community.find(plugin).map(|entry| entry.path.clone());
        let (preset, missing) = package.to_preset("Trial", find);
        let mut chain = preset["chain"].clone();
        // Two instances must never share an ID.
        for effect in chain["effects"].as_array_mut().into_iter().flatten() {
            if effect["plugin"].is_object() {
                effect["plugin"]["id"] = json!(new_id());
            }
        }
        // Trying a second one goes back to the same effects as the first.
        if let Some(trial) = &self.trial {
            let (backup, preset) = (trial.backup.clone(), trial.preset.clone());
            return self.put_on_mic(package.title, chain, missing, backup, preset, cx);
        }
        self.flush_now();
        let backup = free_name(&format!("Before {}", package.preset_name()), &self.presets);
        let before = self.preset.clone();
        self.ask_engine_or(
            "presets.save",
            json!({ "name": backup }),
            cx,
            move |this, answer, cx| match answer {
                Ok(value) => {
                    this.take_preset_names(&value);
                    this.put_on_mic(package.title, chain, missing, backup, before, cx);
                }
                Err(problem) => {
                    this.community_idle();
                    this.say(format!("Nothing changed: {problem}"));
                }
            },
        );
    }

    fn community_idle(&mut self) {
        if let Some(community) = &mut self.community {
            community.busy = false;
        }
    }

    fn put_on_mic(
        &mut self,
        title: String,
        chain: Value,
        missing: Vec<Plugin>,
        backup: String,
        before: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.ask_engine_or("chain.set", chain, cx, move |this, answer, _| {
            this.community_idle();
            let state = match answer {
                Ok(state) => state,
                Err(problem) => return this.say(format!("Nothing changed: {problem}")),
            };
            this.take_loaded(state);
            this.use_preset_name(None);
            this.toast = None;
            if !missing.is_empty() {
                this.say(format!("Left out {}: not installed.", names(&missing)));
            }
            this.trial = Some(Trial {
                title,
                backup,
                preset: before,
            });
        });
    }

    /// Stays with the tried effects. Those from before remain a preset.
    pub fn keep_trial(&mut self) {
        if let Some(trial) = self.trial.take() {
            self.say(format!(
                "Your earlier effects are in the preset “{}”.",
                trial.backup
            ));
        }
    }

    /// Puts back the effects from before the trial.
    pub fn end_trial(&mut self, cx: &mut Context<Self>) {
        let Some(backup) = self.trial.as_ref().map(|trial| trial.backup.clone()) else {
            return;
        };
        self.flush_now();
        self.ask_engine_or(
            "presets.load",
            json!({ "name": backup }),
            cx,
            move |this, answer, cx| {
                let state = match answer {
                    Ok(state) => state,
                    // The way back stays where it is.
                    Err(problem) => return this.say(problem),
                };
                let left_out: Vec<String> =
                    serde_json::from_value(state["leftOut"].clone()).unwrap_or_default();
                this.take_loaded(state);
                let Some(trial) = this.trial.take() else {
                    return;
                };
                if !left_out.is_empty() {
                    // Only the saved preset still has these, with their settings.
                    this.use_preset_name(Some(trial.backup.clone()));
                    return this.say(format!(
                        "Back without {}: not in your plugins. Scan for plugins, then pick “{}”.",
                        left_out.join(", "),
                        trial.backup
                    ));
                }
                this.use_preset_name(trial.preset);
                this.say("Your own effects are back.");
                this.ask_engine(
                    "presets.delete",
                    json!({ "name": backup }),
                    cx,
                    |this, value, _| this.take_preset_names(&value),
                );
            },
        );
    }

    pub fn report_opened(&mut self, reason: &'static str, cx: &mut Context<Self>) {
        let Some(community) = &mut self.community else {
            return;
        };
        community.question = None;
        let Some(open) = &community.open else {
            return;
        };
        let path = format!("/v1/presets/{}/reports", open.card.id);
        let request = Request::new(Method::Post, path).body(&json!({ "reason": reason }));
        self.ask_community(request, cx, |this, answer: Result<Value, String>, _| {
            this.say(match answer {
                Ok(_) => "Thanks. Someone will look at it.".into(),
                Err(problem) => problem,
            });
        });
    }

    // ---- Files ----

    /// Writes the preset to a file others can open.
    pub fn save_opened(&mut self, cx: &mut Context<Self>) {
        let Some(package) = self.opened_package() else {
            return;
        };
        let file = format!("{}.yap-preset.json", package.preset_name());
        let answer = cx.prompt_for_new_path(&documents(), Some(&file));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut path))) = answer.await else {
                return;
            };
            if path.extension().is_none() {
                path.set_extension("json");
            }
            let written = std::fs::write(&path, package.to_text());
            let _ = this.update(cx, |this, cx| {
                this.say(match written {
                    Ok(()) => format!("Saved {}", file_name(&path)),
                    Err(error) => format!("Couldn't write {}: {error}", file_name(&path)),
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub fn choose_package(&mut self, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = answer.await {
                let _ = this.update(cx, |this, cx| {
                    this.open_package(&paths);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Shows what is in a file before anything is done with it.
    pub fn open_package(&mut self, paths: &[PathBuf]) {
        self.show_tab(MainTab::Community);
        let Some(path) = paths.first() else {
            return;
        };
        let package = match read_package(path) {
            Ok(package) => package,
            Err(problem) => {
                return self.say(format!("{} can't be opened. {problem}", file_name(path)));
            }
        };
        let Some(community) = &mut self.community else {
            return;
        };
        community.question = None;
        community.open = Some(Opened {
            card: card_of(&package),
            package: Some(package),
            problem: None,
            from_file: true,
            added: None,
            at: Instant::now(),
        });
    }

    // ---- Sharing ----

    /// Takes a name. The demo asks for nothing else.
    pub fn join_community(&mut self, cx: &mut Context<Self>) {
        if !self.community_can() {
            return;
        }
        self.edit = None;
        let Some(community) = self.community.as_mut().filter(|c| !c.busy) else {
            return;
        };
        community.busy = true;
        if community.nameless {
            return self.take_name(cx);
        }
        let request = Request::new(Method::Post, "/v1/session");
        self.ask_community(request, cx, |this, answer: Result<Value, String>, cx| {
            this.take_session(answer);
            if this.community.as_ref().is_some_and(|c| c.nameless) {
                this.take_name(cx);
            }
        });
    }

    fn take_name(&mut self, cx: &mut Context<Self>) {
        let Some(community) = &mut self.community else {
            return;
        };
        community.busy = true;
        let body = json!({ "handle": community.handle_draft.trim() });
        let request = Request::new(Method::Put, "/v1/me").body(&body);
        self.ask_community(request, cx, |this, answer: Result<Value, String>, cx| {
            this.take_handle(answer, cx);
        });
    }

    fn take_handle(&mut self, answer: Result<Value, String>, cx: &mut Context<Self>) {
        let Some(community) = &mut self.community else {
            return;
        };
        community.busy = false;
        match answer {
            Ok(me) => {
                community.handle = me["handle"].as_str().map(str::to_owned);
                community.nameless = community.handle.is_none();
                community.form.problem = None;
                self.load_mine(cx);
            }
            Err(problem) => community.form.problem = Some(problem),
        }
    }

    fn take_session(&mut self, answer: Result<Value, String>) {
        let Some(community) = &mut self.community else {
            return;
        };
        community.busy = false;
        match answer {
            Ok(session) => {
                let token = session["token"].as_str().map(str::to_owned);
                community.client.set_token(token);
                community.handle = session["handle"].as_str().map(str::to_owned);
                community.nameless = community.handle.is_none();
                community.form.problem = None;
            }
            Err(problem) => community.form.problem = Some(problem),
        }
    }

    /// Sends the user to their browser to sign in, and waits for them there.
    pub fn sign_in(&mut self, cx: &mut Context<Self>) {
        if !self.community_can() {
            return;
        }
        let Some(community) = self.community.as_mut().filter(|c| !c.busy) else {
            return;
        };
        let Backend::Http(address) = &community.client.backend else {
            return;
        };
        let Some(sign_in) = SignIn::begin(address) else {
            return self.say("Signing in can't start on this PC.");
        };
        community.busy = true;
        community.form.problem = None;
        community.signing_in = Some(sign_in.over.clone());
        open_browser(&sign_in.url, cx);
        let work = cx
            .background_executor()
            .spawn(async move { sign_in.finish() });
        cx.spawn(async move |this, cx| {
            let answer = work.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(community) = &mut this.community {
                    community.signing_in = None;
                    community.busy = false;
                }
                if let Some(answer) = answer {
                    this.hear_community(&answer, false);
                    this.take_session(answer.read());
                    this.load_mine(cx);
                    // Back from the browser, to where it goes on.
                    cx.activate(true);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn give_up_sign_in(&mut self) {
        if let Some(over) = self.community.as_mut().and_then(|c| c.signing_in.take()) {
            over.store(true, Ordering::Relaxed);
        }
    }

    /// Finds out who the session from the last time is of.
    pub fn who_am_i(&mut self, cx: &mut Context<Self>) {
        let Some(community) = self.community.as_mut().filter(|c| !c.busy) else {
            return;
        };
        if community.handle.is_some()
            || !community.client.is_signed_in()
            || community.client.rest.is_on()
        {
            return;
        }
        community.busy = true;
        self.ask_community(
            Request::new(Method::Get, "/v1/me"),
            cx,
            |this, answer, cx| this.take_handle(answer, cx),
        );
    }

    fn signed_out(&mut self) {
        if let Some(community) = &mut self.community {
            community.client.set_token(None);
            community.nameless = false;
            community.handle = None;
            community.handle_draft.clear();
            community.mine = None;
            community.open = None;
            community.question = None;
            community.form = Form::new();
            community.asked = None;
        }
    }

    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        let request = Request::new(Method::Delete, "/v1/session");
        self.ask_community(request, cx, |this, answer: Result<Value, String>, cx| {
            let client = this.community.as_ref().map(|c| &c.client);
            let page = client.zip(answer.ok()).and_then(|(c, a)| c.end_page(&a));
            this.signed_out();
            if let Some(page) = page {
                open_browser(&page, cx);
            }
        });
    }

    pub fn delete_account(&mut self, cx: &mut Context<Self>) {
        let request = Request::new(Method::Delete, "/v1/me");
        self.ask_community(
            request,
            cx,
            |this, answer: Result<Value, String>, _| match answer {
                Ok(_) => {
                    this.signed_out();
                    this.say("Your name and everything you shared is gone.");
                }
                Err(problem) => this.say(problem),
            },
        );
    }

    fn load_mine(&mut self, cx: &mut Context<Self>) {
        if !self.community.as_ref().is_some_and(|c| c.handle.is_some()) {
            return;
        }
        let request = Request::new(Method::Get, "/v1/me/presets");
        self.ask_community(request, cx, |this, answer: Result<Page, String>, _| match (
            answer,
            &mut this.community,
        ) {
            (Ok(page), Some(community)) => community.mine = Some(page.presets),
            (Err(problem), _) => this.say(problem),
            _ => {}
        });
    }

    fn start_form(&mut self, cx: &mut Context<Self>) {
        let Some(community) = &mut self.community else {
            return;
        };
        // What was typed stays, but the effects may have changed since.
        let source = community.form.source.clone();
        community.form.problem = None;
        self.share_from(source, cx);
    }

    /// Changes a preset that is already shared.
    pub fn edit_opened(&mut self, cx: &mut Context<Self>) {
        let Some(package) = self.opened_package() else {
            return;
        };
        let Some(community) = &mut self.community else {
            return;
        };
        let card = community.open.take().map(|open| open.card);
        community.form = Form {
            live: card.as_ref().is_some_and(|c| c.status == Status::Live),
            editing: card.map(|card| card.id),
            source: Source::Kept,
            package,
            mine: true,
            ..Form::new()
        };
        community.place = Place::Share;
        self.start_form(cx);
    }

    pub fn new_form(&mut self, cx: &mut Context<Self>) {
        if let Some(community) = &mut self.community {
            community.form = Form::new();
        }
        self.start_form(cx);
    }

    /// Fills the form with the effects of one of the user's chains.
    pub fn share_from(&mut self, source: Source, cx: &mut Context<Self>) {
        match &source {
            Source::Kept => {}
            Source::Mic => {
                let title = self.preset.clone();
                let effects = json!(self.mic_chain.effects);
                self.take_effects(&effects, title);
            }
            Source::Preset(name) => {
                let title = name.clone();
                self.ask_engine(
                    "presets.export",
                    json!({ "name": name }),
                    cx,
                    move |this, value, _| {
                        let document = value["json"].as_str().unwrap_or_default();
                        let preset: Value = serde_json::from_str(document).unwrap_or_default();
                        this.take_effects(&preset["chain"]["effects"], Some(title));
                    },
                );
            }
        }
        if let Some(community) = &mut self.community {
            community.form.source = source;
        }
    }

    fn take_effects(&mut self, effects: &Value, title: Option<String>) {
        let Some(community) = &mut self.community else {
            return;
        };
        let version = |class: &str| {
            let same = |entry: &&PluginEntry| entry.class_id.eq_ignore_ascii_case(class);
            community
                .own
                .iter()
                .find(same)
                .map(|entry| entry.version.clone())
        };
        let effects = effects.as_array().map(Vec::as_slice).unwrap_or_default();
        let form = &mut community.form;
        form.package.effects = shareable(effects, version);
        form.problem = None;
        if form.package.title.is_empty() {
            form.package.title = title.unwrap_or_default().chars().take(MOST_TITLE).collect();
        }
    }

    pub fn toggle_tag(&mut self, tag: &str) {
        let Some(community) = &mut self.community else {
            return;
        };
        let tags = &mut community.form.package.tags;
        match tags.iter().position(|t| t == tag) {
            Some(at) => {
                tags.remove(at);
            }
            None if tags.len() < MOST_TAGS => tags.push(tag.into()),
            None => self.say(format!("Up to {MOST_TAGS} tags.")),
        }
    }

    /// Saves the form as a draft, and publishes it when asked to.
    pub fn send_form(&mut self, publish: bool, cx: &mut Context<Self>) {
        self.edit = None;
        let Some(community) = self.community.as_mut().filter(|c| !c.busy) else {
            return;
        };
        let form = &mut community.form;
        let mut package = form.package.clone();
        package.title = package.title.trim().into();
        package.about = package.about.trim().into();
        package.creator = community.handle.clone().unwrap_or_default();
        form.problem = package.check().err();
        if form.problem.is_none() && publish && !form.mine {
            form.problem = Some("Say that it is yours to share first.".into());
        }
        if form.problem.is_some() {
            return;
        }
        community.busy = true;
        let request = match &form.editing {
            Some(id) => Request::new(Method::Put, format!("/v1/presets/{id}")),
            None => Request::new(Method::Post, "/v1/presets"),
        };
        let request = request.body(&package.to_value());
        // One key for each form as it is: after a change it is another preset.
        let mut print = Sha256::new();
        print.update(&form.once);
        print.update(&request.body);
        let once: String = print.finalize()[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let request = request.once(once);
        self.ask_community(
            request,
            cx,
            move |this, answer: Result<Card, String>, cx| {
                let Some(community) = &mut this.community else {
                    return;
                };
                match answer {
                    Err(problem) => {
                        community.busy = false;
                        community.form.problem = Some(problem);
                    }
                    Ok(card) => {
                        // From here on it exists: trying again must not add another.
                        community.form.editing = Some(card.id.clone());
                        if publish && card.status == Status::Draft {
                            this.publish(card.id, cx);
                        } else {
                            this.form_sent(&card, cx);
                        }
                    }
                }
            },
        );
    }

    fn publish(&mut self, id: String, cx: &mut Context<Self>) {
        let request = Request::new(Method::Post, format!("/v1/presets/{id}/publish"))
            .body(&json!({ "mine": true }));
        self.ask_community(
            request,
            cx,
            |this, answer: Result<Card, String>, cx| match answer {
                Ok(card) => this.form_sent(&card, cx),
                Err(problem) => {
                    this.community_idle();
                    if let Some(community) = &mut this.community {
                        community.form.problem = Some(format!("It stays a draft. {problem}"));
                    }
                }
            },
        );
    }

    fn form_sent(&mut self, card: &Card, cx: &mut Context<Self>) {
        self.community_idle();
        self.say(match card.status {
            Status::Live => format!("“{}” is in the list now.", card.title),
            Status::Held => card.note.clone(),
            _ => "Saved as a draft. Only you see it.".into(),
        });
        if let Some(community) = &mut self.community {
            community.form = Form::new();
            community.asked = None;
        }
        self.show_place(Place::Mine, cx);
    }

    /// Takes the preset out of the list, or for good.
    pub fn withdraw(&mut self, for_good: bool, cx: &mut Context<Self>) {
        let Some(community) = &mut self.community else {
            return;
        };
        community.question = None;
        let Some(open) = &community.open else {
            return;
        };
        let path = format!("/v1/presets/{}", open.card.id);
        let request = if for_good {
            Request::new(Method::Delete, path)
        } else {
            Request::new(Method::Post, format!("{path}/unpublish"))
        };
        self.ask_community(
            request,
            cx,
            move |this, answer: Result<Value, String>, cx| match answer {
                Ok(_) => {
                    this.say(if for_good {
                        "It's deleted. Copies others added stay with them."
                    } else {
                        "It's a draft again. Only you see it."
                    });
                    if let Some(community) = &mut this.community {
                        community.open = None;
                        community.asked = None;
                    }
                    this.load_mine(cx);
                }
                Err(problem) => this.say(problem),
            },
        );
    }

    // ---- Typing and keys ----

    pub fn edit_community(&mut self, field: Field, window: &Window) {
        take_keyboard(window);
        let Some(community) = &self.community else {
            return;
        };
        let text = match field {
            Field::Query => &community.filter.query,
            Field::Title => &community.form.package.title,
            Field::About => &community.form.package.about,
            Field::Handle => &community.handle_draft,
        };
        self.edit = Some(Edit {
            target: EditTarget::Community(field),
            text: text.clone(),
            selected: false,
        });
    }

    /// Takes over what is typed, as it is typed.
    pub fn community_typed(&mut self, field: Field, typed: &str) {
        let mut text: String = typed.chars().take(field.most()).collect();
        if field == Field::Handle {
            text = text.to_lowercase().replace(' ', "-");
        }
        if let Some(edit) = &mut self.edit {
            edit.text.clone_from(&text);
        }
        let Some(community) = &mut self.community else {
            return;
        };
        match field {
            Field::Query => {
                community.filter.query = text;
                community.typed = Instant::now();
            }
            Field::Title => community.form.package.title = text,
            Field::About => community.form.package.about = text,
            Field::Handle => {
                community.handle_draft = text;
                community.form.problem = None;
            }
        }
    }

    /// Moves to the next or previous thing that can be used.
    fn community_tab(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.edit = None;
        let Some(community) = &mut self.community else {
            return;
        };
        let stops = community.stops.borrow();
        if stops.is_empty() {
            return;
        }
        let at = community.focus.as_ref();
        let at = at.and_then(|key| stops.iter().position(|stop| stop.key == *key));
        let next = match (at, back) {
            (Some(0) | None, true) => stops.len() - 1,
            (Some(at), true) => at - 1,
            (Some(at), false) => (at + 1) % stops.len(),
            (None, false) => 0,
        };
        let stop = &stops[next];
        community.focus = Some(stop.key.clone());
        community.reveal.set(true);
        let act = stop.field.then(|| stop.act.clone());
        drop(stops);
        if let Some(act) = act {
            act(self, window, cx);
        }
    }

    fn focus_grid(&mut self) {
        self.edit = None;
        if let Some(community) = &mut self.community
            && !community.page.presets.is_empty()
        {
            community.focus = Some(GRID.into());
        }
    }

    /// Uses a key on the page. Whether it was for it.
    pub fn on_community_key(
        &mut self,
        key: &str,
        shift: bool,
        control: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let covered = self.menu.is_some()
            || self.search.is_some()
            || self.guide.is_some()
            || self.theme_store.is_some()
            || self.autoeq_picker.is_some()
            || self.device_page.is_some()
            || self.theme_editor.is_some()
            || self.link_page.is_some();
        if !self.community_shown() || covered {
            return false;
        }
        if key == "tab" {
            self.community_tab(shift, window, cx);
            return true;
        }
        if control && key == "f" {
            self.show_place(Place::Browse, cx);
            self.edit_community(Field::Query, window);
            return true;
        }
        // Such as Ctrl+1 for the first page.
        if control && self.edit.is_none() {
            return false;
        }
        let typing = match self.edit.as_ref().map(|edit| &edit.target) {
            Some(EditTarget::Community(field)) => Some(*field),
            Some(_) => return false,
            None => None,
        };
        if let Some(field) = typing {
            match (field, key) {
                (Field::Query, "enter" | "down") => self.focus_grid(),
                (Field::Handle, "enter") => self.join_community(cx),
                (_, "enter") => self.community_tab(false, window, cx),
                _ => return false,
            }
            return true;
        }
        let Some(community) = &mut self.community else {
            return true;
        };
        let focus = community.focus.clone();
        if focus.as_deref() == Some(GRID) {
            let (count, columns) = (community.page.presets.len(), community.columns.get());
            let last = count.saturating_sub(1);
            let index = community.index;
            let next = match key {
                "left" => index.saturating_sub(1),
                "right" => (index + 1).min(last),
                "up" => index.checked_sub(columns).unwrap_or(index),
                "down" => (index + columns).min(last),
                "home" => 0,
                "end" => last,
                "pageup" => index.saturating_sub(columns * 3),
                "pagedown" => (index + columns * 3).min(last),
                "enter" | "space" => {
                    if let Some(card) = community.page.presets.get(index).cloned() {
                        self.open_card(card, cx);
                    }
                    return true;
                }
                _ => return true,
            };
            community.index = next;
            community
                .scroll
                .scroll_to_item(next / columns.max(1), ScrollStrategy::Nearest);
            return true;
        }
        if matches!(key, "down" | "right") && focus.is_none() {
            self.focus_grid();
        } else if matches!(key, "enter" | "space") {
            let act = {
                let stops = community.stops.borrow();
                let stop = stops.iter().find(|stop| Some(&stop.key) == focus.as_ref());
                stop.map(|stop| stop.act.clone())
            };
            if let Some(act) = act {
                act(self, window, cx);
            }
        }
        true
    }

    // ---- Menus ----

    pub fn community_items(&self, kind: &MenuKind) -> Vec<Item> {
        let Some(community) = &self.community else {
            return Vec::new();
        };
        let act = |action| Action::Community(action);
        let filter = &community.filter;
        match kind {
            MenuKind::CommunityView => {
                let sorts = SORTS.iter().enumerate().map(|(index, (_, name))| {
                    item("Sort by", *name, act(CommunityAction::Sort(index)))
                        .checked(filter.sort == index)
                });
                let plugins = [
                    (None, "Everything"),
                    (Some(false), "Only yap's own effects"),
                    (Some(true), "With other plugins"),
                ];
                let plugins = plugins.into_iter().map(|(plugins, name)| {
                    item("Show", name, act(CommunityAction::Plugins(plugins)))
                        .checked(filter.plugins == plugins)
                });
                sorts.chain(plugins).collect()
            }
            MenuKind::CommunityTag => std::iter::once(None)
                .chain(TAGS.map(Some))
                .map(|tag| {
                    item("", tag.unwrap_or("Any tag"), act(CommunityAction::Tag(tag)))
                        .checked(filter.tag == tag)
                })
                .collect(),
            _ => {
                let now = &community.form.source;
                let kept = community
                    .form
                    .editing
                    .is_some()
                    .then_some((Source::Kept, "Keep its effects"));
                let own = self
                    .presets
                    .iter()
                    .map(|name| (Source::Preset(name.clone()), name.as_str()));
                kept.into_iter()
                    .chain([(Source::Mic, "What's on my mic now")])
                    .map(|entry| ("", entry))
                    .chain(own.map(|entry| ("Your presets", entry)))
                    .map(|(section, (source, name))| {
                        item(section, name, act(CommunityAction::Source(source.clone())))
                            .checked(*now == source)
                    })
                    .collect()
            }
        }
    }

    pub fn run_community(
        &mut self,
        action: CommunityAction,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            CommunityAction::Open => {
                take_keyboard(window);
                self.show_tab(MainTab::Community);
            }
            CommunityAction::Sort(sort) => self.filter_community(|filter| filter.sort = sort),
            CommunityAction::Plugins(plugins) => {
                self.filter_community(|filter| filter.plugins = plugins);
            }
            CommunityAction::Tag(tag) => self.filter_community(|filter| filter.tag = tag),
            CommunityAction::Source(source) => self.share_from(source, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now_ms() -> u64 {
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        time.unwrap().as_millis() as u64
    }

    #[test]
    fn only_shared_presets_open_on_the_page() {
        let shared = json!({ "format": "yap.community-preset", "version": 1 }).to_string();
        assert!(is_package(&shared));
        assert!(is_package(&format!("\u{feff}{shared}")));
        assert!(!is_package(r#"{"version":1,"name":"Voice","chain":{}}"#));
        assert!(!is_package("nonsense"));
        assert!(!is_package(&format!("{shared}{}", " ".repeat(MOST_BYTES))));
    }

    #[test]
    fn a_large_file_is_not_read_whole() {
        let folder = std::env::temp_dir().join(format!("yap-community-{}", new_id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("large.json");
        std::fs::write(&path, " ".repeat(MOST_BYTES * 4)).unwrap();
        assert!(read_package(&path).is_err());
        std::fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();
        assert!(read_package(&path).is_err());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_filter_becomes_a_request_the_service_takes() {
        let mut service = yap_community::demo::service(now_ms());
        let filter = Filter {
            query: "  voice ".into(),
            plugins: Some(false),
            sort: 2,
            ..Filter::default()
        };
        assert!(filter.is_narrow());
        let answer = service.handle(&filter.request(None), now_ms());
        let page: Page = answer.read().unwrap();
        assert!(!page.presets.is_empty());
        assert!(page.presets.iter().all(|card| card.needs.is_empty()));
        let more = service.handle(&filter.request(page.next.as_deref()), now_ms());
        assert!(more.read::<Page>().is_ok());
    }

    /// The effects of every demo preset, as this app reads them, are the ones
    /// that were sent.
    #[test]
    fn the_app_reads_every_effect_of_the_demo() {
        use crate::chain_types::ChainConfig;
        let mut service = yap_community::demo::service(now_ms());
        for id in 1..=200 {
            let request = Request::new(Method::Get, format!("/v1/presets/p{id}"));
            let value: Value = service
                .handle(&request, now_ms() + id * 1000)
                .read()
                .unwrap();
            let package = Package::from_value(value["package"].clone()).unwrap();
            let (preset, _) = package.to_preset("x", |_| Some("C:\\a.vst3".into()));
            let chain: ChainConfig = serde_json::from_value(preset["chain"].clone()).unwrap();
            assert_eq!(chain.effects.len(), package.effects.len());
        }
    }
}
