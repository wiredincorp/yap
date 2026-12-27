//! A browser and a web app, over plain HTTP.

use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::Value;
use yap_mcp::permission::{Answer, Ask, Question};

/// Someone at the PC who reads the number off the page, or picks another.
pub struct AtThePc {
    pub page: Mutex<Option<String>>,
    pub right: std::sync::atomic::AtomicBool,
}

impl Ask for AtThePc {
    fn ask(&self, _: &Question) -> Answer {
        Answer::Once
    }

    fn pair(&self, app: &str, numbers: &[String; 3]) -> Option<usize> {
        assert_eq!(app, "Claude");
        for _ in 0..100 {
            if let Some(seen) = self.page.lock().unwrap().take() {
                let at = numbers.iter().position(|n| *n == seen).unwrap();
                let right = self.right.load(Ordering::Relaxed);
                return Some(if right { at } else { (at + 1) % 3 });
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    }
}

pub struct Got {
    pub status: u16,
    pub head: String,
    pub body: String,
}

impl Got {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.body))
    }
}

/// Plain HTTP, so nothing helps the server along.
pub async fn http(port: u16, method: &str, path: &str, headers: &str, body: &str) -> Got {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: proxy.example\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut all = String::new();
    stream.read_to_string(&mut all).await.unwrap();
    let (head, body) = all.split_once("\r\n\r\n").unwrap();
    let got = Got {
        status: head[9..12].parse().unwrap(),
        head: head.into(),
        body: body.into(),
    };
    assert!(got.header("content-length").is_some(), "{}", got.head);
    got
}

pub const FORM: &str = "Content-Type: application/x-www-form-urlencoded\r\n";
pub const JSON: &str = "Content-Type: application/json\r\n";
pub const BACK: &str = "https://claude.ai/api/mcp/auth_callback";
pub const VERIFIER: &str = "a-verifier-that-is-at-least-43-characters-long-000";

/// Through the browser's part of signing in: where it is sent in the end.
pub async fn sign_in(port: u16, pc: &AtThePc, client: &str) -> String {
    use base64::Engine as _;
    use sha2::Digest;
    let challenge =
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(VERIFIER));
    let page = http(port, "GET", &format!(
        "/authorize?response_type=code&client_id={client}&redirect_uri={BACK}&code_challenge={challenge}&code_challenge_method=S256&state=s%261&resource=https://mcp.example.com/mcp"
    ), "", "").await;
    assert_eq!(page.status, 200, "{}", page.body);
    let number = page.body.split("<strong>").nth(1).unwrap()[..2].to_owned();
    let next = page
        .header("refresh")
        .unwrap()
        .split_once("url=")
        .unwrap()
        .1
        .to_owned();
    let still = http(port, "GET", &next, "", "").await;
    assert_eq!(still.status, 200, "waits for the PC");
    *pc.page.lock().unwrap() = Some(number);
    for _ in 0..50 {
        let got = http(port, "GET", &next, "", "").await;
        if got.status == 303 {
            assert_eq!(http(port, "GET", &next, "", "").await.status, 410, "once");
            return got.header("location").unwrap().to_owned();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("nobody was sent back");
}

pub fn part(url: &str, name: &str) -> Option<String> {
    let url = url::Url::parse(url).unwrap();
    url.query_pairs()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
}
