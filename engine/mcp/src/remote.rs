//! The same tools for an agent in a web app, such as ChatGPT or Claude. Off
//! unless the user turns it on. There are two ways in: yap's relay, which this
//! PC connects to ([`online`](crate::online)), and `yap-mcp serve`, which
//! listens on this PC only for a tunnel that the user set up.
//!
//! A web app gets in by OAuth 2.1 with PKCE. Signing in shows a number in the
//! browser, and the user picks the same number in a window on this PC. Tokens
//! are kept as hashes in `remote.json`. Each web app has proposals, undo and
//! grants of its own, and sensitive tools are never offered this way.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Form, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;

use crate::notify::Desk;
use crate::permission::Ask;
use crate::server::YapServer;
use crate::unix_seconds;

pub const PORT: u16 = 7431;

const ACCESS: u64 = 60 * 60;
const REFRESH: u64 = 30 * 24 * 60 * 60;
/// An answer that got lost on the way may be asked for again this long.
const GRACE: u64 = 60;
const CODE_LIFE: Duration = Duration::from_secs(120);
const SIGN_IN_LIFE: Duration = Duration::from_secs(300);
/// Windows a stranger could make appear, in ten minutes.
const MOST_QUESTIONS: usize = 5;
const MOST_GRANTS: usize = 10;

/// Which web app a sign-in goes back to. Nothing else can be connected, so a
/// link someone made up can't send a code to them.
fn app_of(redirect: &str) -> Option<&'static str> {
    let url = Url::parse(redirect).ok()?;
    let plain = url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none();
    let id = url.path().strip_prefix("/connector/oauth/");
    match (url.host_str()?, url.path()) {
        _ if !plain => None,
        ("chatgpt.com", "/connector_platform_oauth_redirect") => Some("ChatGPT"),
        ("chatgpt.com", _) if id.is_some_and(|id| !id.is_empty() && !id.contains('/')) => {
            Some("ChatGPT")
        }
        ("claude.ai" | "claude.com", "/api/mcp/auth_callback") => Some("Claude"),
        // Meta has not written these down. Others saw the first, and on
        // 2026-12-26 it led on to the second.
        ("agent.meta.ai" | "muse.ai", "/api/hatch/oauth/callback") => Some("Muse"),
        _ => None,
    }
}

fn secret() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn hash(text: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(text))
}

/// One web app that may come in.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Grant {
    pub id: String,
    pub app: String,
    client: String,
    pub since: u64,
    tokens: Tokens,
    /// The ones before, good for a moment longer.
    old: Option<Tokens>,
}

/// Hashes, and until when each is good.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Tokens {
    access: String,
    access_until: u64,
    refresh: String,
    refresh_until: u64,
}

/// `remote.json`, read again each time: deleting it signs everyone out.
#[derive(Clone)]
pub struct Grants(PathBuf);

impl Grants {
    pub fn new(folder: &Path) -> Self {
        Self(folder.join("remote.json"))
    }

    pub fn all(&self) -> Result<Vec<Grant>, String> {
        let mut all: Vec<Grant> = match std::fs::read(&self.0) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| format!("{} can't be read: {e}", self.0.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.to_string()),
        };
        let now = unix_seconds();
        all.retain(|g| g.tokens.refresh_until > now);
        Ok(all)
    }

    fn save(&self, all: &[Grant]) -> Result<(), String> {
        let text = serde_json::to_vec_pretty(all).map_err(|e| e.to_string())?;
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

    fn by_access(&self, token: &str) -> Option<Grant> {
        let (token, now) = (hash(token), unix_seconds());
        self.all().ok()?.into_iter().find(|g| {
            [Some(&g.tokens), g.old.as_ref()]
                .into_iter()
                .flatten()
                .any(|t| t.access == token && t.access_until > now)
        })
    }
}

