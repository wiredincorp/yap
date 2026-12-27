//! `serve --events` from one end to the other: a web app signs in over HTTP
//! and subscribes, the user agrees and sends it an analysis with the real
//! `yap-mcp send-analysis`, and a receiver gets it over real TLS.
//!
//! Made up: the web app, the user's answers, the voice, and the receiver,
//! which is on this PC with a certificate made for the test. `Street` says
//! the receiver's name leads to a public address and connects to this PC
//! instead. Nothing goes to the internet, and yap isn't needed.

mod common;

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use common::web::*;
use common::*;
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use yap_mcp::engine::Engine;
use yap_mcp::events::Sent;
use yap_mcp::notify::{Desk, Https, Network};
use yap_mcp::permission::{Answer, Ask, Question};
use yap_mcp::plugins::Plugins;
use yap_mcp::remote::{Grants, router};
use yap_mcp::server::{Setup, YapServer};
use yap_mcp::store::Store;
use yap_voice::{render, synth};

const NAME: &str = "hooks.example.com";
const URL: &str = "https://hooks.example.com/callback/1?x=2";

#[derive(Clone)]
struct Street {
    port: u16,
    leads_to: Arc<Mutex<IpAddr>>,
}

impl Network for Street {
    fn look_up(&self, host: &str) -> io::Result<Vec<IpAddr>> {
        assert_eq!(host, NAME);
        Ok(vec![*self.leads_to.lock().unwrap()])
    }

    fn dial(&self, addresses: &[IpAddr]) -> io::Result<TcpStream> {
        assert_eq!(addresses, [*self.leads_to.lock().unwrap()]);
        TcpStream::connect(("127.0.0.1", self.port))
    }
}

struct Message {
    line: String,
    headers: HashMap<String, String>,
    body: String,
}

/// What the receiver answers to an event.
#[derive(Clone, Copy)]
enum Then {
    Status(u16),
    Silence,
}

struct Receiver {
    street: Street,
    certificate: Vec<u8>,
    got: Arc<Mutex<Vec<Message>>>,
    then: Arc<Mutex<Vec<Then>>>,
}

impl Receiver {
    /// With a certificate for `name`. Any cipher will do on this PC.
    #[expect(deprecated)]
    fn start(name: &str) -> Self {
        let made = rcgen::generate_simple_self_signed([name.to_owned()]).unwrap();
        let certificate = made.cert.der().to_vec();
        let key = rustls::pki_types::PrivateKeyDer::Pkcs8(made.signing_key.serialize_der().into());
        let config = Arc::new(
            rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![made.cert.der().clone()], key)
            .unwrap(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let street = Street {
            port: listener.local_addr().unwrap().port(),
            leads_to: Arc::new(Mutex::new("93.184.215.14".parse().unwrap())),
        };
        let (got, then) = (Arc::default(), Arc::default());
        let (all, next) = (Arc::clone(&got), Arc::clone(&then));
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let line = rustls::ServerConnection::new(Arc::clone(&config)).unwrap();
                // A broken greeting is for the other side to report.
                let _ = Self::answer(rustls::StreamOwned::new(line, stream), &all, &next);
            }
        });
        Self {
            street,
            certificate,
            got,
            then,
        }
    }

    fn answer(
        mut stream: rustls::StreamOwned<rustls::ServerConnection, TcpStream>,
        all: &Mutex<Vec<Message>>,
        next: &Mutex<Vec<Then>>,
    ) -> io::Result<()> {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte)?;
            head.push(byte[0]);
        }
        let head = String::from_utf8(head).unwrap();
        let mut lines = head.lines();
        let line = lines.next().unwrap().to_owned();
        let headers: HashMap<_, _> = lines
            .filter_map(|l| l.split_once(": "))
            .map(|(k, v)| (k.to_lowercase(), v.to_owned()))
            .collect();
        let mut body = vec![0; headers["content-length"].parse().unwrap()];
        stream.read_exact(&mut body)?;
        let body = String::from_utf8(body).unwrap();
        let said: Value = serde_json::from_str(&body).unwrap();
        all.lock().unwrap().push(Message {
            line,
            headers,
            body,
        });
        let (status, text) = if said["type"] == "verification" {
            (200, json!({ "challenge": said["challenge"] }).to_string())
        } else {
            let mut next = next.lock().unwrap();
            let then = if next.is_empty() {
                Then::Status(202)
            } else {
                next.remove(0)
            };
            match then {
                Then::Status(status) => (status, String::new()),
                Then::Silence => {
                    drop(next);
                    // Until the other side gives up.
                    return stream.read_exact(&mut [0]);
                }
            }
        };
        // In pieces, as many servers do.
        write!(
            stream,
            "HTTP/1.1 {status} x\r\nLocation: https://elsewhere.example/\r\nTransfer-Encoding: chunked\r\n\r\n{}0\r\n\r\n",
            if text.is_empty() {
                String::new()
            } else {
                format!("{:x}\r\n{text}\r\n", text.len())
            }
        )?;
        stream.conn.send_close_notify();
        stream.flush()
    }

    fn post(&self, trusted: bool) -> Https<Street> {
        let mut tls = native_tls::TlsConnector::builder();
        if trusted {
            tls.add_root_certificate(native_tls::Certificate::from_der(&self.certificate).unwrap());
        }
        Https::with(
            self.street.clone(),
            tls,
            tokio::runtime::Handle::current(),
            Duration::from_secs(2),
        )
        .unwrap()
    }

    fn count(&self) -> usize {
        self.got.lock().unwrap().len()
    }
}

