//! Talks to yap-engine over its named pipe, the way the app does.
//!
//! Each piece of work has its own short connection. One held open would keep
//! an engine alive after yap closes, since it stays for its last client.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, ReadHalf, WriteHalf};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tokio::time::timeout;
use windows::Win32::System::Pipes::WaitNamedPipeW;

const PROTOCOL: u64 = 2;
const PIPE_BUSY: i32 = 231;
const NOT_FOUND: i32 = 2;
const CONNECT: Duration = Duration::from_secs(3);
/// The app's own limit for a request.
const REPLY: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq)]
pub enum EngineError {
    /// yap isn't running.
    Absent,
    /// It is another version than this can talk to.
    Version(String),
    /// It said no, and why.
    Refused(String),
    Broken(String),
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Absent => f.write_str("yap is not running. Ask the user to open it."),
            Self::Version(what) => write!(f, "this yap-mcp does not fit the running yap: {what}"),
            Self::Refused(why) => write!(f, "yap refused: {why}"),
            Self::Broken(why) => write!(f, "lost touch with yap: {why}"),
        }
    }
}

impl From<EngineError> for String {
    fn from(error: EngineError) -> Self {
        error.to_string()
    }
}

#[derive(Debug, Clone)]
pub struct Engine {
    pipe: String,
    /// How it is greeted; it answers with its protocol.
    hello: &'static str,
}

pub struct Session {
    reader: BufReader<ReadHalf<NamedPipeClient>>,
    writer: WriteHalf<NamedPipeClient>,
    next: u64,
    /// What the engine said about itself.
    pub hello: Value,
}

impl Engine {
    pub fn new(pipe: impl Into<String>) -> Self {
        Self {
            pipe: pipe.into(),
            hello: "engine.hello",
        }
    }

    /// yap's window has a pipe of its own next to the engine's, and speaks
    /// the same way.
    pub fn window(&self) -> Self {
        Self {
            pipe: format!("{}-window", self.pipe),
            hello: "window.hello",
        }
    }

    /// The engine of the yap this user has open.
    pub fn of_this_user() -> Self {
        Self::new(micchain_engine::pipe::default_pipe_name())
    }

    /// Whether it runs, without connecting: that could keep it from ending.
    pub fn is_there(&self) -> bool {
        let name = windows::core::HSTRING::from(&self.pipe);
        // SAFETY: the name outlives the call, which waits a millisecond.
        let free = unsafe { WaitNamedPipeW(&name, 1) }.as_bool();
        free || std::io::Error::last_os_error().raw_os_error() != Some(NOT_FOUND)
    }

    pub async fn connect(&self) -> Result<Session, EngineError> {
        let open = async {
            loop {
                match ClientOptions::new().open(&self.pipe) {
                    Ok(pipe) => return Ok(pipe),
                    Err(error) if error.raw_os_error() == Some(PIPE_BUSY) => {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    Err(error) if error.raw_os_error() == Some(NOT_FOUND) => {
                        return Err(EngineError::Absent);
                    }
                    Err(error) => return Err(EngineError::Broken(error.to_string())),
                }
            }
        };
        let pipe = timeout(CONNECT, open)
            .await
            .map_err(|_| EngineError::Broken("it is too busy to answer".into()))??;
        let (reader, writer) = tokio::io::split(pipe);
        let mut session = Session {
            reader: BufReader::new(reader),
            writer,
            next: 0,
            hello: Value::Null,
        };
        let hello = session.call(self.hello, Value::Null).await?;
        if hello["protocol"].as_u64() != Some(PROTOCOL) {
            return Err(EngineError::Version(format!(
                "it speaks protocol {}, not {PROTOCOL}",
                hello["protocol"]
            )));
        }
        session.hello = hello;
        Ok(session)
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, EngineError> {
        self.connect().await?.call(method, params).await
    }

    pub async fn state(&self) -> Result<Value, EngineError> {
        self.call("audio.getState", Value::Null).await
    }
}

impl Session {
    pub async fn call(&mut self, method: &str, params: Value) -> Result<Value, EngineError> {
        self.next += 1;
        let id = self.next;
        let line = format!(
            "{}\n",
            json!({ "id": id, "method": method, "params": params })
        );
        let broken = |error: std::io::Error| EngineError::Broken(error.to_string());
        let answer = async {
            self.writer
                .write_all(line.as_bytes())
                .await
                .map_err(broken)?;
            loop {
                let mut line = String::new();
                if self.reader.read_line(&mut line).await.map_err(broken)? == 0 {
                    return Err(EngineError::Broken("it closed the connection".into()));
                }
                let mut message: Value = serde_json::from_str(&line)
                    .map_err(|error| EngineError::Broken(error.to_string()))?;
                // Events come in between.
                if message["id"].as_u64() != Some(id) {
                    continue;
                }
                if let Some(error) = message.get("error").filter(|e| !e.is_null()) {
                    let text = error["message"].as_str().unwrap_or("unknown error");
                    return Err(EngineError::Refused(text.to_owned()));
                }
                return Ok(message["result"].take());
            }
        };
        timeout(REPLY, answer)
            .await
            .map_err(|_| EngineError::Broken(format!("no answer to {method}")))?
    }

    pub async fn state(&mut self) -> Result<Value, EngineError> {
        self.call("audio.getState", Value::Null).await
    }
}
