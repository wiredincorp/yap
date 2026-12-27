//! Release check: the engine as a program must look at a preset's plugins each
//! time the preset is picked, also in presets that were on disk before. 1.9.1
//! only looked while importing one.
//!
//! `YAP_ENGINE` tries another engine, such as the one inside an installer:
//! `cargo test -p micchain-engine --test old_presets`.
#![cfg(windows)]

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

struct Engine {
    child: Child,
    folder: PathBuf,
    pipe: BufReader<File>,
}

impl Engine {
    /// Starts the program with presets that are there already, and audio off.
    fn start(presets: &[(&str, Value)], scan: Option<&Value>) -> Self {
        let name = format!("yap-old-presets-{}", std::process::id());
        let folder = std::env::temp_dir().join(&name);
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("presets")).unwrap();
        for (name, preset) in presets {
            let file = folder.join("presets").join(format!("{name}.json"));
            fs::write(file, preset.to_string()).unwrap();
        }
        if let Some(scan) = scan {
            fs::write(folder.join("plugin-scan.json"), scan.to_string()).unwrap();
        }
        let address = format!(r"\\.\pipe\{name}");
        let settings = folder.join("settings.json");
        let off = json!({ "version": 1, "audio": { "enabled": false } });
        fs::write(&settings, off.to_string()).unwrap();
        let program = std::env::var("YAP_ENGINE")
            .unwrap_or_else(|_| env!("CARGO_BIN_EXE_yap-engine").to_owned());
        let mut child = Command::new(&program)
            .args(["--exit-when-idle", "--pipe", &address, "--settings"])
            .arg(&settings)
            .env("LOCALAPPDATA", &folder)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap_or_else(|error| panic!("{program} doesn't start: {error}"));
        let since = Instant::now();
        let pipe = loop {
            match OpenOptions::new().read(true).write(true).open(&address) {
                Ok(pipe) => break pipe,
                Err(_) if since.elapsed() < Duration::from_secs(20) => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(error) => {
                    let _ = child.kill();
                    panic!("the engine doesn't answer: {error}");
                }
            }
        };
        Self {
            child,
            folder,
            pipe: BufReader::new(pipe),
        }
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        let request = json!({ "id": 1, "method": method, "params": params });
        writeln!(self.pipe.get_mut(), "{request}").unwrap();
        loop {
            let mut line = String::new();
            assert!(self.pipe.read_line(&mut line).unwrap() > 0, "it hung up");
            let message: Value = serde_json::from_str(&line).unwrap();
            if message.get("event").is_none() {
                return message;
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn a_preset_that_was_there_before_runs_no_file_of_its_own() {
    // Neither is there, so nothing runs even in an engine that would try.
    let theirs = r"C:\yap-test-nothing-here\Theirs.vst3";
    let class = "0123456789ABCDEF0123456789ABCDEF";
    let preset = json!({ "version": 1, "name": "old", "chain": {
        "bypassed": false,
        "effects": [
            { "kind": "gain" },
            { "kind": "plugin", "plugin": { "path": theirs, "classId": class, "name": "Theirs" } },
        ],
    }});
    let plain = json!({ "version": 1, "name": "plain", "chain": {
        "bypassed": false, "effects": [{ "kind": "gain", "gainDb": 3.0 }, { "kind": "limiter" }],
    }});
    let other =
        json!([{ "path": r"C:\VST3\Mine.vst3", "classId": "F".repeat(32), "name": "Mine" }]);
    let presets = [("old", preset.clone()), ("plain", plain)];
    for scan in [None, Some(&other)] {
        let mut engine = Engine::start(&presets, scan);
        // The same request as from the app's menu; the tray's goes the same way.
        let loaded = engine.ask("presets.load", json!({ "name": "old" }));
        assert_eq!(loaded["result"]["leftOut"], json!(["Theirs"]), "{loaded}");
        let effects = &loaded["result"]["settings"]["chain"]["effects"];
        assert_eq!(effects.as_array().map(Vec::len), Some(1), "{loaded}");
        assert!(!loaded.to_string().contains("yap-test-nothing-here"));
        // The saved preset keeps it, for when the user gets the plugin.
        let kept = engine.ask("presets.export", json!({ "name": "old" }));
        let kept: Value = serde_json::from_str(kept["result"]["json"].as_str().unwrap()).unwrap();
        assert_eq!(kept, preset);
        // One without plugins is as it always was.
        let loaded = engine.ask("presets.load", json!({ "name": "plain" }));
        assert_eq!(loaded["result"]["leftOut"], json!([]), "{loaded}");
        let effects = &loaded["result"]["settings"]["chain"]["effects"];
        assert_eq!(effects.as_array().map(Vec::len), Some(2), "{loaded}");
    }
}