/// New tokens: what to keep, and what to hand out.
fn mint(door: &Door) -> Result<(Tokens, Value), String> {
    let (access, refresh, now) = (door.secret()?, door.secret()?, unix_seconds());
    let tokens = Tokens {
        access: hash(&access),
        access_until: now + ACCESS,
        refresh: hash(&refresh),
        refresh_until: now + REFRESH,
    };
    let out = json!({
        "access_token": access, "token_type": "Bearer", "expires_in": ACCESS,
        "refresh_token": refresh, "scope": "yap",
    });
    Ok((tokens, out))
}

struct Code {
    code: String,
    client: String,
    redirect: String,
    challenge: String,
    app: &'static str,
    until: Instant,
}

/// Someone in front of a browser, waiting for the window on this PC.
struct SignIn {
    id: String,
    number: String,
    asked: Authorize,
    app: &'static str,
    said: Option<bool>,
    until: Instant,
}

#[derive(Default)]
struct Doors {
    codes: Vec<Code>,
    sign_ins: Vec<SignIn>,
    questions: VecDeque<Instant>,
    asking: bool,
    /// One server for each grant, so web apps don't see each other's work.
    servers: HashMap<String, StreamableHttpService<YapServer, NeverSessionManager>>,
}

struct Inner {
    /// The address people type, without a slash at the end.
    public: String,
    /// This PC's ID at the relay, in front of every secret it hands out: that
    /// is how the relay knows whom a call is for.
    pc: Option<String>,
    server: YapServer,
    ask: Arc<dyn Ask>,
    grants: Grants,
    /// Only with `--events`.
    desk: Option<Arc<Desk>>,
    doors: Mutex<Doors>,
    /// One change to `remote.json` at a time.
    writing: Mutex<()>,
}

#[derive(Clone)]
struct Door(Arc<Inner>);

impl Door {
    fn secret(&self) -> Result<String, String> {
        let secret = secret()?;
        Ok(match &self.0.pc {
            Some(pc) => format!("{pc}.{secret}"),
            None => secret,
        })
    }

    fn doors(&self) -> MutexGuard<'_, Doors> {
        self.0.doors.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn writing(&self) -> MutexGuard<'_, ()> {
        self.0.writing.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The address in the form it is used in, or why it can't be.
pub fn public_address(text: &str) -> Result<String, String> {
    let url = Url::parse(text).map_err(|e| format!("{text:?} is no address: {e}"))?;
    if url.scheme() != "https" || url.host_str().is_none() || url.path() != "/" {
        return Err("the address has to look like https://mcp.example.com".into());
    }
    Ok(url.origin().ascii_serialization())
}

pub fn router(
    public: String,
    server: YapServer,
    ask: Arc<dyn Ask>,
    grants: Grants,
    desk: Option<Arc<Desk>>,
) -> Router {
    let door = Door(Arc::new(Inner {
        public,
        pc: None,
        server,
        ask,
        grants,
        desk,
        doors: Mutex::default(),
        writing: Mutex::new(()),
    }));
    Router::new()
        .route("/", get(front))
        .route("/mcp", any(mcp))
        .route("/.well-known/oauth-protected-resource", get(resource))
        .route("/.well-known/oauth-protected-resource/mcp", get(resource))
        .route("/.well-known/oauth-authorization-server", get(metadata))
        .route("/register", post(register))
        .route("/authorize", get(authorize))
        .route("/authorize/wait", get(wait))
        .route("/token", post(token))
        .layer(axum::middleware::map_response(careful))
        .with_state(door)
}

/// What the relay can ask of this PC. It draws the pages itself, since it
/// can't trust those of everyone who connects.
pub struct Relayed {
    door: Door,
    calls: Router,
}

/// Much more than any tool answers.
const MOST_ANSWER: usize = 7 * 1024 * 1024;

impl Relayed {
    pub fn new(
        public: String,
        pc: String,
        server: YapServer,
        ask: Arc<dyn Ask>,
        grants: Grants,
    ) -> Self {
        let door = Door(Arc::new(Inner {
            public,
            pc: Some(pc),
            server,
            ask,
            grants,
            desk: None,
            doors: Mutex::default(),
            writing: Mutex::new(()),
        }));
        let calls = Router::new()
            .route("/mcp", any(mcp))
            .route("/token", post(token))
            .with_state(door.clone());
        Self { door, calls }
    }

