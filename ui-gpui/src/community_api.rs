//! How the community page reaches its service, and how one signs in to it.
//!
//! There is nothing to reach unless this copy of yap was built with an address
//! or started with one: see [`Backend`].

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::Security::Credentials::{
    CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
    CredReadW, CredWriteW,
};
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::core::{HSTRING, PWSTR};
use yap_community::service::{Method, Request, Response, Service};

/// How long an answer of the demo takes, so waiting looks like it would.
const DEMO_DELAY: Duration = Duration::from_millis(160);
/// No answer is larger; a page of presets is about 30 KB.
const MOST_ANSWER: u64 = 2 << 20;
/// How long someone may take to sign in in the browser.
const SIGN_IN_LASTS: Duration = Duration::from_secs(10 * 60);
/// What is said when there is no answer that says more.
const NO_ANSWER: &str = "The community doesn't answer right now.";

/// Where a service is: HTTPS, or a test on this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    base: String,
    pub local: bool,
}

impl Address {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim_end_matches('/');
        let (local, host) = match text.strip_prefix("https://") {
            Some(host) => (false, host),
            None => (true, text.strip_prefix("http://127.0.0.1:")?),
        };
        let plain = |c: char| c.is_ascii_alphanumeric() || ".-:".contains(c);
        let fits = if local {
            host.parse::<u16>().is_ok()
        } else {
            !host.is_empty() && host.chars().all(plain)
        };
        fits.then(|| Self {
            base: text.to_owned(),
            local,
        })
    }
}

/// Who answers the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Backend {
    /// Made-up presets in this app's memory.
    Demo,
    Http(Address),
}

impl Backend {
    /// The service this copy of yap was built for. There is none unless
    /// `YAP_COMMUNITY_API` was set then, and so no community page either.
    pub fn built_in() -> Option<Self> {
        let address = Address::parse(option_env!("YAP_COMMUNITY_API")?)?;
        (!address.local).then_some(Self::Http(address))
    }
}

/// Keeps yap from asking a service that can't answer again and again.
#[derive(Debug, Default)]
pub struct Rest {
    failures: u32,
    since: Option<Instant>,
    pub until: Option<Instant>,
}

impl Rest {
    /// The least time between two tries, also when the user asks for one.
    const LEAST: Duration = Duration::from_secs(5);
    const MOST: Duration = Duration::from_secs(30 * 60);

    pub fn is_on(&self) -> bool {
        self.until.is_some_and(|until| Instant::now() < until)
    }

    /// Whether the user may have it try right now.
    pub fn may_try(&self) -> bool {
        self.since
            .is_none_or(|since| since.elapsed() >= Self::LEAST)
    }

    /// Takes note of an answer.
    fn heard(&mut self, response: &Response) {
        if !matches!(response.status, 0 | 429 | 500..) {
            *self = Self::default();
            return;
        }
        self.failures += 1;
        // 15 s, 30 s, a minute and so on, or as long as the service says.
        let step = Duration::from_secs(15) * 2_u32.pow((self.failures - 1).min(7));
        let told = Duration::from_secs(response.wait.unwrap_or(0));
        let wait = step.max(told).min(Self::MOST);
        // Not everyone at the same moment.
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH);
        let nanos = nanos.map_or(0, |time| time.subsec_nanos());
        let now = Instant::now();
        self.since = Some(now);
        self.until = Some(now + wait + wait / 5 * (nanos % 1000) / 1000);
    }

    /// When it tries again, for the user.
    pub fn words(&self) -> Option<String> {
        let left = self.until?.checked_duration_since(Instant::now())?;
        let minutes = left.as_secs().div_ceil(60);
        Some(match minutes {
            0 | 1 => "Tries again in a minute.".to_owned(),
            minutes => format!("Tries again in {minutes} minutes."),
        })
    }
}

/// The service, and who the user is there.
pub struct Client {
    pub backend: Backend,
    memory: Arc<Mutex<Option<Service>>>,
    token: Option<String>,
    pub rest: Rest,
}

