//! The service's API and its rules, kept in memory: what the demo and the tests
//! talk to. The real one is in community-api and answers the same requests in
//! the same way; community/tests/contract.rs asks both the same questions.
//!
//! The app only ever sends a [`Request`] and reads a [`Response`], both as a
//! web server would have them. docs/COMMUNITY-PRESETS.md has the contract.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::package::{MOST_BYTES, Package, Plugin, TAGS};
use crate::rules::{check_handle, looks_odd, words};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Delete,
}

#[derive(Debug, Clone)]
pub struct Request {
    pub method: Method,
    /// Such as `/v1/presets/p12`.
    pub path: String,
    pub query: Vec<(&'static str, String)>,
    /// What signing in gave.
    pub token: Option<String>,
    /// The same for each try of one thing that must not happen twice.
    pub once: Option<String>,
    pub body: String,
}

impl Request {
    pub fn new(method: Method, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            query: Vec::new(),
            token: None,
            once: None,
            body: String::new(),
        }
    }

    pub fn with(mut self, key: &'static str, value: impl Into<String>) -> Self {
        self.query.push((key, value.into()));
        self
    }

    pub fn body(mut self, body: &Value) -> Self {
        self.body = body.to_string();
        self
    }

    pub fn token(mut self, token: Option<&str>) -> Self {
        self.token = token.map(str::to_owned);
        self
    }

    pub fn once(mut self, key: impl Into<String>) -> Self {
        self.once = Some(key.into());
        self
    }