    /// The answer to one question, with its ID.
    pub async fn answer(&self, question: &Value) -> Value {
        let mut answer = match question["do"].as_str() {
            Some("signIn") => self.sign_in(question),
            Some("signedIn") => self.signed_in(question["ticket"].as_str().unwrap_or_default()),
            Some("http") => self.call(question).await.unwrap_or_else(|error| {
                eprintln!("yap-mcp: {error}");
                json!({ "status": 400, "type": "text/plain", "body": "yap-mcp can't read this" })
            }),
            _ => json!({ "refused": "unknown" }),
        };
        answer["id"] = question["id"].clone();
        answer
    }

    fn sign_in(&self, question: &Value) -> Value {
        let text = |name: &str| question[name].as_str().unwrap_or_default().to_owned();
        let asked = Authorize {
            client_id: text("client"),
            redirect_uri: text("redirect"),
            response_type: None,
            code_challenge: Some(text("challenge")),
            code_challenge_method: None,
            // The relay keeps what the web app wants back.
            state: None,
            resource: None,
        };
        let app = allowed_back(&asked.client_id, &asked.redirect_uri);
        let Some(app) = app.filter(|_| text("challenge").len() == 43) else {
            return json!({ "refused": "broken" });
        };
        match begin(&self.door, asked, app) {
            Ok((ticket, number)) => json!({ "ticket": ticket, "number": number }),
            Err(Refused::Paused) => json!({ "refused": "paused" }),
            Err(Refused::Busy) => json!({ "refused": "busy" }),
            Err(Refused::Broken) => json!({ "refused": "broken" }),
        }
    }

    fn signed_in(&self, ticket: &str) -> Value {
        match look(&self.door, ticket) {
            Looked::Over => json!({ "over": true }),
            Looked::Waiting => json!({ "waiting": true }),
            Looked::Said(sign_in) if sign_in.said != Some(true) => json!({ "denied": true }),
            Looked::Said(sign_in) => match make_code(&self.door, &sign_in) {
                Ok(code) => json!({ "code": code }),
                Err(_) => json!({ "over": true }),
            },
        }
    }

    async fn call(&self, question: &Value) -> Result<Value, String> {
        use tower::ServiceExt;
        let path = match question["path"].as_str() {
            Some(path @ ("/mcp" | "/token")) => path,
            _ => return Err("the relay asked for something else".into()),
        };
        let method = question["method"].as_str().unwrap_or_default();
        // The relay leaves the host out, and no request is served without one.
        let public = &self.door.0.public;
        let host = public.strip_prefix("https://").unwrap_or(public);
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, host);
        for (name, value) in question["headers"].as_object().into_iter().flatten() {
            request = request.header(name, value.as_str().unwrap_or_default());
        }
        let body = question["body"].as_str().unwrap_or_default().to_owned();
        let request = request.body(Body::from(body)).map_err(|e| e.to_string())?;
        let Ok(response) = self.calls.clone().oneshot(request).await;
        let status = response.status().as_u16();
        let kind = response.headers().get(header::CONTENT_TYPE);
        let kind = kind.and_then(|k| k.to_str().ok()).unwrap_or_default();
        let kind = kind.to_owned();
        let body = axum::body::to_bytes(response.into_body(), MOST_ANSWER)
            .await
            .map_err(|e| e.to_string())?;
        let body = String::from_utf8_lossy(&body);
        Ok(json!({ "status": status, "type": kind, "body": body }))
    }
}

/// Nothing here may be kept by a cache or shown inside another page.
async fn careful(mut response: Response) -> Response {
    for (name, value) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
        (
            "content-security-policy",
            "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'",
        ),
    ] {
        response
            .headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    response
}

