//! The service in memory and the one in community-api have to answer alike.
//! This asks one of them; `node community-api/dev/contract.mjs` starts the
//! other, says where it is in YAP_COMMUNITY_TEST, and runs this again.
//!
//! YAP_COMMUNITY_TEST is the address and tokens of four people without a name:
//! `http://127.0.0.1:1234 token token token token`. The last is a moderator.

use std::io::{Read, Write};
use std::net::TcpStream;

use serde_json::{Value, json};
use yap_community::demo;
use yap_community::service::{Card, Method, Page, Request, Response, SORTS, Service, Status};

const NOW: u64 = 1_800_000_000_000;

enum Way {
    Memory(Box<Service>),
    /// Its address, and how often it was asked.
    Http(String, u32),
}

impl Way {
    fn send(&mut self, request: Request) -> Response {
        match self {
            Self::Memory(service) => service.handle(&request, NOW),
            Self::Http(address, count) => {
                *count += 1;
                http(address, &request, *count)
            }
        }
    }

    fn status(&mut self, request: Request) -> u16 {
        self.send(request).status
    }

    fn read<T: serde::de::DeserializeOwned>(&mut self, request: Request) -> T {
        let answer = self.send(request.clone());
        let body = answer.body.to_string();
        let read = answer.read();
        read.unwrap_or_else(|error| panic!("{request:?}: {error}: {body}"))
    }
}

/// Just enough HTTP for a server on this PC.
fn http(address: &str, request: &Request, count: u32) -> Response {
    let host = address.strip_prefix("http://").expect("a local address");
    let escape = |text: &str| -> String { text.bytes().map(|b| format!("%{b:02X}")).collect() };
    let query: Vec<String> = request
        .query
        .iter()
        .map(|(key, value)| format!("{key}={}", escape(value)))
        .collect();
    let method = format!("{:?}", request.method).to_uppercase();
    let mut head = format!(
        "{method} {}?{} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nContent-Length: {}\r\n",
        request.path,
        query.join("&"),
        request.body.len()
    );
    // Somebody else each time, or the limit for one address would end this.
    head += &format!("CF-Connecting-IP: 10.9.{}.{}\r\n", count / 200, count % 200);
    if let Some(token) = &request.token {
        head += &format!("Authorization: Bearer {token}\r\n");
    }
    if let Some(once) = &request.once {
        head += &format!("Idempotency-Key: {once}\r\n");
    }
    let mut stream = TcpStream::connect(host).unwrap();
    write!(stream, "{head}\r\n{}", request.body).unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).unwrap();
    let answer = String::from_utf8(answer).unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    let chunked = head.to_lowercase().contains("transfer-encoding: chunked");
    let body = if chunked { join(body) } else { body.to_owned() };
    Response {
        status: head.split(' ').nth(1).unwrap().parse().unwrap(),
        body: serde_json::from_str(&body).unwrap(),
        wait: None,
    }
}

fn join(mut chunks: &str) -> String {
    let mut out = String::new();
    while let Some((size, rest)) = chunks.split_once("\r\n") {
        let size = usize::from_str_radix(size, 16).unwrap();
        out.push_str(&rest[..size]);
        chunks = rest[size..].trim_start_matches("\r\n");
    }
    out
}

fn get(path: &str) -> Request {
    Request::new(Method::Get, path)
}

fn post(path: &str, token: &str, body: &Value) -> Request {
    Request::new(Method::Post, path)
        .token(Some(token))
        .body(body)
}

fn chain(title: &str, gain: f64) -> Value {
    json!({
        "format": "yap.community-preset", "version": 1, "title": title, "about": "Close and low",
        "tags": ["radio", "warm"], "license": "CC0-1.0",
        "chain": { "effects": [{ "kind": "gain", "gainDb": gain }] },
    })
}

