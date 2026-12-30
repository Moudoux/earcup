//! What kind of error something is, so that a program can tell "not connected" from "didn't stick"
//! without reading the text. The kinds are attached to the errors of `anyhow`, which pass them on.

use std::fmt::{self, Display};

use serde::Serialize;
use serde_json::{Value, json};

use crate::change::Dropped;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// No headphones that earcup can talk to are connected.
    NotConnected,
    /// Someone has to pick one.
    SeveralConnected,
    /// Headphones that earcup can't work with.
    Unsupported,
    /// The connection failed or broke off, or the headset stopped answering.
    ConnectionLost,
    /// What was asked for doesn't exist or isn't possible. Nothing was sent.
    Invalid,
    NoBackup,
    /// A change that the headset was never sent.
    NotSent,
    /// A change that was read back as something else.
    NotKept,
    /// The headset asked something about a change that earcup doesn't say yes to.
    Question,
    /// A change that may or may not have been made.
    Unsure,
    Other,
}

/// An error, or the context of one, with its kind.
#[derive(Debug)]
pub struct Failure {
    kind: Kind,
    message: String,
    /// The addresses to pick from, if several are connected.
    devices: Vec<String>,
}

impl Failure {
    pub fn new(kind: Kind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            devices: Vec::new(),
        }
    }

    pub fn several_connected(devices: Vec<String>) -> Self {
        let list = devices.join(", ");
        let message = format!("several are connected; pick one with --device: {list}");
        Self {
            devices,
            ..Self::new(Kind::SeveralConnected, message)
        }
    }
}

impl Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}

/// The kind that was attached last.
pub fn kind(error: &anyhow::Error) -> Kind {
    if error.is::<Dropped>() {
        return Kind::Unsure;
    }
    let failure = error.downcast_ref::<Failure>();
    failure.map_or(Kind::Other, |failure| failure.kind)
}

/// The same for an error about one change: whatever went wrong before it was sent is one kind.
pub fn kind_of_change(error: &anyhow::Error) -> Kind {
    match kind(error) {
        kind @ (Kind::NotKept | Kind::Question | Kind::Unsure) => kind,
        _ => Kind::NotSent,
    }
}

pub fn to_json(kind: Kind, error: &anyhow::Error) -> Value {
    let mut json = json!({"kind": kind, "message": format!("{error:#}")});
    if let Some(failure) = error.downcast_ref::<Failure>()
        && !failure.devices.is_empty()
    {
        json["devices"] = json!(failure.devices);
    }
    json
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{Context, anyhow};

    #[test]
    fn the_last_kind_counts_through_other_context() {
        let lost = || anyhow!(Failure::new(Kind::ConnectionLost, "gone"));
        assert_eq!(kind(&lost().context("reading")), Kind::ConnectionLost);
        assert_eq!(kind_of_change(&lost().context("reading")), Kind::NotSent);
        let unsure: anyhow::Result<()> = Err(lost());
        let unsure = unsure.context(Failure::new(Kind::Unsure, "it may have changed"));
        let unsure = unsure.unwrap_err().context("touch panel");
        assert_eq!(kind(&unsure), Kind::Unsure);
        assert_eq!(kind_of_change(&unsure), Kind::Unsure);
        assert_eq!(
            format!("{unsure:#}"),
            "touch panel: it may have changed: gone"
        );
        assert_eq!(kind(&anyhow!("something")), Kind::Other);
    }

    #[test]
    fn as_json() {
        let devices = vec!["one".to_owned(), "two".to_owned()];
        let error = anyhow!(Failure::several_connected(devices));
        assert_eq!(
            to_json(kind(&error), &error),
            json!({
                "kind": "several_connected",
                "message": "several are connected; pick one with --device: one, two",
                "devices": ["one", "two"],
            })
        );
        let error = anyhow!("something");
        let expected = json!({"kind": "other", "message": "something"});
        assert_eq!(to_json(kind(&error), &error), expected);
    }
}