/// `title` and `text` are ours, never what someone sent.
fn page(status: StatusCode, title: &str, number: Option<&str>, text: &str) -> Response {
    let number = number.map_or_else(String::new, |n| format!("<strong>{n}</strong>"));
    let html = format!(
        "<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content='width=device-width'>\
         <title>yap</title><style>body{{background:#181b1e;color:#f4f6f8;font:16px/1.5 'Segoe UI',system-ui,sans-serif;\
         display:grid;place-content:center;text-align:center;min-height:90vh;margin:0;padding:16px}}\
         h1{{font-size:22px;margin:0}}p{{color:#b4bcc7;max-width:26em}}strong{{font-size:64px;color:#b2ff1a}}</style>\
         <h1>{title}</h1>{number}<p>{text}</p></html>"
    );
    (status, Html(html)).into_response()
}

async fn front(State(door): State<Door>) -> Response {
    page(
        StatusCode::OK,
        "yap for AI agents",
        None,
        &format!(
            "Add {}/mcp as a connector in ChatGPT, Claude or Muse.",
            door.0.public
        ),
    )
}

async fn resource(State(door): State<Door>) -> Json<Value> {
    let public = &door.0.public;
    Json(json!({
        "resource": format!("{public}/mcp"), "resource_name": "yap",
        "authorization_servers": [public], "scopes_supported": ["yap"],
        "bearer_methods_supported": ["header"],
    }))
}

async fn metadata(State(door): State<Door>) -> Json<Value> {
    let public = &door.0.public;
    Json(json!({
        "issuer": public,
        "authorization_endpoint": format!("{public}/authorize"),
        "token_endpoint": format!("{public}/token"),
        "registration_endpoint": format!("{public}/register"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_methods_supported": ["none"],
        "code_challenge_methods_supported": ["S256"],
        "scopes_supported": ["yap"],
        "authorization_response_iss_parameter_supported": true,
    }))
}

fn refuse(error: &str, why: &str) -> Response {
    let body = json!({ "error": error, "error_description": why });
    (StatusCode::BAD_REQUEST, Json(body)).into_response()
}

#[derive(Deserialize)]
struct Registration {
    redirect_uris: Vec<String>,
}

/// Nothing is kept: the client's ID holds where it may be sent back to, and
/// that is checked against the known web apps again when it is used.
async fn register(Json(asked): Json<Registration>) -> Response {
    let known = !asked.redirect_uris.is_empty()
        && asked.redirect_uris.len() <= 4
        && asked.redirect_uris.iter().all(|r| app_of(r).is_some());
    if !known {
        return refuse(
            "invalid_redirect_uri",
            "only ChatGPT, Claude and Muse can connect this way",
        );
    }
    let id = URL_SAFE_NO_PAD.encode(json!(asked.redirect_uris).to_string());
    let body = json!({
        "client_id": id, "redirect_uris": asked.redirect_uris,
        "token_endpoint_auth_method": "none", "response_types": ["code"],
        "grant_types": ["authorization_code", "refresh_token"], "scope": "yap",
    });
    (StatusCode::CREATED, Json(body)).into_response()
}

#[derive(Clone, Deserialize)]
struct Authorize {
    client_id: String,
    redirect_uri: String,
    response_type: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    state: Option<String>,
    resource: Option<String>,
}

fn allowed_back(client: &str, redirect: &str) -> Option<&'static str> {
    let bytes = URL_SAFE_NO_PAD.decode(client).ok()?;
    let uris: Vec<String> = serde_json::from_slice(&bytes).ok()?;
    app_of(redirect).filter(|_| uris.iter().any(|u| u == redirect))
}

fn send_back(public: &str, asked: &Authorize, answer: (&str, &str)) -> Response {
    let Ok(mut url) = Url::parse(&asked.redirect_uri) else {
        return refuse("invalid_request", "there is no way back");
    };
    url.query_pairs_mut()
        .append_pair(answer.0, answer.1)
        .append_pair("iss", public);
    if let Some(state) = &asked.state {
        url.query_pairs_mut().append_pair("state", state);
    }
    Redirect::to(url.as_str()).into_response()
}

