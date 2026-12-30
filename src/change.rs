//! Every message earcup can send that changes a setting. A [`Change`] can only be made in this
//! file, from a typed value, and making one whose command and subject aren't on the list
//! doesn't compile. The subject counts too: `f8 0c` is Speak-to-Chat, `f8 09` a factory reset.

use std::fmt::Display;
use std::str::FromStr;

use anyhow::{Context, Result, bail};

use crate::query::{Item, NOISE_BUTTON, NOISE_CONTROL, Table};
use crate::readout::{Functions, to_hex};
use crate::session::{Link, Session};
use crate::settings::{self, NoiseButton, NoiseControl, NoiseMode};

/// The list, as command and subject in table 1. `docs/PLAN.md` has the ones agreed for later.
const fn is_allowed(command: u8, subject: u8) -> bool {
    matches!(
        (command, subject),
        (0x68, 0x17) // noise control
            | (0x68, 0x30) // noise button
    )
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

    /// The headset takes the noise control settings only all together. `None` if the level isn't
    /// one: a headset may report 0 outside ambient sound mode, but there it has to be 1 to 20.
    fn noise_control(wanted: &NoiseControl) -> Option<Self> {
        let (on, mode, lowest) = match wanted.mode {
            NoiseMode::Off => (0, 0, 0),
            NoiseMode::Cancelling => (1, 0, 0),
            NoiseMode::Ambient => (1, 1, 1),
        };
        let level = wanted.ambient_level;
        if !(lowest..=20).contains(&level) || wanted.auto_ambient.is_some() {
            return None;
        }
        let voice = u8::from(wanted.focus_on_voice);
        // The first value is 0 while a slider is being dragged and 1 when it's done.
        Some(Self::new::<0x68, 0x17>(&[1, on, mode, voice, level]))
    }

    fn noise_button(wanted: NoiseButton) -> Self {
        Self::new::<0x68, 0x30>(&[match wanted {
            NoiseButton::CancellingAmbientOff => 1,
            NoiseButton::CancellingAmbient => 2,
            NoiseButton::CancellingOff => 3,
            NoiseButton::AmbientOff => 4,
        }])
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

/// One part of the noise control settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoiseSetting {
    Mode(NoiseMode),
    FocusOnVoice(bool),
    AmbientLevel(AmbientLevel),
}

/// The settings before and after a change. They are the same if there was nothing to change.
#[derive(Debug, PartialEq, Eq)]
pub struct Changed<T> {
    pub before: T,
    pub after: T,
}

impl<T> Changed<T> {
    pub fn map<U>(self, f: impl Fn(T) -> U) -> Changed<U> {
        Changed {
            before: f(self.before),
            after: f(self.after),
        }
    }
}

/// Changes one noise control setting, leaves the others alone, and reads them back.
///
/// The level and focus on voice only in ambient sound mode. With noise cancelling on, the
/// WH-1000XM5 acknowledges another level and keeps the old one, and the apps in `docs/PLAN.md` offer
/// neither outside that mode.
pub fn set_noise_control<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
    setting: NoiseSetting,
) -> Result<Changed<NoiseControl>> {
    let before = current(session, functions, &NOISE_CONTROL, decode)?;

    let mut wanted = before;
    let only_in_ambient = match setting {
        NoiseSetting::Mode(mode) => {
            wanted.mode = mode;
            None
        }
        NoiseSetting::FocusOnVoice(on) => {
            wanted.focus_on_voice = on;
            Some("focus on voice")
        }
        NoiseSetting::AmbientLevel(level) => {
            wanted.ambient_level = level.0;
            Some("the ambient level")
        }
    };
    if wanted == before {
        let after = before;
        return Ok(Changed { before, after });
    }
    if let Some(what) = only_in_ambient
        && before.mode != NoiseMode::Ambient
    {
        bail!(
            "nothing changed: {what} can only be set in ambient sound mode, and noise control is \
             {before} now. `earcup set noise-control ambient` switches it"
        );
    }
    let change = Change::noise_control(&wanted).with_context(|| {
        let level = wanted.ambient_level;
        format!("nothing changed: the headset has {level} as the ambient level, not 1 to 20")
    })?;
    make(session, &NOISE_CONTROL, decode, &change, before, wanted)
}

/// Changes which modes the headset's button goes through, and reads it back.
pub fn set_noise_button<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
    wanted: NoiseButton,
) -> Result<Changed<NoiseButton>> {
    let before = current(session, functions, &NOISE_BUTTON, decode_button)?;
    if wanted == before {
        let after = before;
        return Ok(Changed { before, after });
    }
    let change = Change::noise_button(wanted);
    make(
        session,
        &NOISE_BUTTON,
        decode_button,
        &change,
        before,
        wanted,
    )
}

