//! Events for web apps that came in through `yap-mcp serve --events`: who may
//! subscribe, when an analysis goes out, and the HTTPS that carries it. What
//! a message looks like is in [`events`](crate::events).
//!
//! A subscription starts only after the user agrees in a window on this PC.
//! Later only an analysis goes out that the user sent to that very app with
//! `yap-mcp send-analysis --to`. Subscriptions live in memory: they end with
//! the server, and when the web app is signed out.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};

use crate::dialog::plain;
use crate::events::{Hub, Letter, Post, RpcError, Sent};
use crate::permission::{Answer, Ask, Policy, Question};
use crate::remote::Grants;
use crate::store::Store;
use crate::unix_seconds;

/// For one message, from the greeting to the last byte of the answer.
const PATIENCE: Duration = Duration::from_secs(10);
const MOST_ANSWER: usize = 64 * 1024;
/// Windows web apps could make appear, in ten minutes.
const MOST_QUESTIONS: usize = 5;

/// Looks names up and opens connections. The real one is [`Internet`].
pub trait Network: Send + Sync {
    fn look_up(&self, host: &str) -> io::Result<Vec<IpAddr>>;
    /// To one of these addresses, which were checked.
    fn dial(&self, addresses: &[IpAddr]) -> io::Result<TcpStream>;
}

pub struct Internet;

impl Network for Internet {
    fn look_up(&self, host: &str) -> io::Result<Vec<IpAddr>> {
        Ok((host, 443).to_socket_addrs()?.map(|a| a.ip()).collect())
    }

    fn dial(&self, addresses: &[IpAddr]) -> io::Result<TcpStream> {
        let mut last = io::ErrorKind::AddrNotAvailable.into();
        for ip in addresses.iter().take(4) {
            match TcpStream::connect_timeout(&SocketAddr::new(*ip, 443), PATIENCE / 4) {
                Ok(stream) => return Ok(stream),
                Err(error) => last = error,
            }
        }
        Err(last)
    }
}

/// HTTPS with the certificates Windows trusts, never through a redirect.
/// Blocks; not for a thread that runs async work.
pub struct Https<N> {
    network: N,
    tls: tokio_native_tls::TlsConnector,
    runtime: tokio::runtime::Handle,
    patience: Duration,
}

impl Https<Internet> {
    pub fn new(runtime: tokio::runtime::Handle) -> Result<Self, String> {
        Self::with(
            Internet,
            native_tls::TlsConnector::builder(),
            runtime,
            PATIENCE,
        )
    }
}

impl<N: Network> Https<N> {
    /// For tests: a network and a certificate of their own.
    pub fn with(
        network: N,
        mut tls: native_tls::TlsConnectorBuilder,
        runtime: tokio::runtime::Handle,
        patience: Duration,
    ) -> Result<Self, String> {
        let tls = tls
            .min_protocol_version(Some(native_tls::Protocol::Tlsv12))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            network,
            tls: tls.into(),
            runtime,
            patience,
        })
    }

    async fn send(&self, stream: TcpStream, letter: &Letter) -> Result<(u16, String), String> {
        let host = letter.url.host_str().ok_or("it has no host")?;
        stream.set_nonblocking(true).map_err(|e| e.to_string())?;
        let stream = tokio::net::TcpStream::from_std(stream).map_err(|e| e.to_string())?;
        // The certificate has to be for the name, whatever the address was.
        let stream = self
            .tls
            .connect(host, stream)
            .await
            .map_err(|e| format!("no secure connection: {e}"))?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|e| e.to_string())?;
        let mut request = hyper::Request::post(&letter.url[url::Position::BeforePath..])
            .header("host", host)
            .header("user-agent", "yap-mcp")
            .header("connection", "close");
        for (name, value) in &letter.headers {
            request = request.header(*name, value);
        }
        let request = request
            .body(Full::new(Bytes::from(letter.body.clone())))
            .map_err(|e| e.to_string())?;
        // Ends with this set, also when the time is up.
        let mut line = tokio::task::JoinSet::new();
        line.spawn(connection);
        let response = sender
            .send_request(request)
            .await
            .map_err(|e| e.to_string())?;
        let status = response.status().as_u16();
        // One that is too long is as good as none; the status still counts.
        let body = Limited::new(response.into_body(), MOST_ANSWER)
            .collect()
            .await
            .map(|b| String::from_utf8_lossy(&b.to_bytes()).into_owned())
            .unwrap_or_default();
        Ok((status, body))
    }
}

