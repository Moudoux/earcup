//! Every message earcup can send that changes a setting. A [`Change`] can only be made in this
//! file, from a typed value, and making one whose command and subject aren't on the list
//! doesn't compile. The subject counts too: `f8 0c` is Speak-to-Chat, `f8 09` a factory reset.

use std::str::FromStr;

use anyhow::{Context, Result, bail};

use crate::query::{NOISE_CONTROL, Table};
use crate::readout::{Bytes, Functions, Replies};
use crate::session::{Link, Session};
use crate::settings::rows;

/// The list, as command and subject in table 1. `docs/PLAN.md` has the ones agreed for later.
const fn is_allowed(command: u8, subject: u8) -> bool {
    matches!((command, subject), (0x68, 0x17)) // noise control
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    bytes: Vec<u8>,
}

impl Change {
    fn new<const COMMAND: u8, const SUBJECT: u8>(values: &[u8]) -> Self {
        const {
            assert!(
                is_allowed(COMMAND, SUBJECT),
                "not on the list of changes earcup makes"
            );
        }
        let mut bytes = vec![COMMAND, SUBJECT];
        bytes.extend(values);
        Self { bytes }
    }

    /// The noise control as `current` (the reply to [`NOISE_CONTROL`]) has it, with another
    /// level. The headset takes these settings only all together. `None` if `current` has
    /// anything unknown in it, which would otherwise be sent back.
    pub fn ambient_level(current: &[u8], level: AmbientLevel) -> Option<Self> {
        // The byte after the subject is 0 while a slider is being dragged and 1 when it's done.
        let [0x67, 0x17, _, on @ 0..=1, mode @ 0..=1, voice @ 0..=1, _] = *current else {
            return None;
        };
        Some(Self::new::<0x68, 0x17>(&[1, on, mode, voice, level.0]))
    }

    pub const fn table(&self) -> Table {
        Table::One
    }

    pub fn payload(&self) -> &[u8] {
        &self.bytes
    }

    /// Whether the headset announces this very change: the command plus one, the same values.
    pub fn is_announced_by(&self, kind: u8, message: &[u8]) -> bool {
        kind == self.table() as u8
            && message.first() == Some(&(self.bytes[0] + 1))
            && message[1..] == self.bytes[1..]
    }

    /// The reply to the matching GET once the change is made: the command minus one.
    fn expected_reply(&self) -> Vec<u8> {
        let mut reply = self.bytes.clone();
        reply[0] -= 1;
        reply
    }
}

/// 1 to 20, the range of both `SonyHeadphonesClient` and Gadgetbridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AmbientLevel(u8);

impl FromStr for AmbientLevel {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text.parse() {
            Ok(level @ 1..=20) => Ok(Self(level)),
            _ => Err("the level is a number from 1 to 20"),
        }
    }
}

/// The replies about a setting before and after a change. They are the same if there was
/// nothing to change.
#[derive(Debug, PartialEq, Eq)]
pub struct Changed {
    pub before: Vec<u8>,
    pub after: Vec<u8>,
}

/// Changes the ambient level and nothing else, and reads it back. Only in ambient sound mode:
/// with noise cancelling on, the WH-1000XM5 acknowledges the message and keeps the old level.
pub fn set_ambient_level<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
    level: AmbientLevel,
) -> Result<Changed> {
    if !NOISE_CONTROL.applies(functions.of(Table::One)) {
        bail!("earcup can't change the ambient level of this headset yet");
    }
    let query = &NOISE_CONTROL.query;
    let before = session.ask(query)?;
    let before = before.context("the headset didn't tell its noise control settings")?;
    let change = Change::ambient_level(&before, level).with_context(|| {
        let reply = crate::readout::to_hex(&before);
        format!("nothing changed: earcup doesn't understand the noise control reply {reply}")
    })?;
    if before.last() == Some(&level.0) {
        return Ok(Changed {
            after: before.clone(),
            before,
        });
    }

    if before[3..5] != [1, 1] {
        bail!(
            "nothing changed: the level can only be set in ambient sound mode, and it's {} now. \
             The headset's button switches it",
            describe(&before)
        );
    }

    let unsure = "the ambient level may or may not have changed; `earcup` shows it";
    session.change(&change).context(unsure)?;
    let after = session.ask(query).context(unsure)?.context(unsure)?;
    let wanted = change.expected_reply();
    // All but the third byte, which isn't a setting.
    if after.get(..2) != wanted.get(..2) || after.get(3..) != wanted.get(3..) {
        bail!(
            "the headset didn't keep the change: asked for {}, but it has {}",
            describe(&wanted),
            describe(&after)
        );
    }
    Ok(Changed { before, after })
}

/// A noise control reply in words.
fn describe(reply: &[u8]) -> String {
    let replies = Replies::from([(NOISE_CONTROL.key.to_owned(), Bytes(reply.to_vec()))]);
    let rows = rows(&replies).into_iter();
    rows.map(|(_, value)| value).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_list_is_allowed() {
        for command in 0..=255 {
            for subject in 0..=255 {
                let listed = [(0x68, 0x17)].contains(&(command, subject));
                assert_eq!(
                    is_allowed(command, subject),
                    listed,
                    "{command:#x} {subject:#x}"
                );
            }
        }
    }

    #[test]
    fn levels() {
        for (text, level) in [("1", 1), ("20", 20)] {
            assert_eq!(text.parse(), Ok(AmbientLevel(level)));
        }
        for text in ["0", "21", "-1", "256", "", "x"] {
            assert!(text.parse::<AmbientLevel>().is_err(), "{text}");
        }
    }

    #[test]
    fn only_the_level_differs_from_what_was_read() {
        let change = |reply: &[u8]| Change::ambient_level(reply, AmbientLevel(9));
        for (on, mode, voice) in [(0, 0, 0), (1, 0, 0), (1, 1, 0), (1, 1, 1), (0, 1, 1)] {
            for settled in [0, 1] {
                let made = change(&[0x67, 0x17, settled, on, mode, voice, 20]).unwrap();
                assert_eq!(made.payload(), [0x68, 0x17, 1, on, mode, voice, 9]);
            }
        }
        for unknown in [
            &[0x67, 0x17, 1, 2, 0, 0, 20][..],
            &[0x67, 0x17, 1, 1, 2, 0, 20],
            &[0x67, 0x17, 1, 1, 0, 2, 20],
            &[0x67, 0x17, 1, 1, 0, 0],
            &[0x67, 0x17, 1, 1, 0, 0, 20, 0],
            &[0x67, 0x19, 1, 1, 0, 0, 20],
            &[],
        ] {
            assert_eq!(change(unknown), None, "{unknown:02x?}");
        }
    }
}