type Decode<T> = fn(&[u8]) -> Option<T>;

/// Reads a setting before a change. Fails if earcup doesn't know all of the reply.
fn current<L: Link, T>(
    session: &mut Session<L>,
    functions: &Functions,
    item: &Item,
    decode: Decode<T>,
) -> Result<T> {
    let name = item.key.replace('_', " ");
    if !item.applies(functions.of(item.query.table())) {
        bail!("earcup can't change the {name} of this headset yet");
    }
    let reply = session.ask(&item.query)?;
    let reply = reply.with_context(|| format!("the headset didn't tell its {name} setting"))?;
    decode(&reply).with_context(|| {
        let reply = to_hex(&reply);
        format!("nothing changed: earcup can't work with the {name} reply {reply}")
    })
}

/// Sends a change and reads the setting back. Anything but `wanted` is an error.
fn make<L: Link, T: PartialEq + Display>(
    session: &mut Session<L>,
    item: &Item,
    decode: Decode<T>,
    change: &Change,
    before: T,
    wanted: T,
) -> Result<Changed<T>> {
    let name = item.key.replace('_', " ");
    let unsure = || format!("the {name} may or may not have changed; `earcup` shows it");
    session.change(change).with_context(unsure)?;
    let reply = session.ask(&item.query).with_context(unsure)?;
    let after = reply.as_deref().and_then(decode).with_context(unsure)?;
    if after != wanted {
        bail!("the headset didn't keep the change: asked for {wanted}, but it has {after}");
    }
    Ok(Changed { before, after })
}

/// The reply to [`NOISE_CONTROL`], if it is exactly what earcup knows.
fn decode(reply: &[u8]) -> Option<NoiseControl> {
    let known = reply.starts_with(&[0x67, 0x17]) && reply.len() == 7;
    settings::noise_control(reply).filter(|_| known)
}

/// The reply to [`NOISE_BUTTON`], likewise.
fn decode_button(reply: &[u8]) -> Option<NoiseButton> {
    match *reply {
        [0x67, 0x30, value] => settings::noise_button(value),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_list_is_allowed() {
        for command in 0..=255 {
            for subject in 0..=255 {
                let listed = [(0x68, 0x17), (0x68, 0x30)].contains(&(command, subject));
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
    fn noise_control_messages() {
        use NoiseMode::{Ambient, Cancelling, Off};
        for (mode, focus_on_voice, ambient_level, expected) in [
            (Off, false, 20, Some([0x68, 0x17, 1, 0, 0, 0, 20])),
            (Off, true, 0, Some([0x68, 0x17, 1, 0, 0, 1, 0])),
            (Cancelling, false, 0, Some([0x68, 0x17, 1, 1, 0, 0, 0])),
            (Cancelling, true, 9, Some([0x68, 0x17, 1, 1, 0, 1, 9])),
            (Ambient, false, 1, Some([0x68, 0x17, 1, 1, 1, 0, 1])),
            (Ambient, true, 20, Some([0x68, 0x17, 1, 1, 1, 1, 20])),
            (Ambient, false, 0, None),
            (Ambient, false, 21, None),
            (Off, false, 21, None),
        ] {
            let wanted = NoiseControl {
                mode,
                ambient_level,
                focus_on_voice,
                auto_ambient: None,
            };
            let made = Change::noise_control(&wanted);
            let made = made.as_ref().map(Change::payload);
            assert_eq!(made, expected.as_ref().map(|e| &e[..]), "{wanted}");
        }
    }

    #[test]
    fn noise_button_messages_read_back_the_same() {
        for value in 1..=4 {
            let button = decode_button(&[0x67, 0x30, value]).unwrap();
            let made = Change::noise_button(button);
            assert_eq!(made.payload(), [0x68, 0x30, value]);
            assert_eq!(NoiseButton::from_modes(button.modes()), Some(button));
        }
        for unknown in [
            &[0x67, 0x30, 0][..],
            &[0x67, 0x30, 5],
            &[0x67, 0x30],
            &[0x67, 0x30, 1, 0],
        ] {
            assert_eq!(decode_button(unknown), None, "{unknown:02x?}");
        }
    }

    #[test]
    fn unknown_replies_are_not_sent_back() {
        for unknown in [
            &[0x67, 0x17, 1, 2, 0, 0, 20][..],
            &[0x67, 0x17, 1, 1, 2, 0, 20],
            &[0x67, 0x17, 1, 1, 0, 2, 20],
            &[0x67, 0x17, 1, 1, 0, 0],
            &[0x67, 0x17, 1, 1, 0, 0, 20, 0],
            &[0x67, 0x19, 1, 1, 0, 0, 20, 0, 0],
            &[],
        ] {
            assert_eq!(decode(unknown), None, "{unknown:02x?}");
        }
    }
}