#[test]
fn both_services_keep_the_contract() {
    let mut memory = demo::service(NOW);
    memory.make_moderator("mira");
    let mut people = Vec::new();
    let mut way = match std::env::var("YAP_COMMUNITY_TEST") {
        Ok(given) => {
            let mut parts = given.split(' ').map(str::to_owned);
            let address = parts.next().unwrap();
            people.extend(parts);
            Way::Http(address, 0)
        }
        Err(_) => Way::Memory(Box::new(memory)),
    };
    let local = matches!(way, Way::Memory(_));
    if local {
        for _ in 0..3 {
            let session: Value = way.read(Request::new(Method::Post, "/v1/session"));
            assert_eq!(session["handle"], Value::Null);
            people.push(session["token"].as_str().unwrap().to_owned());
        }
        let Way::Memory(service) = &mut way else {
            unreachable!()
        };
        people.push(service.sign_in("mira"));
    }
    let [ann, bob, cat, mira] = people.try_into().expect("four people");

    // Names.
    let name = |token: &str, handle: &str| {
        Request::new(Method::Put, "/v1/me")
            .token(Some(token))
            .body(&json!({ "handle": handle }))
    };
    assert_eq!(way.status(post("/v1/presets", &ann, &chain("A", 1.0))), 403);
    assert_eq!(way.status(name(&ann, "Ann!")), 422);
    // Somebody of the demo has it.
    assert_eq!(way.status(name(&ann, "moth-hour")), 409);
    let named: Value = way.read(name(&ann, "contract-ann"));
    assert_eq!(named, json!({ "handle": "contract-ann" }));
    assert_eq!(way.status(name(&ann, "contract-other")), 409);
    way.read::<Value>(name(&bob, "contract-bob"));
    way.read::<Value>(name(&cat, "contract-cat"));
    if !local {
        way.read::<Value>(name(&mira, "mira"));
    }
    let me: Value = way.read(get("/v1/me").token(Some(&ann)));
    assert_eq!(me, json!({ "handle": "contract-ann" }));
    assert_eq!(way.status(get("/v1/me")), 401);

    // Browsing: both have the demo's presets.
    let list = || get("/v1/presets");
    for (sort, _) in SORTS {
        let first: Page = way.read(list().with("sort", sort));
        assert_eq!(
            (first.presets.len(), first.total, first.more),
            (30, 300, true)
        );
        let next = list()
            .with("sort", sort)
            .with("cursor", first.next.unwrap());
        let second: Page = way.read(next);
        assert_eq!(
            (second.presets.len(), second.total, second.more),
            (30, 0, false)
        );
        let keys: Vec<&Card> = first.presets.iter().chain(&second.presets).collect();
        assert!(keys.windows(2).all(|two| match sort {
            "new" => two[0].updated >= two[1].updated,
            "name" => two[0].title.to_lowercase() <= two[1].title.to_lowercase(),
            _ => two[0].adds >= two[1].adds,
        }));
        assert!(keys.windows(2).all(|two| two[0].id != two[1].id));
    }
    let popular: Page = way.read(list().with("limit", "20"));
    let titles: Vec<&str> = popular.presets.iter().map(|c| c.title.as_str()).collect();
    let mut wanted: Vec<_> = demo::entries(NOW);
    wanted.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    let right: Vec<&str> = wanted.iter().take(20).map(|e| e.0.title.as_str()).collect();
    assert_eq!(titles, right);

    let some: Page = way.read(list().with("q", "MIDNIGHT moth").with("tag", "radio"));
    assert!(
        some.presets
            .iter()
            .any(|card| card.title == "Late Night Radio")
    );
    assert!(some.presets.iter().all(|card| card.creator == "moth-hour"));
    let air: Page = way.read(list().with("q", "slate digital").with("plugins", "some"));
    assert!(!air.presets.is_empty());
    let need = &air.presets[0].needs[0];
    assert!(need.verified && need.plugin.name == "Fresh Air", "{need:?}");
    let theirs: Page = way.read(list().with("creator", "ivy_lane").with("plugins", "none"));
    assert!(
        theirs
            .presets
            .iter()
            .all(|c| c.creator == "ivy_lane" && c.needs.is_empty())
    );
    let nothing: Page = way.read(list().with("q", "nothinglikethis"));
    assert_eq!(
        (nothing.presets.len(), nothing.total, nothing.next),
        (0, 0, None)
    );
    for (key, value) in [
        ("sort", "random"),
        ("tag", "nope"),
        ("plugins", "maybe"),
        ("limit", "x"),
        ("cursor", "nonsense"),
    ] {
        assert_eq!(way.status(list().with(key, value)), 400, "{key}");
    }

    // A draft, and sharing it.
    let make = post("/v1/presets", &ann, &chain("Contract", 1.5)).once("contract-1");
    let draft: Card = way.read(make.clone());
    assert_eq!(
        (draft.status, draft.revision, draft.adds),
        (Status::Draft, 1, 0)
    );
    let again: Card = way.read(make);
    assert_eq!(again.id, draft.id);
    let changed = post("/v1/presets", &ann, &chain("Contract", 1.75)).once("contract-1");
    assert_eq!(way.status(changed), 409);
    let path = format!("/v1/presets/{}", draft.id);
    let step = |step: &str| format!("{path}/{step}");
    let mine = json!({ "mine": true });
    assert_eq!(way.status(get(&path)), 404);
    assert_eq!(way.status(get(&path).token(Some(&bob))), 404);
    assert_eq!(way.status(get(&path).token(Some(&ann))), 200);
    assert_eq!(way.status(post(&step("publish"), &ann, &json!({}))), 422);
    assert_eq!(way.status(post(&step("publish"), &bob, &mine)), 404);
    let live: Card = way.read(post(&step("publish"), &ann, &mine));
    assert_eq!(live.status, Status::Live);
    let opened: Value = way.read(get(&path));
    assert_eq!(opened["package"]["creator"], "contract-ann");
    assert_eq!(opened["package"]["chain"], chain("", 1.5)["chain"]);
    assert_eq!(way.status(post(&step("publish"), &bob, &mine)), 403);

    // The same chain, somebody else.
    let copy: Card = way.read(post("/v1/presets", &bob, &chain("Copy", 1.5)));
    let publish = format!("/v1/presets/{}/publish", copy.id);
    let refused = way.send(post(&publish, &bob, &mine));
    assert_eq!(refused.status, 409);
    let says = refused.body["error"].as_str().unwrap();
    assert_eq!(says, "“Contract” by contract-ann is the same chain.");

    // Changing it.
    let put = |token: &str, body: &Value| {
        Request::new(Method::Put, path.as_str())
            .token(Some(token))
            .body(body)
    };
    assert_eq!(way.status(put(&bob, &chain("Mine now", 2.0))), 403);
    let bad = json!({ "kind": "gain", "path": "C:\\x.exe" });
    let mut sneaky = chain("Contract", 1.5);
    sneaky["chain"]["effects"][0] = bad;
    assert_eq!(way.status(put(&ann, &sneaky)), 422);
    let card: Card = way.read(put(&ann, &chain("Contract two", 2.5)));
    assert_eq!((card.revision, card.title.as_str()), (2, "Contract two"));
    let found: Page = way.read(list().with("q", "contract two"));
    assert_eq!(found.presets.len(), 1);

    // Adding, reporting and what comes of it.
    for (token, adds) in [(None, 0), (Some(&ann), 0), (Some(&bob), 1), (Some(&bob), 1)] {
        let add = Request::new(Method::Post, step("adds")).token(token.map(String::as_str));
        assert_eq!(way.read::<Value>(add), json!({ "adds": adds }));
    }
    let spam = json!({ "reason": "spam" });
    assert_eq!(way.status(post(&step("reports"), &ann, &spam)), 409);
    assert_eq!(way.status(post(&step("reports"), &bob, &json!({}))), 422);
    for token in [&bob, &bob, &cat, &mira] {
        assert_eq!(way.status(get(&path)), 200);
        assert_eq!(way.status(post(&step("reports"), token, &spam)), 200);
    }
    assert_eq!(way.status(get(&path)), 404);
    let own: Page = way.read(get("/v1/me/presets").token(Some(&ann)));
    assert_eq!(own.presets[0].status, Status::Held);
    assert!(own.presets[0].note.contains("reported"));
    assert_eq!(way.status(post(&step("publish"), &ann, &mine)), 409);

    let decide = format!("/v1/moderation/{}", draft.id);
    let restore = json!({ "action": "restore" });
    assert_eq!(way.status(post(&decide, &ann, &restore)), 404);
    let queue: Value = way.read(get("/v1/moderation").token(Some(&mira)));
    let waiting = queue["waiting"].as_array().unwrap();
    let one = waiting
        .iter()
        .find(|one| one["card"]["id"] == draft.id.as_str());
    assert_eq!(one.unwrap()["reports"], json!({ "spam": 3 }));
    assert_eq!(way.status(post(&decide, &mira, &restore)), 200);
    assert_eq!(way.status(get(&path)), 200);

    // Taking back and leaving.
    let back: Card = way.read(post(&step("unpublish"), &ann, &json!({})));
    assert_eq!(back.status, Status::Draft);
    let delete = |token: &str, path: &str| Request::new(Method::Delete, path).token(Some(token));
    assert_eq!(way.status(delete(&bob, &path)), 404);
    assert_eq!(way.status(delete(&ann, &path)), 200);
    assert_eq!(way.status(delete(&ann, &path)), 404);
    assert_eq!(way.status(delete(&ann, "/v1/session")), 200);
    assert_eq!(way.status(get("/v1/me").token(Some(&ann))), 401);
    for token in [&bob, &cat] {
        assert_eq!(way.status(delete(token, "/v1/me")), 200);
        assert_eq!(way.status(get("/v1/me").token(Some(token))), 401);
    }
    assert_eq!(way.status(get("/v1/nothing").token(Some(&mira))), 404);
}