/// The user: picks the right number, and answers as told.
struct User {
    pc: AtThePc,
    says: Mutex<Answer>,
    asked: Mutex<Vec<Question>>,
}

impl Ask for User {
    fn ask(&self, question: &Question) -> Answer {
        self.asked.lock().unwrap().push(question.clone());
        *self.says.lock().unwrap()
    }

    fn pair(&self, app: &str, numbers: &[String; 3]) -> Option<usize> {
        self.pc.pair(app, numbers)
    }
}

struct Serve {
    folder: tempfile::TempDir,
    user: Arc<User>,
    desk: Arc<Desk>,
    grants: Grants,
    port: u16,
}

impl Serve {
    async fn start(post: Https<Street>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("mcp.json"), "{}").unwrap();
        std::fs::write(folder.path().join("plugins.json"), "[]").unwrap();
        let voice = folder.path().join("private name.wav");
        let wav = render::wav(&synth::voice(48_000, 5.0, &synth::Voice::default()));
        std::fs::write(&voice, wav).unwrap();
        let store = Store::open(folder.path().into()).unwrap();
        let grants = Grants::new(folder.path());
        let user = Arc::new(User {
            pc: AtThePc {
                page: Mutex::default(),
                right: true.into(),
            },
            says: Mutex::new(Answer::Once),
            asked: Mutex::default(),
        });
        let desk = Arc::new(Desk::new(
            Box::new(post),
            user.clone(),
            store.clone(),
            grants.clone(),
            Duration::from_millis(10),
        ));
        let server = YapServer::new(Setup {
            engine: Engine::new(r"\\.\pipe\yap-mcp-test.nobody"),
            plugins: Plugins {
                list: folder.path().join("plugins.json"),
                worker: YAP_MCP.into(),
            },
            store,
            ask: user.clone(),
        });
        let app = router(
            "https://mcp.example.com".into(),
            server,
            user.clone(),
            grants.clone(),
            Some(desk.clone()),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            folder,
            user,
            desk,
            grants,
            port,
        }
    }

    /// A web app that is signed in: its token.
    async fn web_app(&self) -> String {
        let port = self.port;
        let body = json!({ "redirect_uris": [BACK] }).to_string();
        let made = http(port, "POST", "/register", JSON, &body).await.json();
        let client = made["client_id"].as_str().unwrap();
        let back = sign_in(port, &self.user.pc, client).await;
        let code = part(&back, "code").unwrap();
        let ask = format!(
            "grant_type=authorization_code&client_id={client}&code={code}&redirect_uri={BACK}&code_verifier={VERIFIER}"
        );
        let got = http(port, "POST", "/token", FORM, &ask).await.json();
        got["access_token"].as_str().unwrap().to_owned()
    }

    async fn rpc(&self, token: &str, method: &str, params: Value) -> Value {
        let with = format!(
            "Authorization: Bearer {token}\r\nAccept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2025-11-25\r\n{JSON}"
        );
        let body =
            json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string();
        http(self.port, "POST", "/mcp", &with, &body).await.json()
    }

    /// What the user does by hand, with the real program.
    fn yap_mcp(&self, args: &[&str]) -> String {
        let done = Command::new(YAP_MCP)
            .args(["--pipe", r"\\.\pipe\yap-mcp-test.nobody", "--data"])
            .arg(self.folder.path())
            .arg("--plugins")
            .arg(self.folder.path().join("plugins.json"))
            .args(args)
            .output()
            .unwrap();
        assert!(done.status.success(), "{args:?}: {done:?}");
        String::from_utf8(done.stdout).unwrap()
    }

    fn send(&self, more: &[&str]) -> String {
        let voice = self.folder.path().join("private name.wav");
        let voice = voice.to_string_lossy();
        let mut args = vec!["send-analysis", &*voice, "polishedRap"];
        args.extend(more);
        let said = self.yap_mcp(&args);
        said.split_whitespace().next().unwrap().to_owned()
    }

    async fn deliver(&self) -> Vec<Sent> {
        let desk = self.desk.clone();
        let sent = tokio::task::spawn_blocking(move || desk.deliver());
        sent.await.unwrap().into_iter().map(|s| s.1).collect()
    }

    fn asked(&self) -> usize {
        self.user.asked.lock().unwrap().len()
    }
}