impl<N: Network> Post for Https<N> {
    fn look_up(&self, host: &str) -> Result<Vec<IpAddr>, String> {
        self.network.look_up(host).map_err(|e| e.to_string())
    }

    fn post(&self, letter: &Letter) -> Result<(u16, String), String> {
        let stream = self
            .network
            .dial(&letter.addresses)
            .map_err(|e| e.to_string())?;
        self.runtime.block_on(async {
            tokio::time::timeout(self.patience, self.send(stream, letter))
                .await
                .unwrap_or_else(|_| Err("it took too long".into()))
        })
    }
}

/// Where web apps subscribe. All of it blocks.
pub struct Desk {
    post: Box<dyn Post + Send + Sync>,
    ask: Arc<dyn Ask>,
    store: Store,
    grants: Grants,
    /// By the ID of a grant, each with a lock of its own: a slow receiver
    /// holds up only its own web app.
    hubs: Mutex<HashMap<String, Arc<Mutex<Hub>>>>,
    /// Analyses that had their one chance to go out.
    told: Mutex<HashSet<String>>,
    asking: AtomicBool,
    questions: Mutex<VecDeque<Instant>>,
    /// Between the first two attempts; longer each time after.
    pause: Duration,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn refusal(why: impl Into<String>) -> RpcError {
    RpcError {
        code: -32000,
        message: why.into(),
        data: Value::Null,
    }
}

/// Stops between two attempts when the user pauses or signs the app out.
struct Watched<'a> {
    desk: &'a Desk,
    owner: &'a str,
}

impl Post for Watched<'_> {
    fn look_up(&self, host: &str) -> Result<Vec<IpAddr>, String> {
        self.desk.may(self.owner)?;
        self.desk.post.look_up(host)
    }

    fn post(&self, letter: &Letter) -> Result<(u16, String), String> {
        self.desk.may(self.owner)?;
        self.desk.post.post(letter)
    }
}

impl Desk {
    pub fn new(
        post: Box<dyn Post + Send + Sync>,
        ask: Arc<dyn Ask>,
        store: Store,
        grants: Grants,
        pause: Duration,
    ) -> Self {
        // What was sent before this started is not news.
        let told = store.job_ids().into_iter().collect();
        Self {
            post,
            ask,
            store,
            grants,
            hubs: Mutex::default(),
            told: Mutex::new(told),
            asking: false.into(),
            questions: Mutex::default(),
            pause,
        }
    }

    /// Whether anything may be sent for this web app right now.
    fn may(&self, owner: &str) -> Result<(), String> {
        // Rules that can't be read allow nothing.
        if Policy::load(&self.store.policy_file())?.paused {
            return Err("yap-mcp is paused on the user's PC".into());
        }
        if !self.grants.all()?.iter().any(|g| g.id == owner) {
            return Err("this web app was signed out".into());
        }
        Ok(())
    }

    fn hub(&self, owner: &str) -> Arc<Mutex<Hub>> {
        Arc::clone(lock(&self.hubs).entry(owner.into()).or_default())
    }

    fn log(&self, app: &str, what: &str, more: (&str, Value)) {
        self.store.remember(json!({
            "client": format!("{app} on the web"), "tool": "events", "what": what, more.0: more.1,
        }));
    }

    /// One `events/...` request of the web app that holds the grant `owner`.
    pub fn request(
        &self,
        owner: &str,
        app: &str,
        method: &str,
        params: &Value,
    ) -> Result<Value, RpcError> {
        match method {
            "events/list" => Ok(Hub::list()),
            "events/subscribe" => self.subscribe(owner, app, params),
            // Always possible, paused or not.
            "events/unsubscribe" => Ok(lock(&self.hub(owner)).unsubscribe(owner, params)),
            _ => Err(RpcError {
                code: -32601,
                message: "there is no such method".into(),
                data: Value::Null,
            }),
        }
    }

