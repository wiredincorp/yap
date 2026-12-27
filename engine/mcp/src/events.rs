//! Telling a subscriber that an analysis is ready, shaped like ChatGPT's MCP
//! Events: `events/list`, `events/subscribe` and `events/unsubscribe`, with
//! signed webhooks (<https://developers.openai.com/plugins/build/mcp-events.md>).
//!
//! This is the logic only. What sends a webhook is a [`Post`]; the real one is
//! in [`notify`](crate::notify), and used only by `yap-mcp serve --events`.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::IpAddr;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use url::{Host, Url};

use crate::{canonical, iso, new_id, short_hash};

pub const ANALYSIS_COMPLETED: &str = "analysis.completed";
/// How long a subscription lasts unless it is renewed.
const LASTS_S: u64 = 24 * 3600;
/// How long a callback counts as proven, so renewing doesn't ask it again.
const VERIFIED_S: u64 = 3600;
const MOST_BODY: usize = 256 * 1024;
const MOST_SUBSCRIPTIONS: usize = 16;
const ATTEMPTS: u32 = 4;

#[derive(Debug, Clone, PartialEq)]
pub struct RpcError {
    pub code: i32,
    pub message: String,
    pub data: Value,
}

fn invalid(message: impl Into<String>) -> RpcError {
    RpcError {
        code: -32602,
        message: message.into(),
        data: Value::Null,
    }
}

fn callback_error(reason: &str) -> RpcError {
    RpcError {
        code: -32015,
        message: "CallbackEndpointError".into(),
        data: json!({ "reason": reason }),
    }
}

/// A webhook on its way.
#[derive(Debug, Clone)]
pub struct Letter {
    pub url: Url,
    /// Where to connect: addresses that were checked. Looking the name up
    /// again could lead somewhere else.
    pub addresses: Vec<IpAddr>,
    pub headers: Vec<(&'static str, String)>,
    pub body: String,
}

/// Sends a webhook over HTTPS to one of its addresses, without following a
/// redirect. Returns the status and the body.
pub trait Post {
    fn look_up(&self, host: &str) -> Result<Vec<IpAddr>, String>;
    fn post(&self, letter: &Letter) -> Result<(u16, String), String>;
}

#[derive(Debug, Clone)]
struct Subscription {
    owner: String,
    url: Url,
    goal: Option<String>,
    keys: Vec<Vec<u8>>,
    until: u64,
    /// Events it has had, by ID.
    seen: HashSet<String>,
}

#[derive(Debug, Default)]
pub struct Hub {
    subscriptions: BTreeMap<String, Subscription>,
    /// Owners and callbacks that proved themselves, and until when it counts.
    verified: HashMap<(String, String), u64>,
}

/// What `events/subscribe` asks for, checked as far as that goes without a
/// network.
#[derive(Debug, Clone)]
pub struct Wanted {
    pub url: Url,
    key: Vec<u8>,
    arguments: Value,
    lasts: u64,
}

impl Wanted {
    pub fn goal(&self) -> Option<&str> {
        self.arguments["goal"].as_str()
    }
}

/// Whether an address is out on the internet, and not this PC, this network
/// or something with a special meaning.
pub fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_broadcast()
                || ip.is_documentation()
                || ip.is_multicast()
                || a == 0
                || a >= 240
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && c == 0)
                || (a == 192 && b == 88 && c == 99)
                || (a == 198 && (18..20).contains(&b)))
        }
        IpAddr::V6(ip) => {
            // Others can carry an IPv4 address to where it must not go.
            let [first, second, ..] = ip.segments();
            (0x2000..0x4000).contains(&first)
                && first != 0x2002
                && !(first == 0x3fff && second < 0x1000)
                && !(first == 0x2001 && (second < 0x0200 || second == 0x0db8))
        }
    }
}

