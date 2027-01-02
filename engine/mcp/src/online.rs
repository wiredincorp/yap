//! `yap-mcp online`: lets web apps in through yap's relay (`mcp-relay/`), so
//! nobody has to set up an address of their own. Off until the user turns it
//! on in yap.
//!
//! This PC connects out to the relay and keeps that one line open; nothing
//! listens here. The relay hands over the calls that are for this PC, and
//! [`Relayed`] asks the user, makes the tokens and checks them, as it does
//! without a relay. The relay keeps none of it, but what passes through it is
//! not hidden from it.
//!
//! It runs as long as yap does.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use http_body_util::{BodyExt, Empty, Limited};
use hyper::body::Bytes;
use hyper::header::{AUTHORIZATION, HeaderValue};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Error as LineError, Message};
use url::Url;

use crate::remote::Relayed;

/// The address people give their web app, and the relay's.
pub const PUBLIC: &str = "https://mcp.yap.rip";

const PATIENCE: Duration = Duration::from_secs(10);
/// Often enough that nothing on the way closes a quiet line.
const BEAT: Duration = Duration::from_secs(45);
/// A call of a megabyte, with every letter escaped.
const MOST_CALL: usize = 8 * 1024 * 1024;
const LONGEST_PAUSE: Duration = Duration::from_secs(300);
/// What the relay says to a line when a newer one took its place.
const REPLACED: u16 = 4001;

/// What the relay knows this PC by. The key is this PC's alone.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Known {
    pub pc: String,
    key: String,
}

/// `relay.json`. While it is there, web apps are let in.
#[derive(Clone)]
pub struct KnownFile(PathBuf);

impl KnownFile {
    pub fn new(folder: &Path) -> Self {
        Self(folder.join("relay.json"))
    }

    pub fn read(&self) -> Result<Option<Known>, String> {
        match std::fs::read(&self.0) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| format!("{} can't be read: {e}", self.0.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn save(&self, known: &Known) -> Result<(), String> {
        let text = serde_json::to_vec_pretty(known).map_err(|e| e.to_string())?;
        let new = self.0.with_extension("json.new");
        std::fs::write(&new, text)
            .and_then(|()| std::fs::rename(&new, &self.0))
            .map_err(|e| e.to_string())
    }

    pub fn forget(&self) -> Result<(), String> {
        match std::fs::remove_file(&self.0) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}

/// Held by the one that is online. `None` while another is.
pub fn only_one(folder: &Path) -> Option<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(folder.join("online.lock"))
        .ok()
}

/// Why it isn't worth trying again.
#[derive(Debug, PartialEq)]
pub enum Ended {
    /// Another copy of yap-mcp took over.
    Replaced,
    /// The relay doesn't know this PC any more.
    Unknown,
}

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

pub struct Relay {
    at: Url,
    tls: tokio_native_tls::TlsConnector,
}

/// Over HTTPS, or to this PC for tests.
fn safe(url: &Url) -> bool {
    match url.scheme() {
        "https" | "wss" => true,
        "http" | "ws" => url.host_str() == Some("127.0.0.1"),
        _ => false,
    }
}

fn why(status: u16, said: &Value) -> String {
    let said = said["error"].as_str().unwrap_or("no reason given");
    format!("yap's web address said no: {said} ({status})")
}

impl Relay {
    pub fn new(at: &str) -> Result<Self, String> {
        let at = Url::parse(at).map_err(|e| e.to_string())?;
        if !safe(&at) {
            return Err("the relay has to be reached over https".into());
        }
        let tls = native_tls::TlsConnector::builder()
            .min_protocol_version(Some(native_tls::Protocol::Tlsv12))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            at,
            tls: tls.into(),
        })
    }

    async fn dial(&self, url: &Url) -> Result<Box<dyn Stream>, String> {
        if !safe(url) {
            return Err("the relay has to be reached over https".into());
        }
        let host = url.host_str().ok_or("it has no host")?;
        let port = url.port_or_known_default().ok_or("it has no port")?;
        let stream = TcpStream::connect((host, port))
            .await
            .map_err(|e| format!("{host} can't be reached: {e}"))?;
        if matches!(url.scheme(), "http" | "ws") {
            return Ok(Box::new(stream));
        }
        let stream = self
            .tls
            .connect(host, stream)
            .await
            .map_err(|e| format!("no secure connection to {host}: {e}"))?;
        Ok(Box::new(stream))
    }

    async fn ask(
        &self,
        method: &str,
        path: &str,
        known: Option<&Known>,
    ) -> Result<(u16, Value), String> {
        let asked = async {
            let stream = self.dial(&self.at).await?;
            let (mut sender, line) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
                .await
                .map_err(|e| e.to_string())?;
            let mut task = tokio::task::JoinSet::new();
            task.spawn(line);
            let mut request = hyper::Request::builder()
                .method(method)
                .uri(path)
                .header(
                    "host",
                    &self.at[url::Position::BeforeHost..url::Position::AfterPort],
                )
                .header("user-agent", "yap-mcp")
                .header("content-length", "0")
                .header("connection", "close");
            if let Some(known) = known {
                request = request.header(AUTHORIZATION, proof(known)?);
            }
            let request = request
                .body(Empty::<Bytes>::new())
                .map_err(|e| e.to_string())?;
            let response = sender
                .send_request(request)
                .await
                .map_err(|e| e.to_string())?;
            let status = response.status().as_u16();
            let body = Limited::new(response.into_body(), 64 * 1024)
                .collect()
                .await
                .map_err(|e| e.to_string())?;
            let said = serde_json::from_slice(&body.to_bytes()).unwrap_or_default();
            Ok((status, said))
        };
        timeout(PATIENCE, asked)
            .await
            .unwrap_or_else(|_| Err("yap's web address took too long".into()))
    }

