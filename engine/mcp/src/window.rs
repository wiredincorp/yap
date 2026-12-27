//! Asks yap's own window for what the engine knows nothing of: sounds,
//! hotkeys, themes and looks. The window does it with the functions its
//! buttons use, checks every request again and gives back what undoes it.

use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};

const ABSENT: &str = "yap's window is closed, or this yap is older than yap-mcp. \
Sounds, hotkeys, themes and looks need the window open. Ask the user to open or update yap.";

/// One part of what the window keeps, with a revision of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Sounds,
    Hotkeys,
    Looks,
    Plugins,
    /// Leaves nothing behind that could be undone.
    Moment,
}

impl Section {
    pub fn id(self) -> &'static str {
        match self {
            Self::Sounds => "sounds",
            Self::Hotkeys => "hotkeys",
            Self::Looks => "looks",
            Self::Plugins => "plugins",
            Self::Moment => "moment",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Window(Engine);

impl Window {
    /// The window that belongs to this engine.
    pub fn of(engine: &Engine) -> Self {
        Self(engine.window())
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        self.0.call(method, params).await.map_err(|e| match e {
            EngineError::Absent => ABSENT.into(),
            e => e.to_string(),
        })
    }

    pub async fn state(&self) -> Result<Value, String> {
        self.call("window.state", Value::Null).await
    }

    /// All of `changes` or none. `base` is the revision they were made for.
    pub async fn change(
        &self,
        section: Section,
        base: &Value,
        changes: &Value,
    ) -> Result<Value, String> {
        let params = json!({ "section": section.id(), "base": base, "changes": changes });
        self.call("window.change", params).await
    }
}