async fn authorize(State(door): State<Door>, Query(asked): Query<Authorize>) -> Response {
    let public = &door.0.public;
    let Some(app) = allowed_back(&asked.client_id, &asked.redirect_uri) else {
        return page(
            StatusCode::BAD_REQUEST,
            "This can't be connected",
            None,
            "Only ChatGPT, Claude and Muse can connect to yap this way.",
        );
    };
    let challenge = asked.code_challenge.as_deref().unwrap_or_default();
    if asked.response_type.as_deref() != Some("code")
        || asked.code_challenge_method.as_deref() != Some("S256")
        || challenge.len() != 43
    {
        return send_back(public, &asked, ("error", "invalid_request"));
    }
    if !for_us(public, asked.resource.as_deref()) {
        return send_back(public, &asked, ("error", "invalid_target"));
    }
    match begin(&door, asked.clone(), app) {
        Ok((id, _)) => waiting(&id, &door),
        Err(Refused::Broken) => send_back(public, &asked, ("error", "server_error")),
        Err(refused) => page(
            StatusCode::TOO_MANY_REQUESTS,
            "Not now",
            None,
            if matches!(refused, Refused::Paused) {
                "yap-mcp is paused on your PC."
            } else {
                "yap was asked too often. Close its window on your PC if one is open, and try again in a few minutes."
            },
        ),
    }
}

enum Refused {
    Paused,
    Busy,
    Broken,
}

/// Opens the window on this PC. Gives the sign-in's ID, and the number that
/// belongs in the browser.
fn begin(door: &Door, asked: Authorize, app: &'static str) -> Result<(String, String), Refused> {
    let picked = (|| {
        let mut bytes = [0u8; 7];
        getrandom::fill(&mut bytes).ok()?;
        let first = u32::from(u16::from_le_bytes([bytes[0], bytes[1]])) % 90;
        // Three different ones between 10 and 99, the right one anywhere.
        let numbers = [
            0,
            1 + u32::from(bytes[2]) % 40,
            41 + u32::from(bytes[3]) % 40,
        ]
        .map(|step| (10 + (first + step) % 90).to_string());
        let right = usize::from(bytes[4]) % 3;
        Some((numbers, right, secret().ok()?))
    })();
    let (numbers, right, id) = picked.ok_or(Refused::Broken)?;
    let number = numbers[right].clone();
    {
        let now = Instant::now();
        let mut doors = door.doors();
        doors
            .questions
            .retain(|at| now.duration_since(*at) < Duration::from_secs(600));
        if door.0.server.paused() {
            return Err(Refused::Paused);
        }
        if doors.asking || doors.questions.len() >= MOST_QUESTIONS {
            return Err(Refused::Busy);
        }
        doors.asking = true;
        doors.questions.push_back(now);
        doors.sign_ins.retain(|s| s.until > now);
        doors.sign_ins.push(SignIn {
            id: id.clone(),
            number: number.clone(),
            asked,
            app,
            said: None,
            until: now + SIGN_IN_LIFE,
        });
    }
    let (behind, mine) = (door.clone(), id.clone());
    tokio::task::spawn_blocking(move || {
        let said = behind.0.ask.pair(app, &numbers) == Some(right);
        let mut doors = behind.doors();
        doors.asking = false;
        if let Some(s) = doors.sign_ins.iter_mut().find(|s| s.id == mine) {
            s.said = Some(said);
        }
    });
    Ok((id, number))
}

fn waiting(id: &str, door: &Door) -> Response {
    let number = door
        .doors()
        .sign_ins
        .iter()
        .find(|s| s.id == id)
        .map(|s| s.number.clone());
    let mut response = page(
        StatusCode::OK,
        "Pick this number on your PC",
        number.as_deref(),
        "yap shows a window there. This page goes on by itself.",
    );
    // The ID is ours: letters, digits, - and _.
    if let Ok(next) = HeaderValue::from_str(&format!("2; url=/authorize/wait?id={id}")) {
        response.headers_mut().insert(header::REFRESH, next);
    }
    response
}