    /// Makes this PC known to the relay.
    pub async fn join(&self) -> Result<Known, String> {
        match self.ask("POST", "/pc/new", None).await? {
            (201, said) => serde_json::from_value(said).map_err(|e| e.to_string()),
            (status, said) => Err(why(status, &said)),
        }
    }

    /// A code to type on the page a web app opens. `None` while this PC isn't
    /// connected.
    pub async fn code(&self, known: &Known) -> Result<Option<String>, String> {
        match self.ask("POST", "/pc/code", Some(known)).await? {
            (201, said) => said["code"]
                .as_str()
                .map(|code| Some(code.to_owned()))
                .ok_or_else(|| "yap's web address gave no code".into()),
            (409, _) => Ok(None),
            (status, said) => Err(why(status, &said)),
        }
    }

    /// Stays connected, and answers what comes.
    pub async fn stay(&self, known: &Known, pc: Arc<Relayed>) -> Ended {
        let mut pause = Duration::from_secs(1);
        loop {
            let since = Instant::now();
            match self.hold(known, &pc).await {
                Ok(Some(ended)) => return ended,
                Ok(None) => {}
                Err(error) => eprintln!("yap-mcp: {error}"),
            }
            if since.elapsed() > Duration::from_secs(60) {
                pause = Duration::from_secs(1);
            }
            // Not every PC at the same moment after the relay was away.
            let mut byte = [0u8];
            let _ = getrandom::fill(&mut byte);
            tokio::time::sleep(pause.mul_f32(0.5 + f32::from(byte[0]) / 255.0)).await;
            pause = (pause * 2).min(LONGEST_PAUSE);
        }
    }

    /// One line, until it breaks.
    async fn hold(&self, known: &Known, pc: &Arc<Relayed>) -> Result<Option<Ended>, String> {
        let (status, said) = self.ask("GET", "/pc/where", None).await?;
        let Some(line) = said["line"].as_str().filter(|_| status == 200) else {
            return Err(why(status, &said));
        };
        let at = Url::parse(line).map_err(|e| e.to_string())?;
        let mut request = line.into_client_request().map_err(|e| e.to_string())?;
        request.headers_mut().insert(AUTHORIZATION, proof(known)?);
        let config = WebSocketConfig::default()
            .max_message_size(Some(MOST_CALL))
            .max_frame_size(Some(MOST_CALL));
        let greeted = timeout(PATIENCE, async {
            let stream = self.dial(&at).await?;
            Ok::<_, String>(
                tokio_tungstenite::client_async_with_config(request, stream, Some(config)).await,
            )
        });
        let mut line = match greeted.await {
            Err(_) => return Err("yap's web address took too long".into()),
            Ok(Err(error)) => return Err(error),
            Ok(Ok(Err(LineError::Http(said)))) if said.status().as_u16() == 401 => {
                return Ok(Some(Ended::Unknown));
            }
            Ok(Ok(Err(error))) => return Err(error.to_string()),
            Ok(Ok(Ok((line, _)))) => line,
        };
        let (done, mut answers) = tokio::sync::mpsc::channel::<String>(16);
        let mut beat = tokio::time::interval(BEAT);
        let mut unheard = 0;
        loop {
            tokio::select! {
                got = line.next() => match got {
                    Some(Ok(Message::Text(text))) => {
                        unheard = 0;
                        let question: Value =
                            serde_json::from_str(&text).map_err(|e| e.to_string())?;
                        let (pc, done) = (pc.clone(), done.clone());
                        // Goes on when the line breaks: a change that was
                        // begun is finished.
                        tokio::spawn(async move {
                            let answer = pc.answer(&question).await.to_string();
                            let _ = done.send(answer).await;
                        });
                    }
                    Some(Ok(Message::Close(said))) => {
                        let replaced = said.is_some_and(|s| u16::from(s.code) == REPLACED);
                        return Ok(replaced.then_some(Ended::Replaced));
                    }
                    Some(Ok(_)) => unheard = 0,
                    Some(Err(error)) => return Err(error.to_string()),
                    None => return Ok(None),
                },
                Some(answer) = answers.recv() => {
                    line.send(Message::text(answer)).await.map_err(|e| e.to_string())?;
                }
                _ = beat.tick() => {
                    if unheard >= 2 {
                        return Err("the line went quiet".into());
                    }
                    unheard += 1;
                    line.send(Message::Ping(Bytes::new())).await.map_err(|e| e.to_string())?;
                }
            }
        }
    }
}

fn proof(known: &Known) -> Result<HeaderValue, String> {
    let mut value = HeaderValue::from_str(&format!("Bearer {}.{}", known.pc, known.key))
        .map_err(|_| "relay.json holds something that is no key")?;
    value.set_sensitive(true);
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_only_goes_out_over_https() {
        assert!(Relay::new(PUBLIC).is_ok());
        for bad in [
            "http://mcp.yap.rip",
            "ws://mcp.yap.rip",
            "http://127.0.0.1.example",
            "ftp://x",
            "x",
        ] {
            assert!(Relay::new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn one_at_a_time_and_off_when_the_file_is_gone() {
        let folder = tempfile::tempdir().unwrap();
        let first = only_one(folder.path());
        assert!(first.is_some());
        assert!(only_one(folder.path()).is_none());
        drop(first);
        assert!(only_one(folder.path()).is_some());

        let file = KnownFile::new(folder.path());
        assert!(file.read().unwrap().is_none());
        let known = Known {
            pc: "a".into(),
            key: "b".into(),
        };
        file.save(&known).unwrap();
        assert!(file.read().unwrap() == Some(known));
        file.forget().unwrap();
        file.forget().unwrap();
        assert!(file.read().unwrap().is_none());
    }
}
