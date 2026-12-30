//! Reads everything the headset offers. The replies are kept as they came, so a backup holds
//! the headset's own bytes even where earcup doesn't know their meaning.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::failure::{Failure, Kind};
use crate::query::{self, ITEMS, Query, Table};
use crate::session::{Link, Session};

/// Bytes, written as hex in JSON.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bytes(pub Vec<u8>);

pub fn to_hex(bytes: &[u8]) -> String {
    let hex: Vec<_> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    hex.join(" ")
}

impl Serialize for Bytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&to_hex(&self.0))
    }
}

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let bytes: Result<_, _> = text
            .split_whitespace()
            .map(|b| u8::from_str_radix(b, 16))
            .collect();
        bytes.map(Self).map_err(serde::de::Error::custom)
    }
}

/// The numbers of the functions the headset says it has.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Functions {
    pub table_1: Bytes,
    pub table_2: Bytes,
}

impl Functions {
    pub fn of(&self, table: Table) -> &[u8] {
        match table {
            Table::One => &self.table_1.0,
            Table::Two => &self.table_2.0,
        }
    }
}

pub type Replies = BTreeMap<String, Bytes>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Readout {
    pub model: String,
    pub firmware: String,
    pub functions: Functions,
    pub replies: Replies,
    /// What the headset says it has but gave no answer about.
    pub unanswered: Vec<&'static str>,
}

/// Reads who the headset is and what it can do.
pub fn identify<L: Link>(session: &mut Session<L>) -> Result<Readout> {
    let protocol = must(session, &query::PROTOCOL, "its protocol version")?;
    // Version 1 headsets (WH-1000XM4 and older) reply with 4 bytes and have other commands.
    // Then: whether it has table 1 and table 2 (0 is yes).
    let [_, _, _, _, _, _, one, two] = protocol[..] else {
        bail!(Failure::new(
            Kind::Unsupported,
            "this headset speaks the older protocol of the WH-1000XM4 and before, which earcup doesn't"
        ));
    };
    if one != 0 {
        bail!(Failure::new(
            Kind::Unsupported,
            "this headset doesn't offer the settings earcup reads"
        ));
    }
    let model = text(&must(session, &query::MODEL, "its model")?)?;
    let firmware = text(&must(session, &query::FIRMWARE, "its firmware version")?)?;
    let table_1 = functions(&must(session, &query::FUNCTIONS_ONE, "its functions")?)?;
    let table_2 = match two {
        0 => functions(&must(session, &query::FUNCTIONS_TWO, "its functions")?)?,
        _ => Bytes::default(),
    };
    Ok(Readout {
        model,
        firmware,
        functions: Functions { table_1, table_2 },
        replies: Replies::new(),
        unanswered: Vec::new(),
    })
}

/// Reads all the headset has, settings and state.
pub fn read<L: Link>(session: &mut Session<L>) -> Result<Readout> {
    let mut readout = identify(session)?;
    for item in ITEMS {
        if !item.applies(readout.functions.of(item.query.table())) {
            continue;
        }
        match session.ask(&item.query)? {
            Some(reply) => {
                readout.replies.insert(item.key.to_owned(), Bytes(reply));
            }
            None => readout.unanswered.push(item.key),
        }
    }
    Ok(readout)
}

fn must<L: Link>(session: &mut Session<L>, query: &Query, what: &str) -> Result<Vec<u8>> {
    let reply = session.ask(query)?;
    reply.with_context(|| format!("the headset didn't tell {what}"))
}

/// `05 <subject> <length> <text>`
fn text(reply: &[u8]) -> Result<String> {
    let text = reply.get(2).and_then(|n| reply.get(3..3 + usize::from(*n)));
    let text = text.context("the headset sent a text that is cut off")?;
    // It ends up in file names and on the terminal.
    let safe = |c: char| if c.is_ascii_graphic() { c } else { '_' };
    Ok(String::from_utf8_lossy(text).chars().map(safe).collect())
}

/// `07 00 <count>`, then pairs of a function number and a priority.
fn functions(reply: &[u8]) -> Result<Bytes> {
    let pairs = reply
        .get(2)
        .and_then(|n| reply.get(3..3 + 2 * usize::from(*n)));
    let pairs = pairs.context("the headset sent a function list that is cut off")?;
    Ok(Bytes(pairs.iter().step_by(2).copied().collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_as_hex() {
        let bytes = Bytes(vec![0, 0xa0, 0xff]);
        let json = serde_json::to_string(&bytes).unwrap();
        assert_eq!(json, "\"00 a0 ff\"");
        assert_eq!(serde_json::from_str::<Bytes>(&json).unwrap(), bytes);
        assert!(serde_json::from_str::<Bytes>("\"0g\"").is_err());
    }

    #[test]
    fn text_is_safe_to_print_and_checked() {
        assert_eq!(text(&[5, 1, 3, b'X', b'M', b'5']).unwrap(), "XM5");
        assert_eq!(text(&[5, 1, 3, b'.', 0x1b, b'/']).unwrap(), "._/");
        assert!(text(&[5, 1, 9, b'X']).is_err());
    }

    #[test]
    fn function_lists_are_checked() {
        assert_eq!(
            functions(&[7, 0, 2, 0x10, 0xff, 0x12, 1]).unwrap().0,
            [0x10, 0x12]
        );
        assert!(functions(&[7, 0, 2, 0x10, 0xff]).is_err());
    }
}