    fn asked(&self, key: &str) -> Option<&str> {
        let found = self.query.iter().find(|(name, _)| *name == key)?;
        Some(found.1.as_str()).filter(|value| !value.is_empty())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub status: u16,
    pub body: Value,
    /// How many seconds to leave the service alone, if it said so.
    pub wait: Option<u64>,
}

impl Response {
    /// The body, or what went wrong in words for the user.
    pub fn read<T: serde::de::DeserializeOwned>(self) -> Result<T, String> {
        if self.status >= 400 {
            let says = self.body["error"].as_str();
            return Err(says.unwrap_or("That didn't work.").to_owned());
        }
        serde_json::from_value(self.body).map_err(|_| "The answer can't be read.".into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    /// Only its creator sees it.
    Draft,
    Live,
    /// Waits for a person to look at it; only its creator sees it.
    Held,
    /// Taken down by a moderator.
    Removed,
}

/// Why someone reports a preset.
pub const REASONS: [(&str, &str); 5] = [
    ("stolen", "It's someone else's work"),
    ("offensive", "Offensive name or text"),
    ("loud", "Painfully loud or broken"),
    ("spam", "Spam or an ad"),
    ("other", "Something else"),
];

/// A preset as lists have it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    pub id: String,
    pub title: String,
    pub about: String,
    pub tags: Vec<String>,
    pub creator: String,
    pub license: crate::package::License,
    /// Its effects, in order.
    pub effects: Vec<String>,
    pub needs: Vec<Need>,
    /// What it does to the tone; see [`Package::tone`].
    pub tone: Vec<i8>,
    /// How many people added it.
    pub adds: u64,
    /// In milliseconds since 1970.
    pub updated: u64,
    pub revision: u32,
    pub status: Status,
    /// Why it is held or removed, for its creator.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Need {
    #[serde(flatten)]
    pub plugin: Plugin,
    /// Name and vendor are from the service's own list, not from the creator.
    pub verified: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Page {
    pub presets: Vec<Card>,
    /// How many there are in all, as far as they were counted. Only the first
    /// page says it.
    #[serde(default)]
    pub total: usize,
    /// There may be more than that.
    #[serde(default)]
    pub more: bool,
    /// Asks for the ones after these. A page can be short, or even empty, and
    /// still have more after it.
    pub next: Option<String>,
}

/// How far presets are counted.
const COUNTED: usize = 300;

/// How the list is ordered.
pub const SORTS: [(&str, &str); 3] = [("popular", "Popular"), ("new", "Newest"), ("name", "Name")];

struct Record {
    package: Package,
    owner: String,
    status: Status,
    note: String,
    adds: u64,
    updated: u64,
    revision: u32,
    fingerprint: String,
    /// What a search looks through.
    words: Vec<String>,
    reports: BTreeMap<String, String>,
    /// Who added it; each person counts once.
    added: HashSet<String>,
}

#[derive(Default)]
struct Account {
    moderator: bool,
    banned: bool,
}

/// What a person may do how often: the most, and in how many milliseconds.
const HOUR: u64 = 3_600_000;
const LIMITS: [(&str, u32, u64); 5] = [
    ("read", 600, 60_000),
    ("write", 60, HOUR),
    ("publish", 10, 24 * HOUR),
    ("report", 20, 24 * HOUR),
    ("join", 10, HOUR),
];
/// How many presets one person can have.
const MOST_OWN: usize = 50;
const MOST_PAGE: usize = 60;
/// This many people reporting a preset hide it until someone looks.
const HIDE_AT: usize = 3;
#[derive(Default)]
pub struct Service {
    presets: BTreeMap<u64, Record>,
    accounts: HashMap<String, Account>,
    /// Who is signed in, once they have a name.
    sessions: HashMap<String, Option<String>>,
    /// Presets by who made them and the key they were made with.
    made: HashMap<(String, String), (String, String)>,
    /// Handles of deleted accounts, so nobody else can become them.
    retired: HashSet<String>,
    /// Plugins the service knows by class ID.
    plugins: HashMap<String, Plugin>,
    used: HashMap<(String, &'static str), (u64, u32)>,
    last: u64,
    tokens: u64,
}

type Answer = Result<Value, (u16, String)>;

fn no(status: u16, says: impl Into<String>) -> (u16, String) {
    (status, says.into())
}

fn number(id: &str) -> Option<u64> {
    id.strip_prefix('p')?.parse().ok()
}

impl Service {
    /// Puts a preset in as if it had been there all along.
    pub fn seed(&mut self, owner: &str, package: Package, adds: u64, updated: u64) -> String {
        self.accounts.entry(owner.into()).or_default();
        self.insert(owner, package, Status::Live, adds, updated)
    }

    pub fn know(&mut self, plugin: Plugin) {
        self.plugins.insert(plugin.class_id.to_uppercase(), plugin);
    }

    pub fn make_moderator(&mut self, handle: &str) {
        self.accounts.entry(handle.into()).or_default().moderator = true;
    }

    fn insert(
        &mut self,
        owner: &str,
        package: Package,
        status: Status,
        adds: u64,
        updated: u64,
    ) -> String {
        self.last += 1;
        let record = Record {
            words: self.words(&package, owner),
            fingerprint: package.fingerprint(),
            package,
            owner: owner.into(),
            status,
            note: String::new(),
            adds,
            updated,
            revision: 1,
            reports: BTreeMap::new(),
            added: HashSet::new(),
        };
        self.presets.insert(self.last, record);
        format!("p{}", self.last)
    }

    fn words(&self, package: &Package, owner: &str) -> Vec<String> {
        let plugins: Vec<String> = package
            .plugins()
            .iter()
            .map(|p| self.need(p.clone()).plugin)
            .map(|p| format!("{} {}", p.name, p.vendor))
            .collect();
        let (tags, kinds) = (package.tags.join(" "), package.kinds().join(" "));
        let owner = owner.to_owned();
        let all = [
            &package.title,
            &owner,
            &package.about,
            &tags,
            &kinds,
            &plugins.join(" "),
        ];
        words(&all.map(String::as_str).join(" "))
    }

    fn need(&self, plugin: Plugin) -> Need {
        match self.plugins.get(&plugin.class_id.to_uppercase()) {
            Some(known) => Need {
                plugin: Plugin {
                    version: plugin.version,
                    ..known.clone()
                },
                verified: true,
            },
            None => Need {
                plugin,
                verified: false,
            },
        }
    }

    fn card(&self, id: u64, record: &Record) -> Card {
        let package = &record.package;
        Card {
            id: format!("p{id}"),
            title: package.title.clone(),
            about: package.about.clone(),
            tags: package.tags.clone(),
            creator: record.owner.clone(),
            license: package.license,
            effects: package.kinds().into_iter().map(str::to_owned).collect(),
            needs: package
                .plugins()
                .into_iter()
                .map(|p| self.need(p))
                .collect(),
            tone: package.tone(),
            adds: record.adds,
            updated: record.updated,
            revision: record.revision,
            status: record.status,
            note: record.note.clone(),
        }
    }

    /// Answers one request at `now`, in milliseconds since 1970.
    pub fn handle(&mut self, request: &Request, now: u64) -> Response {
        match self.answer(request, now) {
            Ok(body) => Response {
                status: 200,
                body,
                wait: None,
            },
            Err((status, says)) => Response {
                status,
                body: json!({ "error": says }),
                wait: (status == 429).then_some(60),
            },
        }
    }

    fn limit(&mut self, who: &str, what: &'static str, now: u64) -> Result<(), (u16, String)> {
        let (_, most, time) = LIMITS.iter().find(|l| l.0 == what).expect("a limit");
        let used = self.used.entry((who.to_owned(), what)).or_insert((now, 0));
        if now.saturating_sub(used.0) >= *time {
            *used = (now, 0);
        }
        if used.1 >= *most {
            return Err(no(429, "That was a lot at once. Try again later."));
        }
        used.1 += 1;
        Ok(())
    }

    fn answer(&mut self, request: &Request, now: u64) -> Answer {
        if request.body.len() > MOST_BYTES + 1024 {
            return Err(no(413, "That is too large."));
        }
        let list = request.method == Method::Get && request.path == "/v1/presets";
        let session = match &request.token {
            None => None,
            // Lists are the same for everyone.
            Some(_) if list => None,
            Some(token) => {
                let session = self.sessions.get(token).cloned();
                Some(session.ok_or_else(|| no(401, "Sign in again."))?)
            }
        };
        let me = session.clone().flatten();
        let who = me.clone().unwrap_or_else(|| "guest".into());
        self.limit(&who, "read", now)?;
        let signed = |me: &Option<String>| {
            me.clone().ok_or_else(|| match session {
                Some(_) => no(403, "Pick a name first."),
                None => no(401, "Sign in first."),
            })
        };
        let path: Vec<&str> = request.path.trim_matches('/').split('/').collect();
        match (request.method, path.as_slice()) {
            (Method::Get, ["v1", "presets"]) => self.list(request),
            (Method::Get, ["v1", "presets", id]) => {
                let (id, record) = self.visible(id, me.as_deref())?;
                let card = self.card(id, record);
                Ok(json!({ "card": card, "package": record.package.to_value() }))
            }
            (Method::Post, ["v1", "presets", id, "adds"]) => {
                let (id, _) = self.visible(id, me.as_deref())?;
                let record = self.presets.get_mut(&id).expect("just found");
                // Guests don't count: nothing tells one from another.
                if let Some(me) = me
                    && me != record.owner
                    && record.status == Status::Live
                    && record.added.insert(me)
                {
                    record.adds += 1;
                }
                Ok(json!({ "adds": record.adds }))
            }
            (Method::Post, ["v1", "session"]) => self.enter(now),
            (Method::Get, ["v1", "me"]) => match session {
                Some(handle) => Ok(json!({ "handle": handle })),
                None => Err(no(401, "Sign in first.")),
            },
            (Method::Put, ["v1", "me"]) => match (&request.token, session) {
                (Some(token), Some(None)) => self.join(&token.clone(), request),
                (_, Some(Some(_))) => Err(no(409, "You have a name already.")),
                _ => Err(no(401, "Sign in first.")),
            },
            (Method::Delete, ["v1", "session"]) => {
                if let Some(token) = &request.token {
                    self.sessions.remove(token);
                }
                Ok(json!({}))
            }
            (Method::Get, ["v1", "me", "presets"]) => {
                let me = signed(&me)?;
                let own = self.presets.iter().rev().filter(|(_, r)| r.owner == me);
                let cards: Vec<Card> = own.map(|(id, r)| self.card(*id, r)).collect();
                Ok(json!({ "total": cards.len(), "presets": cards, "next": null }))
            }
            (Method::Delete, ["v1", "me"]) => {
                match (session, &request.token) {
                    (Some(Some(me)), _) => self.forget(&me),
                    (Some(None), Some(token)) => _ = self.sessions.remove(token),
                    _ => return Err(no(401, "Sign in first.")),
                }
                Ok(json!({}))
            }
            (Method::Post, ["v1", "presets"]) => {
                let me = signed(&me)?;
                self.limit(&me, "write", now)?;
                let package = self.package(request, &me)?;
                let once = request.once.clone().map(|key| (me.clone(), key));
                if let Some((id, body)) = once.as_ref().and_then(|once| self.made.get(once)) {
                    if *body != request.body {
                        return Err(no(409, "That key was for another preset."));
                    }
                    return self.own_card(&id.clone());
                }
                if self.presets.values().filter(|r| r.owner == me).count() >= MOST_OWN {
                    return Err(no(409, format!("You can have up to {MOST_OWN} presets.")));
                }
                let id = self.insert(&me, package, Status::Draft, 0, now);
                if let Some(once) = once {
                    self.made.insert(once, (id.clone(), request.body.clone()));
                }
                self.own_card(&id)
            }
            (Method::Put, ["v1", "presets", id]) => {
                let me = signed(&me)?;
                self.limit(&me, "write", now)?;
                let number = self.owned(id, &me)?;
                let package = self.package(request, &me)?;
                let words = self.words(&package, &me);
                let live = self.presets[&number].status == Status::Live;
                if live {
                    self.no_double(&package, number)?;
                }
                let held = live && looks_odd(&package);
                let record = self.presets.get_mut(&number).expect("just found");
                record.fingerprint = package.fingerprint();
                record.package = package;
                record.words = words;
                record.updated = now;
                record.revision += 1;
                if held {
                    hold(record, "Someone will look at the text first.");
                }
                self.own_card(id)
            }
            (Method::Post, ["v1", "presets", id, "publish"]) => {
                let me = signed(&me)?;
                let number = self.owned(id, &me)?;
                self.publish(request, number, &me, now)?;
                self.own_card(id)
            }
            (Method::Post, ["v1", "presets", id, "unpublish"]) => {
                let me = signed(&me)?;
                let number = self.owned(id, &me)?;
                let record = self.presets.get_mut(&number).expect("just found");
                // Hiding one must not get it past a look at it.
                if record.status == Status::Live {
                    record.status = Status::Draft;
                }
                self.own_card(id)
            }
            (Method::Delete, ["v1", "presets", id]) => {
                let me = signed(&me)?;
                let number = self.owned(id, &me)?;
                self.presets.remove(&number);
                self.made.retain(|_, (made, _)| made != id);
                Ok(json!({}))
            }
            (Method::Post, ["v1", "presets", id, "reports"]) => {
                let me = signed(&me)?;
                self.limit(&me, "report", now)?;
                self.report(request, id, &me)
            }
            (Method::Get, ["v1", "moderation"]) => {
                self.moderator(&signed(&me)?)?;
                let waits = |r: &&Record| r.status == Status::Held || !r.reports.is_empty();
                let waiting = self.presets.iter().filter(|(_, r)| waits(r));
                let list: Vec<Value> = waiting
                    .map(|(id, r)| {
                        let mut reports = BTreeMap::<&str, usize>::new();
                        for reason in r.reports.values() {
                            *reports.entry(reason).or_default() += 1;
                        }
                        json!({ "card": self.card(*id, r), "reports": reports })
                    })
                    .collect();
                Ok(json!({ "waiting": list }))
            }
            (Method::Post, ["v1", "moderation", id]) => {
                self.moderator(&signed(&me)?)?;
                self.decide(request, id)
            }
            _ => Err(no(404, "There is nothing there.")),
        }
    }

    fn own_card(&self, id: &str) -> Answer {
        let number = number(id).ok_or_else(|| no(404, "It isn't there any more."))?;
        Ok(json!(self.card(number, &self.presets[&number])))
    }

    fn list(&self, request: &Request) -> Answer {
        let query = request.asked("q").unwrap_or_default();
        if query.len() > 200 {
            return Err(no(400, "That is too long to look for."));
        }
        let wanted = words(query);
        let tag = request.asked("tag");
        if tag.is_some_and(|tag| !TAGS.contains(&tag)) {
            return Err(no(400, "There is no such tag."));
        }
        let plugins = match request.asked("plugins") {
            None => None,
            Some("none") => Some(false),
            Some("some") => Some(true),
            Some(_) => return Err(no(400, "plugins is none or some")),
        };
        let creator = request.asked("creator");
        let sort = request.asked("sort").unwrap_or("popular");
        let limit = request.asked("limit").map_or(Some(30), |n| n.parse().ok());
        let limit: usize = limit.ok_or_else(|| no(400, "limit is a number"))?;
        if !SORTS.iter().any(|(name, _)| *name == sort) {
            return Err(no(400, "There is no such order."));
        }
        // What it is ordered by, smallest first, and the ID so no two are equal.
        let key = |id: u64, r: &Record| -> (u64, String, u64) {
            match sort {
                "new" => (u64::MAX - r.updated, String::new(), u64::MAX - id),
                "name" => (0, r.package.title.to_lowercase(), id),
                _ => (u64::MAX - r.adds, String::new(), u64::MAX - id),
            }
        };
        let after = match request.asked("cursor") {
            None => None,
            // The place in the order, not a count: presets that come and go
            // meanwhile move nothing from one page to another.
            Some(cursor) => {
                let id = cursor.rsplit(':').next().and_then(|id| id.parse().ok());
                let (first, name) = cursor.split_once(':').unwrap_or_default();
                let name = name.rsplit_once(':').map(|(name, _)| name.to_owned());
                match (first.parse::<u64>().ok(), name, id) {
                    (Some(first), Some(name), Some(id)) => Some((first, name, id)),
                    _ => return Err(no(400, "That page is not there.")),
                }
            }
        };
        let mut found: Vec<_> = self
            .presets
            .iter()
            .filter(|(_, r)| r.status == Status::Live)
            .filter(|(_, r)| tag.is_none_or(|tag| r.package.tags.iter().any(|t| t == tag)))
            .filter(|(_, r)| creator.is_none_or(|name| r.owner == name))
            .filter(|(_, r)| {
                let has = |word: &String| r.words.iter().any(|w| w.starts_with(word.as_str()));
                wanted.iter().all(has)
            })
            .filter(|(_, r)| plugins.is_none_or(|some| r.package.plugins().is_empty() != some))
            .map(|(id, r)| (key(*id, r), *id))
            .collect();
        found.sort();
        let total = found.len();
        let first = after.is_none();
        let from = after.map_or(0, |after| found.partition_point(|(key, _)| *key <= after));
        let limit = limit.clamp(1, MOST_PAGE);
        let page: Vec<_> = found[from..].iter().take(limit).collect();
        let more = from + page.len() < total;
        let next = page
            .last()
            .filter(|_| more)
            .map(|(key, _)| format!("{}:{}:{}", key.0, key.1, key.2));
        let cards: Vec<Card> = page
            .iter()
            .map(|(_, id)| self.card(*id, &self.presets[id]))
            .collect();
        let counted = if first { total.min(COUNTED) } else { 0 };
        Ok(json!({
            "presets": cards,
            "total": counted,
            "more": first && total > COUNTED,
            "next": next,
        }))
    }

    fn visible(&self, id: &str, me: Option<&str>) -> Result<(u64, &Record), (u16, String)> {
        let gone = || no(404, "It isn't there any more.");
        let id = number(id).ok_or_else(gone)?;
        let record = self.presets.get(&id).ok_or_else(gone)?;
        if record.status == Status::Live || me == Some(record.owner.as_str()) {
            Ok((id, record))
        } else {
            Err(gone())
        }
    }

    /// Someone else's is "not there", so nobody learns what others keep.
    fn owned(&self, id: &str, me: &str) -> Result<u64, (u16, String)> {
        let (id, record) = self.visible(id, Some(me))?;
        if record.owner == me {
            Ok(id)
        } else {
            Err(no(403, "It isn't yours."))
        }
    }

    fn package(&self, request: &Request, me: &str) -> Result<Package, (u16, String)> {
        let mut package = Package::parse(&request.body).map_err(|says| no(422, says))?;
        package.creator = me.to_owned();
        Ok(package)
    }

    fn no_double(&self, package: &Package, id: u64) -> Result<(), (u16, String)> {
        let print = package.fingerprint();
        let same = self
            .presets
            .iter()
            .find(|(other, r)| **other != id && r.status == Status::Live && r.fingerprint == print);
        match same {
            None => Ok(()),
            Some((_, r)) => Err(no(
                409,
                format!("“{}” by {} is the same chain.", r.package.title, r.owner),
            )),
        }
    }

    fn publish(
        &mut self,
        request: &Request,
        id: u64,
        me: &str,
        now: u64,
    ) -> Result<(), (u16, String)> {
        let body: Value = serde_json::from_str(&request.body).unwrap_or_default();
        if body["mine"] != true {
            return Err(no(422, "Say that it is yours to share first."));
        }
        let record = &self.presets[&id];
        match record.status {
            Status::Draft => {}
            Status::Live => return Ok(()),
            Status::Held => return Err(no(409, "It waits for someone to look at it.")),
            Status::Removed => return Err(no(409, "It was taken down.")),
        }
        self.no_double(&record.package, id)?;
        let odd = looks_odd(&record.package);
        self.limit(me, "publish", now)?;
        let record = self.presets.get_mut(&id).expect("just found");
        record.updated = now;
        if odd {
            hold(record, "Someone will look at the text first.");
        } else {
            record.status = Status::Live;
        }
        Ok(())
    }

    fn report(&mut self, request: &Request, id: &str, me: &str) -> Answer {
        let body: Value = serde_json::from_str(&request.body).unwrap_or_default();
        let reason = body["reason"].as_str().unwrap_or_default();
        if !REASONS.iter().any(|(name, _)| *name == reason) {
            return Err(no(422, "Pick a reason."));
        }
        let (id, record) = self.visible(id, Some(me))?;
        if record.owner == me {
            return Err(no(409, "It's your own."));
        }
        let record = self.presets.get_mut(&id).expect("just found");
        record.reports.insert(me.to_owned(), reason.to_owned());
        if record.reports.len() >= HIDE_AT {
            hold(
                record,
                "Several people reported it. Someone will look at it.",
            );
        }
        Ok(json!({}))
    }

    fn moderator(&self, me: &str) -> Result<(), (u16, String)> {
        let is = self
            .accounts
            .get(me)
            .is_some_and(|account| account.moderator);
        is.then_some(())
            .ok_or_else(|| no(404, "There is nothing there."))
    }

    fn decide(&mut self, request: &Request, id: &str) -> Answer {
        let body: Value = serde_json::from_str(&request.body).unwrap_or_default();
        let record = number(id).and_then(|id| self.presets.get_mut(&id));
        let record = record.ok_or_else(|| no(404, "It isn't there any more."))?;
        match body["action"].as_str() {
            Some("restore") => {
                record.status = Status::Live;
                record.note.clear();
                record.reports.clear();
            }
            Some("remove") => {
                record.status = Status::Removed;
                record.note = "It was taken down for breaking the rules.".into();
                record.reports.clear();
            }
            Some("ban") => {
                let owner = record.owner.clone();
                self.forget(&owner);
                let account = Account {
                    banned: true,
                    ..Default::default()
                };
                self.accounts.insert(owner, account);
            }
            _ => return Err(no(422, "restore, remove or ban")),
        }
        Ok(json!({}))
    }

    /// The demo's way in, without anyone proving who they are. The real service
    /// wants the code from a sign-in in the browser here.
    fn enter(&mut self, now: u64) -> Answer {
        self.limit("guest", "join", now)?;
        let token = self.token();
        self.sessions.insert(token.clone(), None);
        Ok(json!({ "handle": null, "token": token }))
    }

    fn token(&mut self) -> String {
        self.tokens += 1;
        format!("demo-{}", self.tokens)
    }

    /// Gives a new person a name, which then stays.
    fn join(&mut self, token: &str, request: &Request) -> Answer {
        let body: Value = serde_json::from_str(&request.body).unwrap_or_default();
        let handle = body["handle"].as_str().unwrap_or_default().to_owned();
        check_handle(&handle).map_err(|says| no(422, says))?;
        if self.accounts.contains_key(&handle) || self.retired.contains(&handle) {
            return Err(no(409, "That name is taken."));
        }
        self.accounts.insert(handle.clone(), Account::default());
        self.sessions.insert(token.into(), Some(handle.clone()));
        Ok(json!({ "handle": handle }))
    }

    /// A token for `handle`. Only good for the memory of this process; a real
    /// one has to be random.
    pub fn sign_in(&mut self, handle: &str) -> String {
        let token = self.token();
        if !self
            .accounts
            .get(handle)
            .is_some_and(|account| account.banned)
        {
            self.sessions.insert(token.clone(), Some(handle.to_owned()));
        }
        token
    }

    /// Removes a person and everything of theirs, also what they reported.
    fn forget(&mut self, handle: &str) {
        self.accounts.remove(handle);
        self.sessions
            .retain(|_, who| who.as_deref() != Some(handle));
        self.made.retain(|(who, _), _| who != handle);
        self.presets.retain(|_, record| record.owner != handle);
        for record in self.presets.values_mut() {
            record.reports.remove(handle);
        }
        self.used.retain(|(who, _), _| who != handle);
        self.retired.insert(handle.to_owned());
    }
}

fn hold(record: &mut Record, why: &str) {
    record.status = Status::Held;
    record.note = why.into();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::tests::{CLASS, package};

    const NOW: u64 = 1_800_000_000_000;

    fn chain(gain: f32) -> Value {
        package(json!([{ "kind": "gain", "gainDb": gain }]))
    }

    fn send(service: &mut Service, request: Request) -> Result<Value, String> {
        service.handle(&request, NOW).read()
    }

    fn name(token: &str, handle: &str) -> Request {
        let request = Request::new(Method::Put, "/v1/me").token(Some(token));
        request.body(&json!({ "handle": handle }))
    }

    fn join(service: &mut Service, handle: &str) -> String {
        let session = send(service, Request::new(Method::Post, "/v1/session")).unwrap();
        let token = session["token"].as_str().unwrap().to_owned();
        assert_eq!(
            send(service, name(&token, handle)).unwrap()["handle"],
            handle
        );
        token
    }

    fn post(path: &str, token: &str, body: &Value) -> Request {
        Request::new(Method::Post, path)
            .token(Some(token))
            .body(body)
    }

    fn share(service: &mut Service, token: &str, package: &Value) -> Result<String, String> {
        let draft = send(service, post("/v1/presets", token, package))?;
        let id = draft["id"].as_str().unwrap().to_owned();
        assert_eq!(draft["status"], "draft");
        let mine = json!({ "mine": true });
        send(
            service,
            post(&format!("/v1/presets/{id}/publish"), token, &mine),
        )?;
        Ok(id)
    }

    fn page(service: &mut Service, request: Request) -> Page {
        service.handle(&request, NOW).read().unwrap()
    }

    fn all() -> Request {
        Request::new(Method::Get, "/v1/presets")
    }

    #[test]
    fn a_draft_is_private_until_it_is_shared() {
        let mut service = Service::default();
        let (ann, bob) = (join(&mut service, "ann"), join(&mut service, "bob"));
        let draft = send(&mut service, post("/v1/presets", &ann, &chain(1.0))).unwrap();
        let path = format!("/v1/presets/{}", draft["id"].as_str().unwrap());
        let get = |token: Option<&str>| Request::new(Method::Get, path.as_str()).token(token);
        assert_eq!(page(&mut service, all()).total, 0);
        assert_eq!(service.handle(&get(None), NOW).status, 404);
        assert_eq!(service.handle(&get(Some(&bob)), NOW).status, 404);
        assert_eq!(service.handle(&get(Some(&ann)), NOW).status, 200);

        let publish = |body: Value| post(&format!("{path}/publish"), &ann, &body);
        assert_eq!(service.handle(&publish(json!({})), NOW).status, 422);
        assert_eq!(
            service
                .handle(&publish(json!({ "mine": true })), NOW)
                .status,
            200
        );
        assert_eq!(page(&mut service, all()).total, 1);
        assert_eq!(service.handle(&get(None), NOW).status, 200);
        assert_eq!(
            service.handle(&get(None), NOW).body["package"]["creator"],
            "ann"
        );
    }

    #[test]
    fn only_its_creator_changes_a_preset() {
        let mut service = Service::default();
        let (ann, bob) = (join(&mut service, "ann"), join(&mut service, "bob"));
        let id = share(&mut service, &ann, &chain(1.0)).unwrap();
        let path = format!("/v1/presets/{id}");
        for (method, token, status) in [
            (Method::Put, None, 401),
            (Method::Put, Some("made-up"), 401),
            (Method::Put, Some(bob.as_str()), 403),
            (Method::Delete, Some(bob.as_str()), 403),
            (Method::Put, Some(ann.as_str()), 200),
        ] {
            let request = Request::new(method, path.as_str())
                .token(token)
                .body(&chain(2.0));
            assert_eq!(service.handle(&request, NOW).status, status, "{method:?}");
        }
        let card = page(&mut service, all()).presets.remove(0);
        assert_eq!((card.revision, card.creator.as_str()), (2, "ann"));
        send(
            &mut service,
            post(&format!("{path}/unpublish"), &ann, &json!({})),
        )
        .unwrap();
        assert_eq!(page(&mut service, all()).total, 0);
        let delete = Request::new(Method::Delete, path.as_str()).token(Some(&ann));
        assert_eq!(service.handle(&delete, NOW).status, 200);
        assert_eq!(service.handle(&delete, NOW).status, 404);
    }

    #[test]
    fn the_same_chain_is_not_shared_twice() {
        let mut service = Service::default();
        let (ann, bob) = (join(&mut service, "ann"), join(&mut service, "bob"));
        let id = share(&mut service, &ann, &chain(1.0)).unwrap();
        let mut copy = chain(1.0);
        copy["title"] = json!("All mine");
        let error = share(&mut service, &bob, &copy).unwrap_err();
        assert!(
            error.contains("Night radio") && error.contains("ann"),
            "{error}"
        );
        // Changing another one into it doesn't work either, but editing its
        // own words does.
        let other = share(&mut service, &bob, &chain(5.0)).unwrap();
        let put = |id: &str, token: &str, body: &Value| {
            Request::new(Method::Put, format!("/v1/presets/{id}"))
                .token(Some(token))
                .body(body)
        };
        assert_eq!(service.handle(&put(&other, &bob, &copy), NOW).status, 409);
        assert_eq!(service.handle(&put(&id, &ann, &copy), NOW).status, 200);
    }

    #[test]
    fn reports_hide_a_preset_until_someone_looks() {
        let mut service = Service::default();
        let ann = join(&mut service, "ann");
        let id = share(&mut service, &ann, &chain(1.0)).unwrap();
        let path = format!("/v1/presets/{id}/reports");
        let stolen = json!({ "reason": "stolen" });
        assert_eq!(service.handle(&post(&path, &ann, &stolen), NOW).status, 409);
        for (index, name) in ["bob", "cat", "dan"].into_iter().enumerate() {
            let token = join(&mut service, name);
            assert_eq!(page(&mut service, all()).total, 1, "{index} reports");
            assert_eq!(
                service.handle(&post(&path, &token, &json!({})), NOW).status,
                422
            );
            // The same person counts once.
            for _ in 0..3 {
                service.handle(&post(&path, &token, &stolen), NOW);
            }
        }
        assert_eq!(page(&mut service, all()).total, 0);
        let decide = format!("/v1/moderation/{id}");
        let restore = json!({ "action": "restore" });
        assert_eq!(
            service.handle(&post(&decide, &ann, &restore), NOW).status,
            404
        );
        // Its creator can't bring it back alone.
        for step in ["unpublish", "publish"] {
            let path = format!("/v1/presets/{id}/{step}");
            service.handle(&post(&path, &ann, &json!({ "mine": true })), NOW);
        }
        assert_eq!(page(&mut service, all()).total, 0);
        service.make_moderator("eve");
        let eve = service.sign_in("eve");
        let queue = Request::new(Method::Get, "/v1/moderation").token(Some(&eve));
        let queue = send(&mut service, queue).unwrap();
        assert_eq!(queue["waiting"][0]["reports"], json!({ "stolen": 3 }));
        send(&mut service, post(&decide, &eve, &restore)).unwrap();
        assert_eq!(page(&mut service, all()).total, 1);
        send(
            &mut service,
            post(&decide, &eve, &json!({ "action": "ban" })),
        )
        .unwrap();
        assert_eq!(page(&mut service, all()).total, 0);
        assert_eq!(
            service
                .handle(&post("/v1/presets", &ann, &chain(3.0)), NOW)
                .status,
            401
        );
    }

    #[test]
    fn odd_text_waits_for_a_person() {
        let mut service = Service::default();
        let ann = join(&mut service, "ann");
        let mut odd = chain(1.0);
        odd["about"] = json!("With a keygen for the plugin");
        share(&mut service, &ann, &odd).unwrap();
        assert_eq!(page(&mut service, all()).total, 0);
        let mine = Request::new(Method::Get, "/v1/me/presets").token(Some(&ann));
        let card = page(&mut service, mine).presets.remove(0);
        assert_eq!(card.status, Status::Held);
        assert!(!card.note.is_empty());
    }

    #[test]
    fn a_deleted_account_leaves_nothing() {
        let mut service = Service::default();
        let (ann, bob) = (join(&mut service, "ann"), join(&mut service, "bob"));
        share(&mut service, &ann, &chain(1.0)).unwrap();
        let id = share(&mut service, &bob, &chain(2.0)).unwrap();
        let report = post(
            &format!("/v1/presets/{id}/reports"),
            &ann,
            &json!({ "reason": "spam" }),
        );
        send(&mut service, report).unwrap();
        let leave = Request::new(Method::Delete, "/v1/me").token(Some(&ann));
        send(&mut service, leave).unwrap();
        assert_eq!(page(&mut service, all()).total, 1);
        assert!(service.presets.values().all(|r| r.reports.is_empty()));
        assert_eq!(
            service
                .handle(&post("/v1/presets", &ann, &chain(3.0)), NOW)
                .status,
            401
        );
        // Nobody else can pose as them.
        let session = send(&mut service, Request::new(Method::Post, "/v1/session")).unwrap();
        let again = name(session["token"].as_str().unwrap(), "ann");
        assert_eq!(service.handle(&again, NOW).status, 409);
    }

    #[test]
    fn too_much_at_once_is_refused_for_a_while() {
        let mut service = Service::default();
        let ann = join(&mut service, "ann");
        for index in 0..10 {
            share(&mut service, &ann, &chain(index as f32)).unwrap();
        }
        assert!(share(&mut service, &ann, &chain(11.0)).is_err());
        assert_eq!(page(&mut service, all()).total, 10);
        let id = "/v1/presets/p11/publish";
        let request = post(id, &ann, &json!({ "mine": true }));
        assert_eq!(service.handle(&request, NOW).status, 429);
        assert_eq!(service.handle(&request, NOW + 24 * HOUR).status, 200);
        let large = Request::new(Method::Post, "/v1/presets").token(Some(&ann));
        let large = Request {
            body: " ".repeat(MOST_BYTES * 2),
            ..large
        };
        assert_eq!(service.handle(&large, NOW + 24 * HOUR).status, 413);
    }

    #[test]
    fn a_person_counts_once_and_a_guest_never() {
        let mut service = Service::default();
        let (ann, bob) = (join(&mut service, "ann"), join(&mut service, "bob"));
        let id = share(&mut service, &ann, &chain(1.0)).unwrap();
        let path = format!("/v1/presets/{id}/adds");
        for (token, adds) in [(None, 0), (Some(&ann), 0), (Some(&bob), 1), (Some(&bob), 1)] {
            let add = Request::new(Method::Post, path.as_str()).token(token.map(String::as_str));
            assert_eq!(send(&mut service, add).unwrap()["adds"], adds);
        }
    }

    #[test]
    fn trying_again_makes_no_second_preset() {
        let mut service = Service::default();
        let ann = join(&mut service, "ann");
        let make = post("/v1/presets", &ann, &chain(1.0)).once("a-key");
        let first = send(&mut service, make.clone()).unwrap();
        assert_eq!(send(&mut service, make).unwrap()["id"], first["id"]);
        let changed = post("/v1/presets", &ann, &chain(2.0)).once("a-key");
        assert_eq!(service.handle(&changed, NOW).status, 409);
        let other = post("/v1/presets", &ann, &chain(1.0)).once("another");
        assert_ne!(send(&mut service, other).unwrap()["id"], first["id"]);
    }

    #[test]
    fn pages_follow_each_other_without_a_gap() {
        let mut service = Service::default();
        for index in 0..95u64 {
            let mut value = chain(index as f32 / 10.0);
            value["title"] = json!(format!("Take: {}", index % 7));
            let package = Package::from_value(value).unwrap();
            service.seed("ann", package, index % 5, NOW + index % 9);
        }
        for (sort, _) in SORTS {
            let (mut seen, mut next) = (Vec::new(), String::new());
            let mut total = 95;
            loop {
                let request = all()
                    .with("sort", sort)
                    .with("limit", "20")
                    .with("cursor", next);
                let page = page(&mut service, request);
                assert_eq!(page.total, std::mem::take(&mut total));
                seen.extend(page.presets.into_iter().map(|card| card.id));
                // One that goes away on the way moves nothing.
                match page.next {
                    Some(cursor) => next = cursor,
                    None => break,
                }
            }
            assert_eq!(seen.len(), 95, "{sort}");
            assert_eq!(seen.iter().collect::<HashSet<_>>().len(), 95);
        }
        let bad = all().with("cursor", "x");
        assert_eq!(service.handle(&bad, NOW).status, 400);
    }

    #[test]
    fn search_and_filters_narrow_the_list() {
        let mut service = Service::default();
        let known = Plugin {
            class_id: CLASS.into(),
            name: "Air".into(),
            vendor: "Real Vendor".into(),
            version: String::new(),
        };
        service.know(known);
        service.seed("ann", Package::from_value(chain(1.0)).unwrap(), 5, NOW);
        let lying = json!({ "classId": CLASS, "name": "yap official", "vendor": "yap" });
        let mut other =
            package(json!([{ "kind": "plugin", "plugin": lying }, { "kind": "limiter" }]));
        other["title"] = json!("Glass");
        other["tags"] = json!(["bright"]);
        service.seed("bob", Package::from_value(other).unwrap(), 9, NOW);
        let mut titles = |request: Request| -> Vec<String> {
            let page = page(&mut service, request);
            page.presets.into_iter().map(|card| card.title).collect()
        };
        assert_eq!(titles(all()), ["Glass", "Night radio"]);
        assert_eq!(titles(all().with("q", "radio ANN")), ["Night radio"]);
        assert_eq!(titles(all().with("q", "limiter")), ["Glass"]);
        assert_eq!(titles(all().with("tag", "warm")), ["Night radio"]);
        assert_eq!(titles(all().with("plugins", "none")), ["Night radio"]);
        assert_eq!(titles(all().with("plugins", "some")), ["Glass"]);
        assert_eq!(titles(all().with("creator", "bob")), ["Glass"]);
        assert!(titles(all().with("q", "nothing here")).is_empty());
        // The service's own name for a plugin wins over the creator's.
        let need = page(&mut service, all()).presets.remove(0).needs.remove(0);
        assert!(need.verified);
        assert_eq!(need.plugin.name, "Air");
        assert_eq!(service.handle(&all().with("tag", "x"), NOW).status, 400);
    }
}
