//! What the tests with real processes share.

#![allow(dead_code)]

pub mod web;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, CallToolResult, ClientConfig};
use rmcp::model::{Implementation, ProtocolVersion};
use rmcp::service::{ClientLifecycleMode, ClientServiceExt, RoleClient, RunningService};
use rmcp::transport::TokioChildProcess;
use serde_json::{Value, json};
use yap_mcp::engine::Engine;
use yap_mcp::permission::{Answer, Ask, Question};
use yap_mcp::plugins::Plugins;
use yap_mcp::server::{Setup, YapServer};
use yap_mcp::store::Store;

pub const YAP_MCP: &str = env!("CARGO_BIN_EXE_yap-mcp");
pub const FIXTURE_CLASS: &str = "43706179617268734669787475726550";

pub type Client = RunningService<RoleClient, ClientConfig>;

pub fn cargo(args: &[&str]) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let done = Command::new(env!("CARGO"))
        .args(args)
        .current_dir(root)
        .status()
        .expect("cargo runs");
    assert!(done.success(), "cargo {args:?}");
}

/// The engine next to the program under test.
pub fn engine_program() -> PathBuf {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            let path = Path::new(YAP_MCP).with_file_name("yap-engine.exe");
            if !path.is_file() {
                cargo(&[
                    "build",
                    "--quiet",
                    "-p",
                    "micchain-engine",
                    "--bin",
                    "yap-engine",
                ]);
            }
            assert!(path.is_file(), "{} exists", path.display());
            path
        })
        .clone()
}

pub fn fixture() -> PathBuf {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            if let Ok(path) = std::env::var("YAP_VST3_CRASH_FIXTURE") {
                return path.into();
            }
            let target =
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/tmp/vst3-crash-fixture");
            cargo(&[
                "build",
                "--quiet",
                "-p",
                "yap-vst3-crash-fixture",
                "--target-dir",
                &target.to_string_lossy(),
            ]);
            let path = std::fs::canonicalize(target.join("debug/yap_crash_fixture.dll")).unwrap();
            PathBuf::from(path.to_string_lossy().trim_start_matches(r"\\?\"))
        })
        .clone()
}

pub struct Rig {
    engine: Child,
    pub pipe: String,
    pub folder: tempfile::TempDir,
}

impl Rig {
    pub async fn start(policy: Value) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let pipe = format!(
            r"\\.\pipe\yap-mcp-test.{}.{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("mcp.json"), policy.to_string()).unwrap();
        let list = json!([{ "path": fixture(), "classId": FIXTURE_CLASS, "name": "Test plugin",
            "vendor": "yap", "subCategories": "Fx|Dynamics" }]);
        std::fs::write(folder.path().join("plugins.json"), list.to_string()).unwrap();
        let engine = Command::new(engine_program())
            .args(["--pipe", &pipe, "--ephemeral"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let rig = Self {
            engine,
            pipe,
            folder,
        };
        for _ in 0..100 {
            if rig.direct().state().await.is_ok() {
                return rig;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the engine did not answer");
    }

    /// Past yap-mcp, as yap's own window talks to the engine.
    pub fn direct(&self) -> Engine {
        Engine::new(self.pipe.clone())
    }

    pub async fn chain(&self) -> Value {
        self.direct().state().await.unwrap()["settings"]["chain"].clone()
    }

    pub fn command(&self) -> tokio::process::Command {
        let mut command = tokio::process::Command::new(YAP_MCP);
        command
            .args(["--pipe", &self.pipe, "--data"])
            .arg(self.folder.path())
            .arg("--plugins")
            .arg(self.folder.path().join("plugins.json"));
        command
    }

    pub async fn client(&self, lifecycle: ClientLifecycleMode) -> Client {
        let transport = TokioChildProcess::new(self.command()).unwrap();
        me().serve_with_lifecycle(transport, lifecycle)
            .await
            .unwrap()
    }

    /// The server in this process, with a user who answers.
    pub async fn in_process(&self, says: Arc<Says>) -> Client {
        let server = YapServer::new(Setup {
            engine: self.direct(),
            plugins: Plugins {
                list: self.folder.path().join("plugins.json"),
                worker: YAP_MCP.into(),
            },
            store: Store::open(self.folder.path().into()).unwrap(),
            ask: says,
        });
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        tokio::spawn(async move {
            server.serve(theirs).await.unwrap().waiting().await.unwrap();
        });
        me().serve_with_lifecycle(ours, modern()).await.unwrap()
    }

    pub async fn stop(mut self) {
        let _ = self.direct().call("engine.shutdown", Value::Null).await;
        for _ in 0..50 {
            if self.engine.try_wait().unwrap().is_some() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the engine did not stop");
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        // Only if a test failed. It has no audio open.
        let _ = self.engine.kill();
    }
}

pub struct Says(pub Answer, pub Mutex<Vec<Question>>);

impl Says {
    pub fn new(answer: Answer) -> Arc<Self> {
        Arc::new(Self(answer, Mutex::default()))
    }
}

impl Ask for Says {
    fn ask(&self, question: &Question) -> Answer {
        self.1.lock().unwrap().push(question.clone());
        self.0
    }
}

pub fn me() -> ClientConfig {
    let mut info = ClientConfig::default();
    info.client_info = Implementation::new("yap-mcp-test", "1");
    info
}

pub fn modern() -> ClientLifecycleMode {
    ClientLifecycleMode::Discover {
        preferred_versions: vec![ProtocolVersion::V_2026_07_28],
    }
}

pub async fn raw(client: &Client, tool: &str, arguments: Value) -> CallToolResult {
    let mut params = CallToolRequestParams::new(tool.to_owned());
    params.arguments = arguments.as_object().cloned();
    tokio::time::timeout(Duration::from_secs(180), client.call_tool(params))
        .await
        .unwrap()
        .unwrap()
}

pub fn text(result: &CallToolResult) -> String {
    result
        .content
        .iter()
        .filter_map(|c| c.as_text())
        .map(|t| t.text.clone())
        .collect()
}

pub async fn call(client: &Client, tool: &str, arguments: Value) -> Value {
    let result = raw(client, tool, arguments).await;
    assert_ne!(result.is_error, Some(true), "{tool}: {}", text(&result));
    result.structured_content.unwrap()
}

pub async fn refused(client: &Client, tool: &str, arguments: Value) -> String {
    let result = raw(client, tool, arguments).await;
    assert_eq!(
        result.is_error,
        Some(true),
        "{tool} was not refused: {}",
        text(&result)
    );
    text(&result)
}

pub async fn names(client: &Client) -> Vec<String> {
    client
        .list_all_tools()
        .await
        .unwrap()
        .iter()
        .map(|t| t.name.to_string())
        .collect()
}
