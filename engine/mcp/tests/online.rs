//! yap-mcp and the relay together: both are the real ones, on this PC.
//!
//!     npm ci --prefix mcp-relay
//!     cargo test -p yap-mcp --test online -- --ignored

#[path = "common/web.rs"]
mod web;

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use web::{AtThePc, BACK, FORM, Got, JSON, VERIFIER, http, part};
use yap_mcp::engine::Engine;
use yap_mcp::online::{Ended, PUBLIC, Relay};
use yap_mcp::plugins::Plugins;
use yap_mcp::remote::{Grants, Relayed};
use yap_mcp::server::{Setup, YapServer};
use yap_mcp::store::Store;

struct Running(Child, u16);

impl Running {
    fn start() -> Self {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../mcp-relay/dev/start.mjs");
        let mut child = Command::new("node")
            .arg(script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("node");
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let port = line.trim().rsplit_once(':').expect("an address").1;
        Self(child, port.parse().unwrap())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

fn encoded(fields: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish()
}

async fn sign_in(port: u16, pc: &AtThePc, client: &str, code: &str) -> Got {
    use base64::Engine as _;
    use sha2::Digest;
    let challenge =
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(VERIFIER));
    let resource = format!("{PUBLIC}/mcp");
    let form = encoded(&[
        ("response_type", "code"),
        ("client_id", client),
        ("redirect_uri", BACK),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        ("state", "s&1"),
        ("resource", &resource),
        ("code", code),
    ]);
    let page = http(port, "POST", "/authorize", FORM, &form).await;
    assert_eq!(page.status, 200, "{}", page.body);
    let number = page.body.split("<strong>").nth(1).unwrap()[..2].to_owned();
    let next = page
        .header("refresh")
        .unwrap()
        .split_once("url=")
        .unwrap()
        .1;
    *pc.page.lock().unwrap() = Some(number);
    for _ in 0..50 {
        let got = http(port, "GET", next, "", "").await;
        if got.status != 200 {
            return got;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("nobody was sent back");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Node and the relay's packages"]
async fn a_web_app_comes_in_through_the_relay() {
    let running = Running::start();
    let port = running.1;
    let folder = tempfile::tempdir().unwrap();
    let pc = Arc::new(AtThePc {
        page: Mutex::default(),
        right: true.into(),
    });
    let server = YapServer::new(Setup {
        engine: Engine::new(r"\\.\pipe\yap-mcp-test-nobody"),
        plugins: Plugins {
            list: folder.path().join("plugins.json"),
            worker: env!("CARGO_BIN_EXE_yap-mcp").into(),
        },
        store: Store::open(folder.path().into()).unwrap(),
        ask: pc.clone(),
    });
    let grants = Grants::new(folder.path());
    let relay = Arc::new(Relay::new(&format!("http://127.0.0.1:{port}")).unwrap());
    let known = relay.join().await.unwrap();
    assert_eq!(relay.code(&known).await.unwrap(), None, "not connected yet");

    let relayed = Arc::new(Relayed::new(
        PUBLIC.into(),
        known.pc.clone(),
        server,
        pc.clone(),
        grants.clone(),
    ));
    let stay = {
        let (relay, known, relayed) = (relay.clone(), known.clone(), relayed.clone());
        tokio::spawn(async move { relay.stay(&known, relayed).await })
    };
    let mut code = None;
    for _ in 0..50 {
        code = relay.code(&known).await.unwrap();
        if code.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let code = code.expect("connected");

    let asked = json!({ "redirect_uris": [BACK] }).to_string();
    let client = http(port, "POST", "/register", JSON, &asked).await.json();
    let client = client["client_id"].as_str().unwrap();

    // The wrong number is a no, here as anywhere.
    pc.right.store(false, Ordering::Relaxed);
    let no = sign_in(port, &pc, client, &code).await;
    let back = no.header("location").unwrap();
    assert_eq!(part(back, "error").as_deref(), Some("access_denied"));
    pc.right.store(true, Ordering::Relaxed);

    let code = relay.code(&known).await.unwrap().unwrap();
    let yes = sign_in(port, &pc, client, &code).await;
    let back = yes.header("location").unwrap();
    assert!(back.starts_with(BACK), "{back}");
    assert_eq!(part(back, "state").as_deref(), Some("s&1"));
    let code = part(back, "code").unwrap();
    let trade = |verifier: &str, code: &str| {
        encoded(&[
            ("grant_type", "authorization_code"),
            ("client_id", client),
            ("code", code),
            ("redirect_uri", BACK),
            ("code_verifier", verifier),
        ])
    };
    let got = http(port, "POST", "/token", FORM, &trade(VERIFIER, &code)).await;
    assert_eq!(got.status, 200, "{}", got.body);
    let (got, again) = (
        got.json(),
        http(port, "POST", "/token", FORM, &trade(VERIFIER, &code)).await,
    );
    assert_eq!(again.status, 400, "a code is good once");
    let refresh = encoded(&[
        ("grant_type", "refresh_token"),
        ("client_id", client),
        ("refresh_token", got["refresh_token"].as_str().unwrap()),
    ]);
    let got = http(port, "POST", "/token", FORM, &refresh).await;
    assert_eq!(got.status, 200, "{}", got.body);
    let token = got.json()["access_token"].as_str().unwrap().to_owned();
    assert!(token.starts_with(&known.pc));
    let kept = std::fs::read_to_string(folder.path().join("remote.json")).unwrap();
    assert!(!kept.contains(&token), "only hashes are kept");

    let call = |token: String, body: Value| async move {
        let with = format!(
            "Authorization: Bearer {token}\r\nAccept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2025-11-25\r\n{JSON}"
        );
        http(port, "POST", "/mcp", &with, &body.to_string()).await
    };
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let tools = call(token.clone(), list.clone()).await;
    assert_eq!(tools.status, 200, "{}", tools.body);
    assert!(tools.body.contains("apply_chain") && !tools.body.contains("delete_preset"));
    // The right PC, but no token it made.
    let other = call(format!("{}.x", known.pc), list.clone()).await;
    assert_eq!(other.status, 401);
    assert!(other.header("www-authenticate").unwrap().contains(PUBLIC));

    // Signed out at the PC, it is out at once.
    grants.forget().unwrap();
    assert_eq!(call(token.clone(), list.clone()).await.status, 401);

    // A newer line takes over, and the older one doesn't fight for it.
    let newer = {
        let (relay, known) = (relay.clone(), known.clone());
        tokio::spawn(async move { relay.stay(&known, relayed).await })
    };
    let ended = tokio::time::timeout(Duration::from_secs(10), stay).await;
    assert_eq!(ended.unwrap().unwrap(), Ended::Replaced);

    newer.abort();
    let _ = newer.await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let away = call(token, list).await.json();
    let told = away["error"]["message"].as_str().unwrap();
    assert!(told.contains("open yap"), "{told}");

    // An ID the relay didn't give out is told so, and ends there.
    let stranger = serde_json::from_value(json!({ "pc": "A".repeat(38), "key": "x" })).unwrap();
    assert!(relay.code(&stranger).await.is_err());
}