impl Client {
    /// With the session from the last time, if there is one.
    pub fn new(backend: Backend) -> Self {
        let token = match &backend {
            Backend::Demo => None,
            Backend::Http(address) => kept_token(address),
        };
        Self {
            backend,
            memory: Arc::default(),
            token,
            rest: Rest::default(),
        }
    }

    pub fn is_signed_in(&self) -> bool {
        self.token.is_some()
    }

    /// Takes over a session, or none, and remembers it for the next time.
    pub fn set_token(&mut self, token: Option<String>) {
        if let Backend::Http(address) = &self.backend {
            keep_token(address, token.as_deref());
        }
        self.token = token;
    }

    /// Where the browser ends the session it has at WorkOS, which `answer` to
    /// signing out names. Without it the next one here would be signed in as them.
    pub fn end_page(&self, answer: &Value) -> Option<String> {
        let Backend::Http(address) = &self.backend else {
            return None;
        };
        let session = answer["end"].as_str()?;
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
        (session.len() < 100 && session.chars().all(plain))
            .then(|| format!("{}/v1/auth/end?session={session}", address.base))
    }

    /// The request, ready to be sent from another thread.
    pub fn send(&self, request: Request) -> impl FnOnce() -> Response + Send + use<> {
        // Lists are the same for everyone, so a cache can answer them: who asks
        // is not said.
        let list = request.method == Method::Get && request.path == "/v1/presets";
        let token = self.token.as_deref().filter(|_| !list);
        let request = request.token(token);
        let (backend, memory) = (self.backend.clone(), self.memory.clone());
        move || match backend {
            Backend::Http(address) => fetch(&address, &request),
            Backend::Demo => {
                std::thread::sleep(DEMO_DELAY);
                let now = SystemTime::now().duration_since(UNIX_EPOCH);
                let now = now.map_or(0, |time| time.as_millis() as u64);
                let mut service = memory
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                service
                    .get_or_insert_with(|| yap_community::demo::service(now))
                    .handle(&request, now)
            }
        }
    }

    pub fn heard(&mut self, response: &Response) {
        self.rest.heard(response);
    }
}

fn no_answer() -> Response {
    Response {
        status: 0,
        body: json!({ "error": NO_ANSWER }),
        wait: None,
    }
}

/// A value in a query.
fn escape(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// A line of curl's configuration. It goes in through a pipe: what is on a
/// command line, other programs can see, and a token is nothing for them.
fn line(name: &str, value: &str) -> String {
    let mut out = format!("{name} = \"");
    for c in value.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out + "\"\n"
}

/// Asks with Windows' own curl: the system's certificates and proxy.
fn fetch(address: &Address, request: &Request) -> Response {
    let query: Vec<String> = request
        .query
        .iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(key, value)| format!("{key}={}", escape(value)))
        .collect();
    let mut url = format!("{}{}", address.base, request.path);
    if !query.is_empty() {
        url = format!("{url}?{}", query.join("&"));
    }
    let method = match request.method {
        Method::Get => "GET",
        Method::Post => "POST",
        Method::Put => "PUT",
        Method::Delete => "DELETE",
    };
    let mut config = line("url", &url) + &line("request", method);
    if let Some(token) = &request.token {
        config += &line("header", &format!("Authorization: Bearer {token}"));
    }
    if let Some(once) = &request.once {
        config += &line("header", &format!("Idempotency-Key: {once}"));
    }
    if request.method != Method::Get {
        config += &line("header", "Content-Type: application/json");
        config += &line("data-raw", &request.body);
    }
    run(address, &config)
        .and_then(|answer| read(&answer))
        .unwrap_or_else(no_answer)
}