fn read_url(text: &str) -> Result<Url, RpcError> {
    let url = Url::parse(text).map_err(|_| invalid("the callback is not a URL"))?;
    if url.scheme() != "https" {
        return Err(invalid("the callback must be https"));
    }
    if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return Err(invalid(
            "the callback must have no user, password or fragment",
        ));
    }
    if url.port().is_some() {
        return Err(invalid("the callback must use the usual port"));
    }
    // A name only: a bare address is never someone's published service.
    if !matches!(url.host(), Some(Host::Domain(_))) {
        return Err(invalid("the callback must have a host name"));
    }
    if url.as_str().len() > 2048 {
        return Err(invalid("the callback is too long"));
    }
    Ok(url)
}

/// Where it leads now. Called before every message, for names can be pointed
/// elsewhere later.
fn find(url: &Url, post: &dyn Post) -> Result<Vec<IpAddr>, RpcError> {
    let addresses = post
        .look_up(url.host_str().unwrap_or_default())
        .map_err(|_| callback_error("dns_error"))?;
    // All of them, or the one that is used could be the wrong one.
    if addresses.is_empty() || !addresses.iter().all(|ip| is_public(*ip)) {
        return Err(callback_error("forbidden_address"));
    }
    Ok(addresses)
}

/// It must prove that it wants this before it gets anything.
fn verify(id: &str, sub: &Subscription, now: u64, post: &dyn Post) -> Result<(), RpcError> {
    let addresses = find(&sub.url, post)?;
    let challenge = new_id("challenge");
    let body = json!({ "type": "verification", "challenge": challenge }).to_string();
    let sent = letter(id, sub, addresses, &new_id("msg"), now, body);
    let (status, answer) = post
        .post(&sent)
        .map_err(|_| callback_error("unreachable"))?;
    let echoed = serde_json::from_str::<Value>(&answer).unwrap_or_default();
    if !(200..300).contains(&status)
        || !same(echoed["challenge"].as_str().unwrap_or_default(), &challenge)
    {
        return Err(callback_error("challenge_failed"));
    }
    Ok(())
}

fn read_secret(text: &str) -> Result<Vec<u8>, RpcError> {
    let key = text
        .strip_prefix("whsec_")
        .and_then(|rest| BASE64.decode(rest).ok())
        .filter(|key| (24..=64).contains(&key.len()));
    key.ok_or_else(|| invalid("the secret must be whsec_ and 24 to 64 bytes in base64"))
}

/// As Standard Webhooks has it. During a change of secrets, one for each.
fn sign(keys: &[Vec<u8>], id: &str, timestamp: u64, body: &str) -> String {
    let signatures: Vec<String> = keys
        .iter()
        .map(|key| {
            let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("any length of key will do");
            mac.update(format!("{id}.{timestamp}.{body}").as_bytes());
            format!("v1,{}", BASE64.encode(mac.finalize().into_bytes()))
        })
        .collect();
    signatures.join(" ")
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}

fn letter(
    id: &str,
    sub: &Subscription,
    addresses: Vec<IpAddr>,
    event: &str,
    now: u64,
    body: String,
) -> Letter {
    Letter {
        url: sub.url.clone(),
        addresses,
        headers: vec![
            ("content-type", "application/json".into()),
            ("webhook-id", event.into()),
            ("webhook-timestamp", now.to_string()),
            ("webhook-signature", sign(&sub.keys, event, now, &body)),
            ("X-MCP-Subscription-Id", id.into()),
        ],
        body,
    }
}

/// How sending one event to one subscriber went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sent {
    Delivered {
        attempts: u32,
    },
    /// It had this one already.
    Repeat,
    /// The other side said to stop for good.
    Ended,
    Failed(String),
}

impl Sent {
    pub(crate) fn words(&self) -> String {
        match self {
            Self::Delivered { attempts: 1 } => "it was told".into(),
            Self::Delivered { attempts } => format!("it was told, at attempt {attempts}"),
            Self::Repeat => "it knew already".into(),
            Self::Ended => "it wants no more".into(),
            Self::Failed(why) => format!("it could not be told: {why}"),
        }
    }
}

