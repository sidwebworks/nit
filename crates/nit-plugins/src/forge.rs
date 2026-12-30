//! The forge contract: each method a forge plugin may provide, with what nit sends it and what it
//! answers (`plans/plugin-api.md`). nit calls a method through [`crate::Plugins::forge`], which
//! answers the method's output type or a [`ForgeError`], never JSON to pick apart.

use std::collections::BTreeMap;

use nit_app::types::{PluginFault, SecurityFinding};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// The methods a forge may provide, by the names `nit.forge` callbacks have.
pub const METHODS: &[&str] = &[
    "pull_request",
    "post_review",
    "resolve_thread",
    "reply_thread",
    "viewed_marks",
    "security_alerts",
];

/// One forge method nit calls: its name, what it is sent, what it answers.
pub trait Method {
    const NAME: &'static str;
    type Input: Serialize;
    type Output: DeserializeOwned;
}

/// Why a forge method gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForgeError {
    /// No forge handles the host, or the one that does doesn't provide the method: nit uses its
    /// own code where it has some.
    NotProvided(String),
    /// The plugin said what went wrong (`nit.error`).
    Fault(PluginFault),
    /// It answered, not with what the method returns.
    BadAnswer(String),
    /// It broke (a Lua error), ran too long, was stopped, or is turned off.
    Failed(String),
}

impl std::fmt::Display for ForgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotProvided(why) | Self::BadAnswer(why) | Self::Failed(why) => f.write_str(why),
            Self::Fault(fault) => f.write_str(&fault.message),
        }
    }
}

/// Reads a method's answer as its output type.
///
/// # Errors
/// [`ForgeError::BadAnswer`] when it is not.
pub fn answer<M: Method>(value: serde_json::Value) -> Result<M::Output, ForgeError> {
    serde_json::from_value(value).map_err(|e| {
        ForgeError::BadAnswer(format!("{}'s answer isn't what nit reads: {e}", M::NAME))
    })
}

/// A list in an answer. Lua has one kind of table, and an empty one reaches nit as `{}`: read as
/// an empty list.
fn list<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum ListOrEmpty<T> {
        List(Vec<T>),
        Empty(serde_json::Map<String, serde_json::Value>),
    }
    match ListOrEmpty::deserialize(d)? {
        ListOrEmpty::List(list) => Ok(list),
        ListOrEmpty::Empty(map) if map.is_empty() => Ok(Vec::new()),
        ListOrEmpty::Empty(_) => Err(serde::de::Error::custom("expected a list")),
    }
}

/// An answer nit doesn't read: the method's effect is what it is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Done;

impl<'de> Deserialize<'de> for Done {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        serde::de::IgnoredAny::deserialize(d).map(|_| Done)
    }
}

/// `resolve_thread`: a review thread resolved, or not.
pub struct ResolveThread;

#[derive(Debug, Clone, Serialize)]
pub struct ResolveThreadInput {
    pub thread_id: String,
    pub resolved: bool,
}

impl Method for ResolveThread {
    const NAME: &'static str = "resolve_thread";
    type Input = ResolveThreadInput;
    type Output = Done;
}

/// `viewed_marks` with `action = "read"`: your viewed marks on the pull request.
pub struct ReadViewedMarks;

#[derive(Debug, Clone, Serialize)]
pub struct ReadViewedMarksInput {
    pub action: Read,
    pub owner: String,
    pub name: String,
    pub number: u64,
    /// The pull request's node id.
    pub pr: String,
    /// Your login.
    pub viewer: String,
}

/// `action = "read"`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Read;

impl Serialize for Read {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str("read")
    }
}

/// A file's mark, as the forge says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ViewedState {
    Viewed,
    Unviewed,
    /// Viewed, then changed since.
    Dismissed,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ViewedMarks {
    /// The commit the marks are for.
    #[serde(default)]
    pub head: Option<String>,
    #[serde(default)]
    pub files: BTreeMap<String, ViewedState>,
}