fn run(address: &Address, config: &str) -> Option<Vec<u8>> {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let mut command = Command::new(
        std::path::Path::new(&root)
            .join("System32")
            .join("curl.exe"),
    );
    // No --location: the service sends nobody elsewhere.
    command.args(["-q", "--silent", "--include", "--suppress-connect-headers"]);
    command.args([
        "--connect-timeout",
        "10",
        "--max-time",
        "25",
        "--config",
        "-",
    ]);
    command.args(["--user-agent", &format!("yap/{}", crate::update::VERSION)]);
    command.args(if address.local {
        ["--proto", "=http", "--noproxy", "*"]
    } else {
        ["--proto", "=https", "--proto-default", "https"]
    });
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .ok()?;
    // Dropped at the end of the line: that ends the configuration.
    let written = child.stdin.take()?.write_all(config.as_bytes());
    let mut answer = Vec::new();
    let read = child.stdout.take()?;
    let read = read.take(MOST_ANSWER + 1).read_to_end(&mut answer);
    if answer.len() as u64 > MOST_ANSWER {
        let _ = child.kill();
    }
    let done = child.wait().is_ok_and(|status| status.success());
    (done && written.is_ok() && read.is_ok()).then_some(answer)
}

/// Takes an answer apart: the last status and what came with it.
fn read(mut answer: &[u8]) -> Option<Response> {
    loop {
        let end = answer.windows(4).position(|four| four == b"\r\n\r\n")?;
        let head = String::from_utf8_lossy(&answer[..end]).into_owned();
        answer = &answer[end + 4..];
        let mut lines = head.lines();
        let status: u16 = lines.next()?.split(' ').nth(1)?.parse().ok()?;
        if (100..200).contains(&status) {
            continue;
        }
        let wait = lines
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("retry-after"))
            .and_then(|(_, value)| value.trim().parse().ok());
        // Such as Cloudflare's own page when the Worker had its day's requests.
        let body = serde_json::from_slice(answer).ok().filter(Value::is_object);
        if body.is_none() && status < 400 {
            return None;
        }
        return Some(Response {
            status,
            body: body.unwrap_or_else(|| json!({ "error": NO_ANSWER })),
            wait,
        });
    }
}

// ---- Signing in ----

/// 32 random bytes, as text.
fn secret() -> Option<String> {
    let mut bytes = [0_u8; 32];
    // SAFETY: fills the buffer it is given.
    let status = unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    status.is_ok().then(|| base64url(&bytes))
}

fn base64url(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for three in bytes.chunks(3) {
        let mut all = 0_u32;
        for index in 0..3 {
            all = all << 8 | u32::from(three.get(index).copied().unwrap_or(0));
        }
        for index in 0..=three.len() {
            out.push(LETTERS[(all >> (18 - 6 * index)) as usize & 63] as char);
        }
    }
    out
}

/// A sign-in under way: the browser was sent to the service, and comes back to
/// a port of this PC with a code only this sign-in can use (RFC 8252 and 7636).
pub struct SignIn {
    address: Address,
    listener: TcpListener,
    verifier: String,
    state: String,
    /// Where the browser has to go.
    pub url: String,
    /// Set when the user doesn't want to any more.
    pub over: Arc<AtomicBool>,
}