impl Hub {
    pub fn list() -> Value {
        json!({ "events": [{
            "name": ANALYSIS_COMPLETED,
            "description": "The user pressed \"Send analysis to AI\" in yap. Has measurements, the goal and IDs of installed plugins; no audio.",
            "inputSchema": {
                "type": "object",
                "properties": { "goal": { "type": "string", "description": "Only analyses for this goal" } },
                "additionalProperties": false,
            },
            "payloadSchema": {
                "type": "object",
                "properties": {
                    "jobId": { "type": "string", "description": "Read all of it with the get_job tool" },
                    "createdAt": { "type": "integer" },
                    "goal": { "type": ["string", "null"] },
                    "strength": { "type": ["string", "null"] },
                    "analysis": { "type": "object" },
                    "pluginIds": { "type": "array", "items": { "type": "string" } },
                    "chainRevision": { "type": ["string", "null"] },
                },
                "required": ["jobId", "createdAt", "analysis"],
                "additionalProperties": false,
            },
            "delivery": ["webhook"],
        }] })
    }

    fn id(owner: &str, url: &Url, arguments: &Value) -> String {
        let text = canonical(&json!([owner, url.as_str(), ANALYSIS_COMPLETED, arguments]));
        format!("sub-{}", short_hash(text.as_bytes(), 32))
    }

    /// Reads the parameters of `events/subscribe`, without going anywhere.
    pub fn read(params: &Value) -> Result<Wanted, RpcError> {
        if params["name"] != ANALYSIS_COMPLETED {
            return Err(invalid("there is no such event"));
        }
        let arguments = params
            .get("arguments")
            .filter(|a| !a.is_null())
            .cloned()
            .unwrap_or_else(|| json!({}));
        let known = arguments.as_object().is_some_and(|a| {
            a.iter()
                .all(|(key, value)| key == "goal" && value.is_string())
        });
        if !known {
            return Err(invalid("the only argument is goal"));
        }
        let delivery = &params["delivery"];
        if delivery["mode"] != "webhook" {
            return Err(invalid("only webhooks are delivered"));
        }
        let text = |key: &str| delivery[key].as_str().unwrap_or_default();
        Ok(Wanted {
            url: read_url(text("url"))?,
            key: read_secret(text("secret"))?,
            arguments,
            // Shorter if they like; never longer, and never for good.
            lasts: params["ttlMs"]
                .as_u64()
                .map_or(LASTS_S, |ms| (ms / 1000).clamp(60, LASTS_S)),
        })
    }

    /// Whether this would only renew what there is.
    pub fn has(&self, owner: &str, wanted: &Wanted, now: u64) -> bool {
        self.subscriptions
            .get(&Self::id(owner, &wanted.url, &wanted.arguments))
            .is_some_and(|s| s.until > now)
    }

    /// `events/subscribe`. The same again renews it, or changes its secret.
    pub fn subscribe(
        &mut self,
        owner: &str,
        wanted: Wanted,
        now: u64,
        post: &dyn Post,
    ) -> Result<Value, RpcError> {
        self.subscriptions.retain(|_, s| s.until > now);
        self.verified.retain(|_, until| *until > now);
        let id = Self::id(owner, &wanted.url, &wanted.arguments);
        let old = self.subscriptions.get(&id);
        if old.is_none() && self.subscriptions.len() >= MOST_SUBSCRIPTIONS {
            return Err(invalid("there are too many subscriptions"));
        }
        let mut keys = vec![wanted.key];
        keys.extend(
            old.and_then(|o| o.keys.first())
                .filter(|k| **k != keys[0])
                .cloned(),
        );
        let sub = Subscription {
            owner: owner.into(),
            goal: wanted.arguments["goal"].as_str().map(str::to_owned),
            url: wanted.url,
            keys,
            until: now + wanted.lasts,
            seen: old.map(|o| o.seen.clone()).unwrap_or_default(),
        };
        let place = (owner.to_owned(), sub.url.to_string());
        if let Entry::Vacant(unproven) = self.verified.entry(place) {
            verify(&id, &sub, now, post)?;
            unproven.insert(now + VERIFIED_S);
        }
        let until = sub.until;
        self.subscriptions.insert(id.clone(), sub);
        Ok(json!({ "id": id, "refreshBefore": iso(until), "cursor": null, "truncated": false }))
    }

