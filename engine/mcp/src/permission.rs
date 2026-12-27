//! Who may do what. Every tool has one of four kinds, `mcp.json` says what
//! each kind may do, and what must be asked is asked in a window of its own
//! that the agent has no way to answer.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// How long "allow for a while" lasts.
pub const GRANT: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tier {
    /// Looks at yap. Changes nothing.
    Read,
    /// Works on a copy, or asks the user something. Changes nothing in yap.
    Preview,
    /// Changes yap in a way that can be undone.
    Edit,
    /// Can be heard by others, reaches a device, or can't be undone.
    Sensitive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Rule {
    Allow,
    Ask,
    Deny,
}

/// `mcp.json`. Only the user writes it; no tool does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Policy {
    /// Stops everything, also what was allowed for a while.
    pub paused: bool,
    pub read: Rule,
    pub preview: Rule,
    pub edit: Rule,
    pub sensitive: Rule,
    /// One tool at a time, over its kind.
    pub tools: BTreeMap<String, Rule>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            paused: false,
            read: Rule::Allow,
            preview: Rule::Allow,
            edit: Rule::Ask,
            sensitive: Rule::Deny,
            tools: BTreeMap::new(),
        }
    }
}

impl Policy {
    /// A missing file is the default. A broken one is an error, never a guess.
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
                format!("yap's permissions file can't be read ({e}), so nothing is allowed")
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!(
                "yap's permissions file can't be read ({error}), so nothing is allowed"
            )),
        }
    }

    pub fn rule(&self, tool: &str, tier: Tier) -> Rule {
        if self.paused {
            return Rule::Deny;
        }
        let rule = self.tools.get(tool).copied().unwrap_or(match tier {
            Tier::Read => self.read,
            Tier::Preview => self.preview,
            Tier::Edit => self.edit,
            Tier::Sensitive => self.sensitive,
        });
        // These are asked about every single time, whatever the file says.
        if tier == Tier::Sensitive && rule == Rule::Allow {
            Rule::Ask
        } else {
            rule
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Once,
    ForAWhile,
    No,
}

/// What the user is asked.
#[derive(Debug, Clone)]
pub struct Question {
    /// What the program says it is. It could say anything.
    pub client: String,
    /// What would happen, in a line.
    pub title: String,
    /// All of it.
    pub details: Vec<String>,
    /// Whether "allow for a while" is offered.
    pub can_last: bool,
}

/// Asks the user. The real one is [`crate::dialog::Window`].
pub trait Ask: Send + Sync {
    fn ask(&self, question: &Question) -> Answer;

    /// Lets a web app in: which of these numbers does its page show?
    fn pair(&self, _app: &str, _numbers: &[String; 3]) -> Option<usize> {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Granted {
    /// `mcp.json` allows it.
    ByPolicy,
    /// The user did, just now.
    ByUser,
    /// The user did, for a while.
    ForAWhile,
}

pub struct Gate {
    /// For a web app: sensitive tools are off whatever the file says.
    from_afar: bool,
    file: PathBuf,
    ask: Arc<dyn Ask>,
    /// Until when edits need no question. Ends with this process.
    until: Mutex<Option<Instant>>,
    /// One question at a time.
    asking: tokio::sync::Mutex<()>,
}

impl Gate {
    pub fn new(file: PathBuf, ask: Arc<dyn Ask>) -> Self {
        Self {
            from_afar: false,
            file,
            ask,
            until: Mutex::new(None),
            asking: tokio::sync::Mutex::new(()),
        }
    }

    /// The same rules for a web app, with grants of its own.
    pub fn for_web_app(&self) -> Self {
        Self {
            from_afar: true,
            ..Self::new(self.file.clone(), Arc::clone(&self.ask))
        }
    }

    /// Read again every time, so a change counts from the next call.
    pub fn policy(&self) -> Result<Policy, String> {
        Policy::load(&self.file)
    }

    pub fn minutes_left(&self) -> Option<u64> {
        let until = (*self.until.lock().unwrap_or_else(|e| e.into_inner()))?;
        let left = until.checked_duration_since(Instant::now())?;
        Some(left.as_secs().div_ceil(60))
    }

    pub fn end_grant(&self) {
        *self.until.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn refusal(&self, tool: &str, tier: Tier, policy: &Policy) -> String {
        if policy.paused {
            return "The user has paused yap-mcp. Don't try again until they say so.".into();
        }
        match tier {
            Tier::Sensitive => format!(
                "{tool} is off. It can be heard by others, reaches a device or can't be undone, so the user has to switch it on: yap-mcp permissions {tool} ask"
            ),
            _ => format!("The user has switched {tool} off."),
        }
    }

    /// Whether a tool may be called at all, without asking anyone.
    pub fn check(&self, tool: &str, tier: Tier) -> Result<Rule, String> {
        let policy = self.policy()?;
        if self.from_afar && tier == Tier::Sensitive && !policy.paused {
            return Err(format!(
                "{tool} can't be used from a web app, only by an agent on the PC or in yap itself."
            ));
        }
        match policy.rule(tool, tier) {
            Rule::Deny => Err(self.refusal(tool, tier, &policy)),
            rule => Ok(rule),
        }
    }

    /// Lets a change through, or says why not. Asks when it has to.
    pub async fn pass(
        &self,
        tool: &str,
        tier: Tier,
        question: Question,
    ) -> Result<Granted, String> {
        let _one = self.asking.lock().await;
        match self.check(tool, tier)? {
            Rule::Allow => return Ok(Granted::ByPolicy),
            Rule::Ask if tier != Tier::Sensitive && self.minutes_left().is_some() => {
                return Ok(Granted::ForAWhile);
            }
            _ => {}
        }
        let question = Question {
            can_last: question.can_last && tier != Tier::Sensitive,
            ..question
        };
        let can_last = question.can_last;
        let ask = Arc::clone(&self.ask);
        let answer = tokio::task::spawn_blocking(move || ask.ask(&question))
            .await
            .map_err(|e| e.to_string())?;
        // Paused while the question was up.
        self.check(tool, tier)?;
        match answer {
            Answer::No => Err(
                "The user did not allow it. Ask them what they would like instead of trying again."
                    .into(),
            ),
            Answer::ForAWhile if can_last => {
                *self.until.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Instant::now() + GRANT);
                Ok(Granted::ForAWhile)
            }
            _ => Ok(Granted::ByUser),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Says(Answer, AtomicUsize);

    impl Ask for Says {
        fn ask(&self, _: &Question) -> Answer {
            self.1.fetch_add(1, Ordering::SeqCst);
            self.0
        }
    }

    fn gate(folder: &Path, file: Option<&str>, answer: Answer) -> (Gate, Arc<Says>) {
        let path = folder.join("mcp.json");
        if let Some(text) = file {
            std::fs::write(&path, text).unwrap();
        }
        let says = Arc::new(Says(answer, AtomicUsize::new(0)));
        (Gate::new(path, says.clone()), says)
    }

    fn question() -> Question {
        Question {
            client: "test".into(),
            title: "x".into(),
            details: vec![],
            can_last: true,
        }
    }

    #[tokio::test]
    async fn out_of_the_box_edits_ask_and_sensitive_ones_are_off() {
        let folder = tempfile::tempdir().unwrap();
        let (gate, says) = gate(folder.path(), None, Answer::Once);
        assert_eq!(gate.check("get_chain", Tier::Read), Ok(Rule::Allow));
        assert_eq!(
            gate.pass("apply_chain", Tier::Edit, question()).await,
            Ok(Granted::ByUser)
        );
        assert_eq!(
            gate.pass("apply_chain", Tier::Edit, question()).await,
            Ok(Granted::ByUser)
        );
        assert_eq!(says.1.load(Ordering::SeqCst), 2, "once means once");
        assert!(
            gate.pass("delete_preset", Tier::Sensitive, question())
                .await
                .is_err()
        );
        assert_eq!(
            says.1.load(Ordering::SeqCst),
            2,
            "what is off isn't asked about"
        );
    }

    #[tokio::test]
    async fn a_grant_covers_edits_only_and_a_pause_ends_everything() {
        let folder = tempfile::tempdir().unwrap();
        let (gate, says) = gate(
            folder.path(),
            Some(r#"{"sensitive":"allow"}"#),
            Answer::ForAWhile,
        );
        for _ in 0..3 {
            assert_eq!(
                gate.pass("apply_chain", Tier::Edit, question()).await,
                Ok(Granted::ForAWhile)
            );
        }
        assert_eq!(says.1.load(Ordering::SeqCst), 1);
        // Allowed in the file, but still asked, every time.
        for _ in 0..2 {
            assert_eq!(
                gate.pass("delete_preset", Tier::Sensitive, question())
                    .await,
                Ok(Granted::ByUser)
            );
        }
        assert_eq!(says.1.load(Ordering::SeqCst), 3);
        std::fs::write(folder.path().join("mcp.json"), r#"{"paused":true}"#).unwrap();
        assert!(
            gate.pass("apply_chain", Tier::Edit, question())
                .await
                .unwrap_err()
                .contains("paused")
        );
        assert!(gate.check("get_chain", Tier::Read).is_err());
    }

    #[tokio::test]
    async fn a_broken_file_allows_nothing() {
        let folder = tempfile::tempdir().unwrap();
        for text in ["{", r#"{"edits":"allow"}"#, r#"{"edit":"yes"}"#] {
            let (gate, says) = gate(folder.path(), Some(text), Answer::Once);
            assert!(gate.check("get_chain", Tier::Read).is_err(), "{text}");
            assert!(
                gate.pass("apply_chain", Tier::Edit, question())
                    .await
                    .is_err()
            );
            assert_eq!(says.1.load(Ordering::SeqCst), 0);
        }
    }

    #[tokio::test]
    async fn no_is_no() {
        let folder = tempfile::tempdir().unwrap();
        let (gate, _) = gate(folder.path(), None, Answer::No);
        assert!(
            gate.pass("apply_chain", Tier::Edit, question())
                .await
                .is_err()
        );
        assert_eq!(gate.minutes_left(), None);
    }
}