impl SignIn {
    pub fn begin(address: &Address) -> Option<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
        listener.set_nonblocking(true).ok()?;
        let port = listener.local_addr().ok()?.port();
        let (verifier, state) = (secret()?, secret()?);
        let challenge = base64url(&Sha256::digest(verifier.as_bytes()));
        let url = format!(
            "{}/v1/auth/start?challenge={challenge}&port={port}&state={state}",
            address.base
        );
        Some(Self {
            address: address.clone(),
            listener,
            verifier,
            state,
            url,
            over: Arc::default(),
        })
    }

    /// Waits for the browser and trades its code for a session. None when the
    /// user gave up.
    pub fn finish(self) -> Option<Response> {
        let since = Instant::now();
        let code = loop {
            if self.over.load(Ordering::Relaxed) || since.elapsed() > SIGN_IN_LASTS {
                return None;
            }
            match self.listener.accept() {
                Ok((stream, from)) => {
                    if let Some(answer) = self.meet(stream, from) {
                        break answer;
                    }
                }
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        };
        let code = match code {
            Ok(code) => code,
            Err(problem) => {
                return Some(Response {
                    status: 401,
                    body: json!({ "error": problem }),
                    wait: None,
                });
            }
        };
        let body = json!({ "code": code, "verifier": self.verifier });
        let request = Request::new(Method::Post, "/v1/session").body(&body);
        Some(fetch(&self.address, &request))
    }

    /// Answers one visitor. Only the browser that was sent has the right state.
    fn meet(&self, mut stream: TcpStream, from: SocketAddr) -> Option<Result<String, String>> {
        if !from.ip().is_loopback() {
            return None;
        }
        stream.set_nonblocking(false).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
        stream
            .set_write_timeout(Some(Duration::from_secs(3)))
            .ok()?;
        let mut asked = Vec::new();
        let mut part = [0_u8; 1024];
        while !asked.windows(4).any(|four| four == b"\r\n\r\n") {
            match stream.read(&mut part) {
                Ok(count) if count > 0 && asked.len() < 16 << 10 => {
                    asked.extend_from_slice(&part[..count]);
                }
                _ => return None,
            }
        }
        let asked = String::from_utf8_lossy(&asked);
        let answer = self.understand(asked.lines().next().unwrap_or_default());
        let (status, says) = match &answer {
            Some(Ok(_)) => (
                "200 OK",
                "You're signed in. You can close this page and go back to yap.",
            ),
            Some(Err(_)) => (
                "200 OK",
                "That didn't work. You can close this page and go back to yap.",
            ),
            None => ("404 Not Found", "There is nothing here."),
        };
        let page = format!(
            "<!doctype html><meta charset=utf-8><title>yap</title>\
             <style>:root{{color-scheme:light dark}}body{{font:16px system-ui;margin:25vh auto;\
             max-width:24rem;padding:0 1rem;text-align:center}}</style><p>{says}</p>"
        );
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
             Content-Length: {}\r\nContent-Security-Policy: default-src 'none'; \
             style-src 'unsafe-inline'\r\nCache-Control: no-store\r\n\
             Referrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{page}",
            page.len()
        );
        answer
    }

    /// The code or the problem in the first line of a request, if it is ours.
    fn understand(&self, line: &str) -> Option<Result<String, String>> {
        let query = line.strip_prefix("GET /?")?.strip_suffix(" HTTP/1.1")?;
        let asked = |key: &str| {
            let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
            pairs.find(|(name, _)| *name == key).map(|pair| pair.1)
        };
        if asked("state") != Some(self.state.as_str()) {
            return None;
        }
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        match (asked("code"), asked("error")) {
            (Some(code), _) if code.len() < 200 && code.chars().all(plain) => {
                Some(Ok(code.to_owned()))
            }
            (_, Some("banned")) => Some(Err("This account can't be used any more.".into())),
            _ => Some(Err("Signing in didn't work. Try again.".into())),
        }
    }
}

// ---- The session on this PC ----

/// What Windows' Credential Manager lists it as.
fn target(address: &Address) -> HSTRING {
    HSTRING::from(format!("yap community {}", address.base))
}

/// The session from the last time. Windows keeps it encrypted for the user.
fn kept_token(address: &Address) -> Option<String> {
    let mut found: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: on success it points to a credential, freed below once copied.
    unsafe {
        CredReadW(&target(address), CRED_TYPE_GENERIC, None, &mut found).ok()?;
        let blob = &*found;
        let bytes =
            std::slice::from_raw_parts(blob.CredentialBlob, blob.CredentialBlobSize as usize)
                .to_vec();
        CredFree(found.cast());
        String::from_utf8(bytes)
            .ok()
            .filter(|text| !text.is_empty())
    }
}