    /// `events/unsubscribe`. Fine to repeat, and only ever ends one's own.
    pub fn unsubscribe(&mut self, owner: &str, params: &Value) -> Value {
        let arguments = params
            .get("arguments")
            .filter(|a| !a.is_null())
            .cloned()
            .unwrap_or_else(|| json!({}));
        if let Some(url) = params["delivery"]["url"]
            .as_str()
            .and_then(|u| Url::parse(u).ok())
        {
            // The owner is part of the ID.
            self.subscriptions
                .remove(&Self::id(owner, &url, &arguments));
        }
        json!({})
    }

    /// Ends everything an owner has, such as when the user takes them off.
    pub fn revoke(&mut self, owner: &str) {
        self.subscriptions.retain(|_, s| s.owner != owner);
    }

    /// Sends a job to the subscriptions of the one it is for. `wait` is
    /// called between attempts with how many there were.
    pub fn publish(
        &mut self,
        owner: &str,
        job: &Value,
        now: u64,
        post: &dyn Post,
        mut wait: impl FnMut(u32),
    ) -> Vec<(String, Sent)> {
        self.subscriptions.retain(|_, s| s.until > now);
        let mut out = Vec::new();
        let mut ended = Vec::new();
        for (id, sub) in &mut self.subscriptions {
            if sub.owner != owner
                || sub
                    .goal
                    .as_ref()
                    .is_some_and(|goal| job["goal"] != json!(goal))
            {
                continue;
            }
            // The same job is the same event, however often it is sent.
            let event = format!("evt-{}", job["id"].as_str().unwrap_or_default());
            if sub.seen.contains(&event) {
                out.push((id.clone(), Sent::Repeat));
                continue;
            }
            let body = json!({
                "eventId": event, "name": ANALYSIS_COMPLETED, "timestamp": iso(job["createdAt"].as_u64().unwrap_or(now)),
                "data": event_data(job), "cursor": null,
            })
            .to_string();
            let sent = deliver(id, sub, &event, now, &body, post, &mut wait);
            match &sent {
                Sent::Delivered { .. } => {
                    sub.seen.insert(event);
                }
                Sent::Ended => ended.push(id.clone()),
                _ => {}
            }
            out.push((id.clone(), sent));
        }
        for id in ended {
            self.subscriptions.remove(&id);
        }
        out
    }
}

fn deliver(
    id: &str,
    sub: &Subscription,
    event: &str,
    now: u64,
    body: &str,
    post: &dyn Post,
    wait: &mut impl FnMut(u32),
) -> Sent {
    if body.len() > MOST_BODY {
        return Sent::Failed("it is too large".into());
    }
    let mut why = String::new();
    for attempt in 1..=ATTEMPTS {
        // Checked anew each time: names can be pointed elsewhere later.
        let answer = find(&sub.url, post)
            .map_err(|e| {
                e.data["reason"]
                    .as_str()
                    .unwrap_or("bad callback")
                    .to_owned()
            })
            .and_then(|addresses| {
                let at = now + u64::from(attempt - 1);
                post.post(&letter(id, sub, addresses, event, at, body.to_owned()))
            });
        match answer {
            Ok((200..=299, _)) => return Sent::Delivered { attempts: attempt },
            Ok((410, _)) => return Sent::Ended,
            Ok((413, _)) => return Sent::Failed("it is too large for them".into()),
            // Never followed: the new place was not checked.
            Ok((300..=399, _)) => return Sent::Failed("they redirect".into()),
            Ok((status, _)) => why = format!("status {status}"),
            Err(error) => why = error,
        }
        if attempt < ATTEMPTS {
            wait(attempt);
        }
    }
    Sent::Failed(why)
}