impl Method for ReadViewedMarks {
    const NAME: &'static str = "viewed_marks";
    type Input = ReadViewedMarksInput;
    type Output = ViewedMarks;
}

/// `viewed_marks` with `action = "set"`: files marked viewed, or not.
pub struct SetViewedMarks;

#[derive(Debug, Clone, Serialize)]
pub struct SetViewedMarksInput {
    pub action: Set,
    pub pr: String,
    pub paths: Vec<String>,
    pub viewed: bool,
}

/// `action = "set"`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Set;

impl Serialize for Set {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str("set")
    }
}

impl Method for SetViewedMarks {
    const NAME: &'static str = "viewed_marks";
    type Input = SetViewedMarksInput;
    type Output = Done;
}

/// `security_alerts`: the forge's own security alerts for the repository.
pub struct SecurityAlerts;

#[derive(Debug, Clone, Serialize)]
pub struct SecurityAlertsInput {
    pub owner: String,
    pub name: String,
    pub number: u64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Alerts {
    /// Where the repository's alerts are turned on.
    pub settings: String,
    pub dependabot: AlertRun,
    pub code_scanning: AlertRun,
}

/// One kind of alert: what was found, or why nothing could be.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AlertRun {
    Found {
        #[serde(deserialize_with = "list")]
        alerts: Vec<SecurityFinding>,
    },
    /// The sign-in can't read them.
    NoAccess {
        message: String,
    },
    /// The repository has them off.
    Disabled {
        message: String,
    },
    Failed {
        message: String,
    },
}

impl Method for SecurityAlerts {
    const NAME: &'static str = "security_alerts";
    type Input = SecurityAlertsInput;
    type Output = Alerts;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_input_is_what_the_plugin_reads() {
        let read = ReadViewedMarksInput {
            action: Read,
            owner: "o".into(),
            name: "r".into(),
            number: 7,
            pr: "PR_1".into(),
            viewer: "ann".into(),
        };
        assert_eq!(
            serde_json::to_value(read).unwrap(),
            json!({"action": "read", "owner": "o", "name": "r", "number": 7, "pr": "PR_1", "viewer": "ann"})
        );
        let set = SetViewedMarksInput {
            action: Set,
            pr: "PR_1".into(),
            paths: vec!["a".into()],
            viewed: true,
        };
        assert_eq!(serde_json::to_value(set).unwrap()["action"], "set");
    }

    #[test]
    fn an_answer_is_read_as_its_type_or_refused() {
        let marks = answer::<ReadViewedMarks>(
            json!({"head": "abc", "files": {"a.ts": "VIEWED", "b.ts": "DISMISSED"}}),
        )
        .unwrap();
        assert_eq!(marks.files["b.ts"], ViewedState::Dismissed);
        let wrong = answer::<ReadViewedMarks>(json!({"files": {"a.ts": "SEEN"}}));
        assert!(matches!(wrong, Err(ForgeError::BadAnswer(why)) if why.contains("viewed_marks")));
        assert_eq!(answer::<ResolveThread>(json!(null)), Ok(Done));
        assert_eq!(answer::<ResolveThread>(json!({"ok": true})), Ok(Done));
    }

    #[test]
    fn alerts_say_what_was_found_or_why_not() {
        let alerts = answer::<SecurityAlerts>(json!({
            "settings": "https://github.com/o/r/settings/security_analysis",
            "dependabot": {"state": "found", "alerts": {}},
            "code_scanning": {"state": "no_access", "message": "needs security_events"},
        }))
        .unwrap();
        assert_eq!(alerts.dependabot, AlertRun::Found { alerts: vec![] });
        assert_eq!(
            alerts.code_scanning,
            AlertRun::NoAccess {
                message: "needs security_events".into()
            }
        );
        assert!(answer::<SecurityAlerts>(json!({"dependabot": {"state": "found"}})).is_err());
    }
}