fn keep_token(address: &Address, token: Option<&str>) {
    let target = target(address);
    let Some(token) = token else {
        // SAFETY: plain call; there may be none.
        let _ = unsafe { CredDeleteW(&target, CRED_TYPE_GENERIC, None) };
        return;
    };
    let mut bytes = token.as_bytes().to_vec();
    let mut user: Vec<u16> = "yap\0".encode_utf16().collect();
    let mut name: Vec<u16> = target.iter().copied().chain([0]).collect();
    let credential = CREDENTIALW {
        Flags: CRED_FLAGS(0),
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(name.as_mut_ptr()),
        Comment: PWSTR::null(),
        LastWritten: FILETIME::default(),
        CredentialBlobSize: bytes.len() as u32,
        CredentialBlob: bytes.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: PWSTR(user.as_mut_ptr()),
        ..Default::default()
    };
    // Without it the user signs in again next time.
    // SAFETY: everything it points to lives until after the call.
    let _ = unsafe { CredWriteW(&credential, 0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_or_this_pc_is_an_address() {
        for good in [
            "https://presets.example.com",
            "https://a.example/",
            "http://127.0.0.1:8798",
        ] {
            assert!(Address::parse(good).is_some(), "{good}");
        }
        for bad in [
            "",
            "https://",
            "http://example.com",
            "http://127.0.0.1",
            "http://127.0.0.1:80@example.com",
            "http://localhost:1",
            "file:///C:/x",
            "https://a.example/path",
            "https://user@a.example",
            "https://a.example\" --output x",
        ] {
            assert!(Address::parse(bad).is_none(), "{bad}");
        }
        // As it is built here there is no service, and so no page.
        if option_env!("YAP_COMMUNITY_API").is_none() {
            assert_eq!(Backend::built_in(), None);
        }
    }

    #[test]
    fn nothing_typed_gets_out_of_its_line() {
        let sneaky = "a\"\nurl = \"https://example.com\\";
        let line = line("data-raw", sneaky);
        assert_eq!(line.matches('\n').count(), 1);
        assert_eq!(
            line,
            "data-raw = \"a\\\"\\nurl = \\\"https://example.com\\\\\"\n"
        );
        assert_eq!(escape("a b&c=ü"), "a%20b%26c%3D%C3%BC");
    }

    #[test]
    fn an_answer_is_read_or_there_was_none() {
        let good = b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 503 X\r\nretry-after: 90\r\n\r\n{\"error\":\"Later.\"}";
        let answer = read(good).unwrap();
        assert_eq!((answer.status, answer.wait), (503, Some(90)));
        assert_eq!(answer.read::<Value>().unwrap_err(), "Later.");
        // What Cloudflare itself says when a day's requests are over.
        let page = read(b"HTTP/2 429\r\ncontent-type: text/html\r\n\r\n<html>1027</html>").unwrap();
        assert_eq!(page.status, 429);
        assert_eq!(page.read::<Value>().unwrap_err(), NO_ANSWER);
        for bad in [
            &b""[..],
            b"nonsense",
            b"HTTP/1.1 200 OK\r\n\r\n<html>",
            b"HTTP/1.1 x\r\n\r\n{}",
        ] {
            assert!(read(bad).is_none());
        }
    }

    #[test]
    fn a_service_that_cannot_is_asked_less_and_less() {
        let answer = |status, wait| Response {
            status,
            body: Value::Null,
            wait,
        };
        let mut rest = Rest::default();
        assert!(!rest.is_on() && rest.may_try());
        let mut last = Duration::ZERO;
        for _ in 0..12 {
            rest.heard(&answer(0, None));
            let wait = rest.until.unwrap() - Instant::now();
            assert!(rest.is_on() && !rest.may_try());
            assert!(wait > last.mul_f32(0.8), "{wait:?} after {last:?}");
            assert!(wait <= Rest::MOST.mul_f32(1.2));
            last = wait;
        }
        assert!(last > Duration::from_secs(29 * 60));
        assert!(rest.words().unwrap().contains("minutes"));
        // An answer, also one that says no, is a service that works.
        rest.heard(&answer(404, None));
        assert!(!rest.is_on());
        // As long as the service says, but it can't say forever.
        rest.heard(&answer(503, Some(600)));
        assert!(rest.until.unwrap() - Instant::now() > Duration::from_secs(590));
        rest.heard(&answer(503, Some(u64::MAX / 4)));
        assert!(rest.until.unwrap() - Instant::now() <= Rest::MOST.mul_f32(1.2));
    }

    #[test]
    fn base64_is_the_one_for_addresses() {
        for (bytes, text) in [
            (&b""[..], ""),
            (b"f", "Zg"),
            (b"fo", "Zm8"),
            (b"foo", "Zm9v"),
            (&[0xfb, 0xff, 0xfe], "-__-"),
        ] {
            assert_eq!(base64url(bytes), text);
        }
        // The example in RFC 7636, appendix B.
        let hash = Sha256::digest(b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
        assert_eq!(
            base64url(&hash),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let (one, other) = (secret().unwrap(), secret().unwrap());
        assert_eq!(one.len(), 43);
        assert_ne!(one, other);
    }

    #[test]
    fn only_the_browser_that_was_sent_is_let_in() {
        let address = Address::parse("http://127.0.0.1:9").unwrap();
        let sign_in = SignIn::begin(&address).unwrap();
        let port = sign_in.listener.local_addr().unwrap().port();
        assert!(sign_in.url.contains(&format!("&port={port}&")));
        assert!(!sign_in.url.contains(&sign_in.verifier));
        let state = sign_in.state.clone();
        let line = |query: String| format!("GET /?{query} HTTP/1.1");
        let understand = |query: String| sign_in.understand(&line(query));
        assert_eq!(
            understand(format!("state={state}&code=abc")),
            Some(Ok("abc".into()))
        );
        assert!(
            understand(format!("error=refused&state={state}"))
                .unwrap()
                .is_err()
        );
        assert!(
            understand(format!("state={state}&code=%22x"))
                .unwrap()
                .is_err()
        );
        assert_eq!(understand("state=other&code=abc".into()), None);
        assert_eq!(understand("code=abc".into()), None);
        assert_eq!(sign_in.understand("GET /favicon.ico HTTP/1.1"), None);

        // Through the port, as a browser does it, after a stranger.
        let visit = move |query: String| {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            write!(stream, "GET /?{query} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).unwrap();
            answer
        };
        let browser = std::thread::spawn(move || {
            assert!(visit("state=guess&code=abc".into()).starts_with("HTTP/1.1 404"));
            let page = visit(format!("state={state}&code=abc"));
            assert!(page.contains("You're signed in") && !page.contains("abc"));
        });
        // Nobody is at port 9, so the code can't be traded.
        assert_eq!(sign_in.finish().unwrap().status, 0);
        browser.join().unwrap();
    }

    #[test]
    fn signing_out_opens_only_a_page_of_the_service() {
        let address = Address::parse("http://127.0.0.1:9").unwrap();
        let client = |backend| Client {
            backend,
            memory: Arc::default(),
            token: None,
            rest: Rest::default(),
        };
        let http = client(Backend::Http(address));
        assert_eq!(
            http.end_page(&json!({ "end": "session_01ABC" })).unwrap(),
            "http://127.0.0.1:9/v1/auth/end?session=session_01ABC"
        );
        for bad in [
            json!({}),
            json!({ "end": 5 }),
            json!({ "end": "x&return_to=https://example.com" }),
            json!({ "end": "a".repeat(100) }),
        ] {
            assert_eq!(http.end_page(&bad), None, "{bad}");
        }
        let demo = client(Backend::Demo);
        assert_eq!(demo.end_page(&json!({ "end": "session_01ABC" })), None);
    }

    #[test]
    fn a_session_is_kept_by_windows_until_it_is_over() {
        // No service of anyone's: the name is made up.
        let name = format!("https://test-{}.invalid", crate::store::new_id());
        let address = Address::parse(&name).unwrap();
        assert_eq!(kept_token(&address), None);
        keep_token(&address, Some("secret-token"));
        assert_eq!(kept_token(&address).as_deref(), Some("secret-token"));
        keep_token(&address, None);
        assert_eq!(kept_token(&address), None);
    }
}