/// What leaves this PC in an event: numbers and IDs, picked one by one.
fn event_data(job: &Value) -> Value {
    let mut data = serde_json::Map::new();
    for key in [
        "id",
        "createdAt",
        "goal",
        "strength",
        "analysis",
        "pluginIds",
        "chainRevision",
    ] {
        if let Some(value) = job.get(key) {
            data.insert(
                if key == "id" { "jobId" } else { key }.into(),
                value.clone(),
            );
        }
    }
    Value::Object(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A made-up receiver. No network is involved.
    struct Receiver {
        addresses: RefCell<Vec<IpAddr>>,
        echo: bool,
        /// Answers to events, the last one again and again.
        statuses: RefCell<Vec<u16>>,
        letters: RefCell<Vec<Letter>>,
    }

    impl Receiver {
        fn new(statuses: &[u16]) -> Self {
            Self {
                addresses: RefCell::new(vec!["93.184.215.14".parse().unwrap()]),
                echo: true,
                statuses: RefCell::new(statuses.to_vec()),
                letters: RefCell::default(),
            }
        }

        fn events(&self) -> Vec<Letter> {
            self.letters
                .borrow()
                .iter()
                .filter(|l| l.body.contains("eventId"))
                .cloned()
                .collect()
        }
    }

    impl Post for Receiver {
        fn look_up(&self, _: &str) -> Result<Vec<IpAddr>, String> {
            Ok(self.addresses.borrow().clone())
        }

        fn post(&self, letter: &Letter) -> Result<(u16, String), String> {
            self.letters.borrow_mut().push(letter.clone());
            let body: Value = serde_json::from_str(&letter.body).unwrap();
            if body["type"] == "verification" {
                let answer = if self.echo { body } else { json!({}) };
                return Ok((200, answer.to_string()));
            }
            let mut statuses = self.statuses.borrow_mut();
            Ok((
                if statuses.len() > 1 {
                    statuses.remove(0)
                } else {
                    statuses[0]
                },
                String::new(),
            ))
        }
    }

    fn secret(byte: u8) -> String {
        format!("whsec_{}", BASE64.encode([byte; 32]))
    }

    fn params(url: &str, byte: u8) -> Value {
        json!({ "name": ANALYSIS_COMPLETED, "arguments": {},
            "delivery": { "mode": "webhook", "url": url, "secret": secret(byte) } })
    }

    fn subscribe(
        hub: &mut Hub,
        owner: &str,
        params: &Value,
        now: u64,
        post: &dyn Post,
    ) -> Result<Value, RpcError> {
        hub.subscribe(owner, Hub::read(params)?, now, post)
    }

    const URL: &str = "https://hooks.example.com/yap";

    fn job(goal: &str) -> Value {
        json!({ "id": "job-0123456789ab", "createdAt": 5, "goal": goal, "analysis": { "level": 1 },
            "pluginIds": ["AB"], "recordingId": "rec-1", "recordingName": "private.wav" })
    }

    fn header(letter: &Letter, name: &str) -> String {
        letter
            .headers
            .iter()
            .find(|h| h.0 == name)
            .unwrap()
            .1
            .clone()
    }

    /// The example from the Standard Webhooks specification.
    #[test]
    fn signatures_match_the_published_example() {
        let key = BASE64.decode("MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw").unwrap();
        let signed = sign(
            &[key],
            "msg_p5jXN8AQM9LWM0D4loKWxJek",
            1_614_265_330,
            r#"{"test": 2432232314}"#,
        );
        assert_eq!(signed, "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE=");
    }

    #[test]
    fn a_subscriber_gets_one_signed_event_without_private_things() {
        let (mut hub, post) = (Hub::default(), Receiver::new(&[200]));
        let answer = subscribe(&mut hub, "me", &params(URL, 1), 100, &post).unwrap();
        assert_eq!(answer["refreshBefore"], iso(100 + LASTS_S));
        let sent = hub.publish("me", &job("clearSpeech"), 200, &post, |_| {});
        assert_eq!(sent[0].1, Sent::Delivered { attempts: 1 });
        let event = &post.events()[0];
        let id = header(event, "webhook-id");
        assert_eq!(
            header(event, "webhook-signature"),
            sign(&[vec![1; 32]], &id, 200, &event.body)
        );
        assert_eq!(
            header(event, "X-MCP-Subscription-Id"),
            answer["id"].as_str().unwrap()
        );
        let body: Value = serde_json::from_str(&event.body).unwrap();
        assert_eq!(
            (&body["eventId"], &body["timestamp"]),
            (&json!(id), &json!("1970-01-01T00:00:05Z"))
        );
        let schema = &Hub::list()["events"][0]["payloadSchema"]["properties"];
        assert!(
            body["data"]
                .as_object()
                .unwrap()
                .keys()
                .all(|k| schema.get(k).is_some())
        );
        assert!(event.body.contains("job-0123456789ab"));
        assert!(!event.body.contains("private") && !event.body.contains("rec-1"));
        assert_eq!(
            hub.publish("me", &job("clearSpeech"), 201, &post, |_| {})[0].1,
            Sent::Repeat
        );
        assert_eq!(post.events().len(), 1);
    }

    #[test]
    fn others_and_other_goals_get_nothing() {
        let (mut hub, post) = (Hub::default(), Receiver::new(&[200]));
        let mut filtered = params(URL, 1);
        filtered["arguments"] = json!({ "goal": "polishedRap" });
        subscribe(&mut hub, "me", &filtered, 0, &post).unwrap();
        assert!(
            hub.publish("me", &job("clearSpeech"), 1, &post, |_| {})
                .is_empty()
        );
        assert!(
            hub.publish("you", &job("polishedRap"), 1, &post, |_| {})
                .is_empty()
        );
        hub.unsubscribe("you", &filtered);
        hub.unsubscribe("me", &params(URL, 1));
        assert_eq!(
            hub.publish("me", &job("polishedRap"), 1, &post, |_| {})
                .len(),
            1
        );
        for _ in 0..2 {
            assert_eq!(hub.unsubscribe("me", &filtered), json!({}));
        }
        assert!(hub.subscriptions.is_empty());
    }

    #[test]
    fn it_ends_by_time_by_revoking_and_when_told() {
        let (mut hub, post) = (Hub::default(), Receiver::new(&[410]));
        subscribe(&mut hub, "me", &params(URL, 1), 0, &post).unwrap();
        assert!(
            hub.publish("me", &job("x"), LASTS_S + 1, &post, |_| {})
                .is_empty()
        );
        subscribe(&mut hub, "me", &params(URL, 1), 0, &post).unwrap();
        assert_eq!(
            hub.publish("me", &job("x"), 1, &post, |_| {})[0].1,
            Sent::Ended
        );
        assert!(hub.subscriptions.is_empty());
        subscribe(&mut hub, "me", &params(URL, 1), 0, &post).unwrap();
        hub.revoke("me");
        assert!(hub.subscriptions.is_empty());
    }

    #[test]
    fn renewing_keeps_the_id_and_changing_the_secret_signs_with_both() {
        let (mut hub, post) = (Hub::default(), Receiver::new(&[200]));
        let first = subscribe(&mut hub, "me", &params(URL, 1), 0, &post).unwrap();
        let again = subscribe(&mut hub, "me", &params(URL, 2), 50, &post).unwrap();
        assert_eq!(first["id"], again["id"]);
        assert_eq!(post.letters.borrow().len(), 1, "proven once is enough");
        hub.publish("me", &job("x"), 60, &post, |_| {});
        let event = &post.events()[0];
        let id = header(event, "webhook-id");
        let both = sign(&[vec![2; 32], vec![1; 32]], &id, 60, &event.body);
        assert_eq!(header(event, "webhook-signature"), both);
    }

    #[test]
    fn a_failure_is_tried_again_as_the_same_event() {
        let (mut hub, post) = (Hub::default(), Receiver::new(&[500, 503, 200]));
        subscribe(&mut hub, "me", &params(URL, 1), 0, &post).unwrap();
        let mut waits = Vec::new();
        let sent = hub.publish("me", &job("x"), 9, &post, |n| waits.push(n));
        assert_eq!(sent[0].1, Sent::Delivered { attempts: 3 });
        assert_eq!(waits, [1, 2]);
        let ids: HashSet<_> = post
            .events()
            .iter()
            .map(|l| header(l, "webhook-id"))
            .collect();
        let signatures: HashSet<_> = post
            .events()
            .iter()
            .map(|l| header(l, "webhook-signature"))
            .collect();
        assert_eq!((ids.len(), signatures.len()), (1, 3));
        let (mut hub, post) = (Hub::default(), Receiver::new(&[302]));
        subscribe(&mut hub, "me", &params(URL, 1), 0, &post).unwrap();
        assert!(matches!(
            hub.publish("me", &job("x"), 9, &post, |_| {})[0].1,
            Sent::Failed(_)
        ));
        assert_eq!(post.events().len(), 1, "a redirect is not followed");
    }

    #[test]
    fn nothing_is_sent_to_a_private_place() {
        let mut hub = Hub::default();
        for address in [
            "127.0.0.1",
            "10.0.0.1",
            "192.168.1.1",
            "172.16.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "fc00::1",
            "::ffff:127.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::",
            "2001:db8::1",
            "192.88.99.1",
            "3fff::1",
            "2001::1",
        ] {
            let post = Receiver::new(&[200]);
            // One bad address among good ones is enough.
            post.addresses.borrow_mut().push(address.parse().unwrap());
            let error = subscribe(&mut hub, "me", &params(URL, 1), 0, &post).unwrap_err();
            assert_eq!(error.code, -32015, "{address}");
            assert!(post.letters.borrow().is_empty(), "{address}");
        }
        assert!(is_public("2606:4700:4700::1111".parse().unwrap()));
        let post = Receiver::new(&[200]);
        for url in [
            "http://a.example/",
            "https://127.0.0.1/",
            "https://[::1]/",
            "https://u:p@a.example/",
            "https://a.example:8443/",
            "https://a.example/#x",
            "file:///c:/x",
            "nonsense",
        ] {
            assert_eq!(
                subscribe(&mut hub, "me", &params(url, 1), 0, &post)
                    .unwrap_err()
                    .code,
                -32602,
                "{url}"
            );
        }
    }

    #[test]
    fn a_name_that_moves_to_a_private_place_later_gets_nothing() {
        let (mut hub, post) = (Hub::default(), Receiver::new(&[200]));
        subscribe(&mut hub, "me", &params(URL, 1), 0, &post).unwrap();
        *post.addresses.borrow_mut() = vec!["192.168.1.1".parse().unwrap()];
        assert!(matches!(
            hub.publish("me", &job("x"), 9, &post, |_| {})[0].1,
            Sent::Failed(_)
        ));
        assert!(post.events().is_empty());
    }

    #[test]
    fn who_does_not_answer_the_challenge_is_not_subscribed() {
        let mut hub = Hub::default();
        let post = Receiver {
            echo: false,
            ..Receiver::new(&[200])
        };
        let error = subscribe(&mut hub, "me", &params(URL, 1), 0, &post).unwrap_err();
        assert_eq!(
            (error.code, &error.data["reason"]),
            (-32015, &json!("challenge_failed"))
        );
        assert!(hub.subscriptions.is_empty());
        for bad in ["", "whsec_AAAA", "secret"] {
            let mut p = params(URL, 1);
            p["delivery"]["secret"] = json!(bad);
            assert!(subscribe(&mut hub, "me", &p, 0, &post).is_err());
        }
    }
}