    fn subscribe(&self, owner: &str, app: &str, params: &Value) -> Result<Value, RpcError> {
        self.may(owner).map_err(refusal)?;
        let (wanted, hub) = (Hub::read(params)?, self.hub(owner));
        // More of the same was agreed to before; anything else is asked for.
        let known = lock(&hub).has(owner, &wanted, unix_seconds());
        if !known {
            let agreed = self.agree(app, &wanted.url, wanted.goal());
            self.log(
                app,
                "be told about analyses you send",
                ("agreed", json!(agreed.is_ok())),
            );
            agreed?;
        }
        let post = Watched { desk: self, owner };
        lock(&hub).subscribe(owner, wanted, unix_seconds(), &post)
    }

    fn agree(&self, app: &str, url: &url::Url, goal: Option<&str>) -> Result<(), RpcError> {
        if self.asking.swap(true, Ordering::AcqRel) {
            return Err(refusal("the user is being asked something already"));
        }
        let said = self.question(app, url, goal);
        self.asking.store(false, Ordering::Release);
        said
    }

    fn question(&self, app: &str, url: &url::Url, goal: Option<&str>) -> Result<(), RpcError> {
        {
            let (mut questions, now) = (lock(&self.questions), Instant::now());
            questions.retain(|at| now.duration_since(*at) < Duration::from_secs(600));
            if questions.len() >= MOST_QUESTIONS {
                return Err(refusal(
                    "the user was asked too often; try again in a few minutes",
                ));
            }
            questions.push_back(now);
        }
        let mut place = format!("{}{}", url.host_str().unwrap_or_default(), url.path());
        place.truncate(200);
        let mut details = vec![
            format!("It would be told at {place}"),
            "When: only when you send an analysis to it yourself.".into(),
            "What: the measurements, your goal and the IDs of your plugins. No audio.".into(),
            "Until: you sign it out with yap-mcp web-apps forget, or yap-mcp stops.".into(),
        ];
        if let Some(goal) = goal {
            details.push(format!("Only for the goal: {}", plain(goal, 60)));
        }
        let question = Question {
            client: format!("{app} on the web"),
            title: format!("Tell {app} when you send it an analysis?"),
            details,
            can_last: false,
        };
        match self.ask.ask(&question) {
            Answer::No => Err(refusal("the user said no")),
            Answer::Once | Answer::ForAWhile => Ok(()),
        }
    }

    /// Sends the analyses that are new since the last time to the web app the
    /// user sent each to. Every one gets this chance once: what could not go
    /// out isn't sent later when nobody expects it. It can still be read.
    pub fn deliver(&self) -> Vec<(String, Sent)> {
        let ids = self.store.job_ids();
        let new: Vec<String> = {
            let mut told = lock(&self.told);
            told.retain(|id| ids.contains(id));
            ids.into_iter()
                .filter(|id| told.insert(id.clone()))
                .collect()
        };
        let Ok(grants) = self.grants.all() else {
            return Vec::new();
        };
        lock(&self.hubs).retain(|id, _| grants.iter().any(|g| g.id == *id));
        let mut out = Vec::new();
        for job in new.iter().filter_map(|id| self.store.job(id).ok()) {
            let Some(app) = job["sharedWith"].as_str() else {
                continue;
            };
            std::thread::scope(|scope| {
                let all: Vec<_> = grants
                    .iter()
                    .filter(|g| g.app == app)
                    .filter_map(|g| {
                        let hub = Arc::clone(lock(&self.hubs).get(&g.id)?);
                        let job = &job;
                        Some(scope.spawn(move || self.one(&hub, &g.id, app, job)))
                    })
                    .collect();
                for sent in all {
                    out.extend(sent.join().unwrap_or_default());
                }
            });
        }
        out
    }

    fn one(&self, hub: &Mutex<Hub>, owner: &str, app: &str, job: &Value) -> Vec<(String, Sent)> {
        if self.may(owner).is_err() {
            return Vec::new();
        }
        let post = Watched { desk: self, owner };
        let sent = lock(hub).publish(owner, job, unix_seconds(), &post, |attempt| {
            std::thread::sleep(self.pause * 4u32.pow(attempt - 1));
        });
        for (_, how) in &sent {
            self.log(
                app,
                &format!("be told about {}", job["id"].as_str().unwrap_or("?")),
                ("result", json!(how.words())),
            );
        }
        sent
    }
}