fn wish(byte: u8, arguments: Value) -> Value {
    json!({ "name": "analysis.completed", "arguments": arguments, "cursor": null, "delivery": {
        "mode": "webhook", "url": URL, "secret": format!("whsec_{}", BASE64.encode([byte; 32])) } })
}

/// Checked apart from the code that signs.
fn signed_with(got: &Message, byte: u8) -> bool {
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(&[byte; 32]).unwrap();
    let (id, at) = (
        &got.headers["webhook-id"],
        &got.headers["webhook-timestamp"],
    );
    mac.update(format!("{id}.{at}.{}", got.body).as_bytes());
    let right = format!("v1,{}", BASE64.encode(mac.finalize().into_bytes()));
    got.headers["webhook-signature"]
        .split(' ')
        .any(|s| s == right)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_analysis_goes_only_to_the_app_the_user_sends_it_to() {
    let receiver = Receiver::start(NAME);
    let yap = Serve::start(receiver.post(true)).await;
    let token = yap.web_app().await;

    // Offered to both kinds of client, and only behind the sign-in.
    let hello = json!({ "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": { "name": "x", "version": "1" } });
    let hello = yap.rpc(&token, "initialize", hello).await;
    assert_eq!(hello["result"]["capabilities"]["events"], json!({}));
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "events/list", "params": { "_meta": {
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": { "name": "x", "version": "1" },
        "io.modelcontextprotocol/clientCapabilities": {} } } });
    let modern = |token: &str, method: &str| {
        let with = format!(
            "Authorization: Bearer {token}\r\nAccept: application/json, text/event-stream\r\nMCP-Protocol-Version: 2026-07-28\r\nMcp-Method: {method}\r\n{JSON}"
        );
        let mut body = body.clone();
        body["method"] = json!(method);
        async move { http(yap.port, "POST", "/mcp", &with, &body.to_string()).await }
    };
    let found = modern(&token, "server/discover").await.json();
    assert_eq!(
        found["result"]["capabilities"]["events"],
        json!({}),
        "{found}"
    );
    let list = modern(&token, "events/list").await.json();
    assert_eq!(
        list["result"]["events"][0]["name"], "analysis.completed",
        "{list}"
    );
    assert_eq!(modern("wrong", "events/list").await.status, 401);
    assert_eq!(
        yap.rpc(&token, "events/else", json!({})).await["error"]["code"],
        -32601
    );

    // A no is a no, and nothing was sent anywhere.
    *yap.user.says.lock().unwrap() = Answer::No;
    let no = yap
        .rpc(&token, "events/subscribe", wish(1, json!({})))
        .await;
    assert!(no["error"]["message"].as_str().unwrap().contains("said no"));
    let bad = yap
        .rpc(&token, "events/subscribe", json!({ "name": "x" }))
        .await;
    assert_eq!(bad["error"]["code"], -32602);
    assert_eq!(
        (receiver.count(), yap.asked()),
        (0, 1),
        "nonsense isn't asked"
    );

    // A yes, after the receiver shows it wants this.
    *yap.user.says.lock().unwrap() = Answer::Once;
    let first = yap
        .rpc(&token, "events/subscribe", wish(1, json!({})))
        .await;
    let id = first["result"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{first}"))
        .to_owned();
    assert!(first["result"]["refreshBefore"].is_string() && first["result"]["cursor"].is_null());
    {
        let asked = yap.user.asked.lock().unwrap();
        let question = &asked[1];
        assert!(question.title.contains("Claude") && !question.can_last);
        assert!(question.details[0].contains("hooks.example.com/callback/1"));
        let got = receiver.got.lock().unwrap();
        assert_eq!(got[0].line, "POST /callback/1?x=2 HTTP/1.1");
        assert_eq!(got[0].headers["host"], NAME);
        assert!(signed_with(&got[0], 1));
    }
    // The same again isn't asked again, by the user or the receiver.
    let again = yap
        .rpc(&token, "events/subscribe", wish(2, json!({})))
        .await;
    assert_eq!(again["result"]["id"], json!(id));
    assert_eq!((receiver.count(), yap.asked()), (1, 2));

    // Not sent to anyone, or to someone else: it stays here.
    let own = yap.send(&[]);
    let other = yap.send(&["--to", "chatgpt"]);
    assert!(yap.deliver().await.is_empty());
    let read = |job: &str| {
        let job = json!({ "name": "get_job", "arguments": { "jobId": job } });
        yap.rpc(&token, "tools/call", job)
    };
    assert_ne!(read(&own).await["result"]["isError"], true);
    assert_eq!(
        read(&other).await["result"]["isError"],
        true,
        "not for this app"
    );
    assert_eq!(receiver.count(), 1);

    // Sent to it: told once, at the second try, signed with both secrets.
    receiver.then.lock().unwrap().push(Then::Status(503));
    let job = yap.send(&["--to", "claude"]);
    assert_eq!(yap.deliver().await, [Sent::Delivered { attempts: 2 }]);
    assert!(yap.deliver().await.is_empty());
    {
        let got = receiver.got.lock().unwrap();
        assert_eq!(got.len(), 3);
        assert_eq!(got[1].headers["webhook-id"], got[2].headers["webhook-id"]);
        let event = &got[2];
        assert!(signed_with(event, 1) && signed_with(event, 2) && !signed_with(event, 3));
        assert_eq!(event.headers["x-mcp-subscription-id"], id);
        let said: Value = serde_json::from_str(&event.body).unwrap();
        assert_eq!(said["eventId"], json!(event.headers["webhook-id"]));
        assert_eq!(said["data"]["jobId"], json!(job));
        assert_eq!(said["data"]["goal"], "polishedRap");
        assert!(said["data"]["analysis"].is_object());
        for private in ["private", "rec-", "sharedWith", ".wav", ":\\"] {
            assert!(!event.body.contains(private), "{private}");
        }
    }
    // And with that ID the agent reads it.
    let result = read(&job).await;
    assert_eq!(
        result["result"]["structuredContent"]["id"],
        json!(job),
        "{result}"
    );
    let history = std::fs::read_to_string(yap.folder.path().join("history.jsonl")).unwrap();
    assert!(history.contains("it was told, at attempt 2") && !history.contains("whsec_"));

    // Unsubscribed, it hears nothing.
    let params = wish(1, json!({}));
    assert_eq!(
        yap.rpc(&token, "events/unsubscribe", params).await["result"],
        json!({})
    );
    yap.send(&["--to", "claude"]);
    assert!(yap.deliver().await.is_empty());
    assert_eq!(receiver.count(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_stops_with_a_pause_a_sign_out_and_a_new_place() {
    let receiver = Receiver::start(NAME);
    let yap = Serve::start(receiver.post(true)).await;
    let (token, second) = (yap.web_app().await, yap.web_app().await);
    let goal = json!({ "goal": "clearSpeech" });
    for (token, arguments) in [(&token, json!({})), (&second, goal)] {
        let made = yap.rpc(token, "events/subscribe", wish(1, arguments)).await;
        assert!(made["result"]["id"].is_string(), "{made}");
    }
    // Two sign-ins of the same app don't share; one wants another goal.
    yap.send(&["--to", "claude"]);
    assert_eq!(yap.deliver().await, [Sent::Delivered { attempts: 1 }]);
    let before = receiver.count();

    // Redirects are not followed, and no answer counts as a failure.
    receiver.then.lock().unwrap().push(Then::Status(302));
    yap.send(&["--to", "claude"]);
    assert_eq!(yap.deliver().await, [Sent::Failed("they redirect".into())]);
    receiver.then.lock().unwrap().push(Then::Silence);
    yap.send(&["--to", "claude"]);
    assert_eq!(yap.deliver().await, [Sent::Delivered { attempts: 2 }]);
    assert_eq!(receiver.count(), before + 3);

    // The name leads into the home network now.
    *receiver.street.leads_to.lock().unwrap() = "192.168.1.1".parse().unwrap();
    yap.send(&["--to", "claude"]);
    assert_eq!(
        yap.deliver().await,
        [Sent::Failed("forbidden_address".into())]
    );
    *receiver.street.leads_to.lock().unwrap() = "93.184.215.14".parse().unwrap();

    // Paused: nothing goes out, not later either, and nobody subscribes.
    yap.yap_mcp(&["pause"]);
    yap.send(&["--to", "claude"]);
    assert!(yap.deliver().await.is_empty());
    let no = yap
        .rpc(&token, "events/subscribe", wish(1, json!({})))
        .await;
    assert!(no["error"]["message"].as_str().unwrap().contains("paused"));
    yap.yap_mcp(&["resume"]);
    assert!(yap.deliver().await.is_empty());

    // Signed out.
    yap.yap_mcp(&["web-apps", "forget"]);
    assert!(yap.grants.all().unwrap().is_empty());
    yap.send(&["--to", "claude"]);
    assert!(yap.deliver().await.is_empty());
    assert_eq!(receiver.count(), before + 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_receiver_that_cannot_prove_its_name_gets_nothing() {
    // Another name on the certificate, and one that nobody vouches for.
    for (name, trusted) in [("other.example.com", true), (NAME, false)] {
        let receiver = Receiver::start(name);
        let yap = Serve::start(receiver.post(trusted)).await;
        let token = yap.web_app().await;
        let no = yap
            .rpc(&token, "events/subscribe", wish(1, json!({})))
            .await;
        assert_eq!(no["error"]["code"], -32015, "{no}");
        assert_eq!(no["error"]["data"]["reason"], "unreachable");
        assert_eq!(receiver.count(), 0);
        yap.send(&["--to", "claude"]);
        assert!(yap.deliver().await.is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_is_flooded_with_questions() {
    let receiver = Receiver::start(NAME);
    let yap = Serve::start(receiver.post(true)).await;
    let token = yap.web_app().await;
    *yap.user.says.lock().unwrap() = Answer::No;
    for n in 0..8 {
        let wish = wish(1, json!({ "goal": format!("goal {n}") }));
        assert_eq!(
            yap.rpc(&token, "events/subscribe", wish).await["error"]["code"],
            -32000
        );
    }
    assert_eq!((yap.asked(), receiver.count()), (5, 0));
}