#[derive(Deserialize)]
struct Wait {
    id: String,
}

enum Looked {
    Over,
    Waiting,
    Said(Box<SignIn>),
}

/// What became of a sign-in. Once it was answered it is told only once.
fn look(door: &Door, id: &str) -> Looked {
    let mut doors = door.doors();
    let at = doors
        .sign_ins
        .iter()
        .position(|s| s.id == id && s.until > Instant::now());
    match at {
        None => Looked::Over,
        Some(at) if doors.sign_ins[at].said.is_some() => {
            Looked::Said(Box::new(doors.sign_ins.remove(at)))
        }
        Some(_) => Looked::Waiting,
    }
}

fn make_code(door: &Door, sign_in: &SignIn) -> Result<String, String> {
    let code = door.secret()?;
    let asked = &sign_in.asked;
    door.doors().codes.push(Code {
        code: code.clone(),
        client: asked.client_id.clone(),
        redirect: asked.redirect_uri.clone(),
        challenge: asked.code_challenge.clone().unwrap_or_default(),
        app: sign_in.app,
        until: Instant::now() + CODE_LIFE,
    });
    Ok(code)
}

async fn wait(State(door): State<Door>, Query(Wait { id }): Query<Wait>) -> Response {
    let sign_in = match look(&door, &id) {
        Looked::Over => {
            return page(
                StatusCode::GONE,
                "This sign-in is over",
                None,
                "Start again from the web app.",
            );
        }
        Looked::Waiting => return waiting(&id, &door),
        Looked::Said(sign_in) => sign_in,
    };
    let public = &door.0.public;
    if sign_in.said != Some(true) {
        return send_back(public, &sign_in.asked, ("error", "access_denied"));
    }
    match make_code(&door, &sign_in) {
        Ok(code) => send_back(public, &sign_in.asked, ("code", &code)),
        Err(_) => send_back(public, &sign_in.asked, ("error", "server_error")),
    }
}

fn for_us(public: &str, resource: Option<&str>) -> bool {
    resource.is_none_or(|r| r == format!("{public}/mcp") || r.trim_end_matches('/') == public)
}

#[derive(Deserialize)]
struct TokenRequest {
    grant_type: String,
    client_id: Option<String>,
    code: Option<String>,
    redirect_uri: Option<String>,
    code_verifier: Option<String>,
    refresh_token: Option<String>,
    resource: Option<String>,
}

