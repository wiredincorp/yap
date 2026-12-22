//! Control protocol, version 2. Meter frames use a separate versioned mapping.
//!
//! Transport: a duplex byte-mode named pipe. Each message is one UTF-8 JSON
//! object terminated by `\n`. The full contract is in `docs/ARCHITECTURE.md`.
//!
//! * Request:  `{"id": 1, "method": "devices.list", "params": {}}`
//! * Response: `{"id": 1, "result": {...}}` or `{"id": 1, "error": {"code": "...", "message": "..."}}`
//! * Event:    `{"event": "devices.changed", "data": {...}}` (server to client, unsolicited)

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Bumped on any change an existing client could not ignore.
pub const PROTOCOL_VERSION: u32 = 2;

/// Far beyond any preset, plugin state included; it only stops a broken client
/// that never ends its line from taking all memory.
pub const MAX_LINE_BYTES: usize = 1 << 30;

pub mod method {
    pub const ENGINE_HELLO: &str = "engine.hello";
    pub const ENGINE_SHUTDOWN: &str = "engine.shutdown";
    pub const DEVICES_LIST: &str = "devices.list";
    pub const AUDIO_GET_STATE: &str = "audio.getState";
    pub const AUDIO_CONFIGURE: &str = "audio.configure";
    pub const AUDIO_START: &str = "audio.start";
    pub const AUDIO_STOP: &str = "audio.stop";
}

pub mod event {
    pub const DEVICES_CHANGED: &str = "devices.changed";
    pub const AUDIO_STATE: &str = "audio.state";
    /// Parameter values changed in a plugin editor: `{id, values: [{paramId, value, text}]}`,
    /// or `{id, reset: true}` when the client should fetch the whole list again.
    pub const PLUGIN_PARAMETERS: &str = "plugins.parameters";
    /// A native plugin editor opened or closed: `{id, open}`.
    pub const PLUGIN_EDITOR: &str = "plugins.editor";
    /// An embedded plugin editor resized itself: `{id, width, height}` in physical pixels.
    pub const PLUGIN_EDITOR_SIZE: &str = "plugins.editorSize";
    /// A global hotkey was used: `{action}`.
    pub const HOTKEY: &str = "hotkeys.pressed";
}

pub mod error_code {
    pub const INVALID_REQUEST: &str = "invalid_request";
    pub const INVALID_PARAMS: &str = "invalid_params";
    pub const UNKNOWN_METHOD: &str = "unknown_method";
    pub const DEVICE_ERROR: &str = "device_error";
    pub const ENGINE_STOPPING: &str = "engine_stopping";
    pub const PLUGIN_ERROR: &str = "plugin_error";
}

#[derive(Debug, Deserialize)]
pub struct Request {
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Serialize)]
pub struct ErrorBody {
    pub code: &'static str,
    pub message: String,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Outgoing {
    Result {
        id: u64,
        result: Value,
    },
    /// `id` is `null` when the request was too malformed to carry one.
    Error {
        id: Option<u64>,
        error: ErrorBody,
    },
    Event {
        event: &'static str,
        data: Value,
    },
}

impl Outgoing {
    pub fn result(id: u64, result: Value) -> Self {
        Self::Result { id, result }
    }

    pub fn error(id: Option<u64>, code: &'static str, message: impl Into<String>) -> Self {
        Self::Error {
            id,
            error: ErrorBody {
                code,
                message: message.into(),
            },
        }
    }

    pub fn event(event: &'static str, data: Value) -> Self {
        Self::Event { event, data }
    }

    /// Serializes to one wire line, including the trailing newline.
    pub fn to_line(&self) -> String {
        let mut line = serde_json::to_string(self).expect("outgoing messages always serialize");
        line.push('\n');
        line
    }
}