async fn token(State(door): State<Door>, Form(asked): Form<TokenRequest>) -> Response {
    if !for_us(&door.0.public, asked.resource.as_deref()) {
        return refuse("invalid_target", "this is for another server");
    }
    let made = match asked.grant_type.as_str() {
        "authorization_code" => first_tokens(&door, &asked),
        "refresh_token" => next_tokens(&door, &asked),
        _ => {
            return refuse(
                "unsupported_grant_type",
                "authorization_code or refresh_token",
            );
        }
    };
    match made {
        Ok(Some(tokens)) => Json(tokens).into_response(),
        Ok(None) => refuse("invalid_grant", "this is wrong, used or too old"),
        Err(error) => {
            eprintln!("yap-mcp: {error}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

fn first_tokens(door: &Door, asked: &TokenRequest) -> Result<Option<Value>, String> {
    let code = {
        let mut doors = door.doors();
        doors.codes.retain(|c| c.until > Instant::now());
        let at = doors
            .codes
            .iter()
            .position(|c| Some(&c.code) == asked.code.as_ref());
        // Used up by any try.
        at.map(|at| doors.codes.remove(at))
    };
    let Some(code) = code else { return Ok(None) };
    if asked.client_id.as_ref() != Some(&code.client)
        || asked.redirect_uri.as_ref() != Some(&code.redirect)
        || hash(asked.code_verifier.as_deref().unwrap_or_default()) != code.challenge
    {
        return Ok(None);
    }
    let (tokens, out) = mint(door)?;
    let _one = door.writing();
    let mut all = door.0.grants.all()?;
    // The oldest goes if there are too many.
    let extra = (all.len() + 1).saturating_sub(MOST_GRANTS);
    all.drain(..extra);
    all.push(Grant {
        id: secret()?,
        app: code.app.into(),
        client: code.client,
        since: unix_seconds(),
        tokens,
        old: None,
    });
    door.0.grants.save(&all)?;
    door.doors()
        .servers
        .retain(|id, _| all.iter().any(|g| g.id == *id));
    Ok(Some(out))
}

fn next_tokens(door: &Door, asked: &TokenRequest) -> Result<Option<Value>, String> {
    let given = hash(asked.refresh_token.as_deref().unwrap_or_default());
    let _one = door.writing();
    let (mut all, now) = (door.0.grants.all()?, unix_seconds());
    let good = |t: &Tokens| t.refresh == given && t.refresh_until > now;
    let Some(grant) = all.iter_mut().find(|g| {
        (good(&g.tokens) || g.old.as_ref().is_some_and(good))
            && asked.client_id.as_ref().is_none_or(|c| *c == g.client)
    }) else {
        return Ok(None);
    };
    let (tokens, out) = mint(door)?;
    let mut old = std::mem::replace(&mut grant.tokens, tokens);
    old.access_until = old.access_until.min(now + GRACE);
    old.refresh_until = old.refresh_until.min(now + GRACE);
    grant.old = Some(old);
    door.0.grants.save(&all)?;
    Ok(Some(out))
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let (kind, token) = headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .split_once(' ')?;
    kind.eq_ignore_ascii_case("bearer").then(|| token.trim())
}

async fn mcp(State(door): State<Door>, request: Request) -> Response {
    let Some(grant) = bearer(request.headers()).and_then(|t| door.0.grants.by_access(t)) else {
        let how = format!(
            "Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource/mcp\", scope=\"yap\"",
            door.0.public
        );
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, how)],
            "sign in first",
        )
            .into_response();
    };
    let service = door
        .doors()
        .servers
        .entry(grant.id.clone())
        .or_insert_with(|| {
            let events = door.0.desk.clone().map(|desk| (desk, grant.id.into()));
            let server = door.0.server.for_web_app(&grant.app, events);
            // Without sessions a restart here or a dropped line costs nothing.
            // A token is needed, so a page tricked into coming here gets
            // nothing, and the host's name says nothing behind a proxy.
            let config = StreamableHttpServerConfig::default()
                .with_legacy_session_mode(false)
                .with_json_response(true)
                .disable_allowed_hosts();
            StreamableHttpService::new(move || Ok(server.clone()), Arc::default(), config)
        })
        .clone();
    service.handle(request).await.map(Body::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_known_web_apps_get_codes() {
        // The relay is tried on the same list.
        let list: Vec<(String, Option<String>)> =
            serde_json::from_str(include_str!("../tests/web_apps.json")).unwrap();
        for (uri, app) in &list {
            assert_eq!(app_of(uri), app.as_deref(), "{uri}");
        }
    }

    #[test]
    fn the_address_is_https_and_nothing_more() {
        assert_eq!(
            public_address("https://mcp.yap.rip/").unwrap(),
            "https://mcp.yap.rip"
        );
        for bad in ["http://x.example", "x.example", "https://x.example/mcp"] {
            assert!(public_address(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_token_is_for_its_own_server() {
        let us = "https://mcp.yap.rip";
        assert!(for_us(us, None));
        assert!(for_us(us, Some("https://mcp.yap.rip/mcp")));
        assert!(!for_us(us, Some("https://mcp.yap.rip.evil.example/mcp")));
    }
}
