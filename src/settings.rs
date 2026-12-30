//! What the replies mean. A reply that is too short or has an unknown value is left out here
//! (and shown as bytes by [`rows`]), never guessed.

use std::fmt::{self, Display};

use serde::Serialize;

use crate::query::ITEMS;
use crate::readout::{Replies, to_hex};

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Settings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub battery: Option<Battery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codec: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub noise_control: Option<NoiseControl>,
    /// What the NC/AMB button switches between.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub noise_button: Option<NoiseButton>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub equalizer: Option<Equalizer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dsee: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection_priority: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speak_to_chat: Option<SpeakToChat>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub touch_panel: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub multipoint: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pause_when_removed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_power_off: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice_assistant: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice_guidance: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice_guidance_volume: Option<i8>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum NoiseMode {
    #[serde(rename = "off")]
    Off,
    #[serde(rename = "noise cancelling")]
    Cancelling,
    #[serde(rename = "ambient sound")]
    Ambient,
}

impl Display for NoiseMode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Off => "off",
            Self::Cancelling => "noise cancelling",
            Self::Ambient => "ambient sound",
        })
    }
}

/// The modes the headset's button goes through: any two, or all three.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum NoiseButton {
    #[serde(rename = "noise cancelling, ambient sound, off")]
    CancellingAmbientOff,
    #[serde(rename = "noise cancelling, ambient sound")]
    CancellingAmbient,
    #[serde(rename = "noise cancelling, off")]
    CancellingOff,
    #[serde(rename = "ambient sound, off")]
    AmbientOff,
}

impl NoiseButton {
    pub const fn modes(self) -> &'static [NoiseMode] {
        use NoiseMode::{Ambient, Cancelling, Off};
        match self {
            Self::CancellingAmbientOff => &[Cancelling, Ambient, Off],
            Self::CancellingAmbient => &[Cancelling, Ambient],
            Self::CancellingOff => &[Cancelling, Off],
            Self::AmbientOff => &[Ambient, Off],
        }
    }

    /// The other way around, in any order. `None` for a mode given twice or on its own.
    pub fn from_modes(modes: &[NoiseMode]) -> Option<Self> {
        let all = [
            Self::CancellingAmbientOff,
            Self::CancellingAmbient,
            Self::CancellingOff,
            Self::AmbientOff,
        ];
        all.into_iter().find(|button| {
            let own = button.modes();
            own.len() == modes.len() && own.iter().all(|mode| modes.contains(mode))
        })
    }
}

impl Display for NoiseButton {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let modes: Vec<_> = self.modes().iter().map(NoiseMode::to_string).collect();
        f.write_str(&modes.join(", "))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct NoiseControl {
    pub mode: NoiseMode,
    /// Used in ambient sound mode, but kept in the others too.
    pub ambient_level: u8,
    pub focus_on_voice: bool,
    /// Only on headsets that adjust the level by themselves (WH-1000XM6).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_ambient: Option<bool>,
}

impl Display for NoiseControl {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} (ambient level {}", self.mode, self.ambient_level)?;
        if self.focus_on_voice {
            f.write_str(", focus on voice")?;
        }
        if self.auto_ambient == Some(true) {
            f.write_str(", automatic")?;
        }
        f.write_str(")")
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Equalizer {
    pub preset: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear_bass: Option<i16>,
    pub bands: Vec<Band>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Band {
    pub hz: u16,
    pub level: i16,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SpeakToChat {
    pub on: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sensitivity: Option<&'static str>,
    /// How long after you stop talking the music comes back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<&'static str>,
}

/// In most replies 0 is on and 1 is off.
fn on_is_zero(byte: u8) -> Option<bool> {
    match byte {
        0 => Some(true),
        1 => Some(false),
        _ => None,
    }
}

fn on_is_one(byte: u8) -> Option<bool> {
    on_is_zero(byte).map(|on| !on)
}

impl Settings {
    pub fn decode(replies: &Replies) -> Self {
        let get = |key: &str| replies.get(key).map(|b| b.0.as_slice());
        // The third byte: the value, after the command and the subject.
        let value = |key: &str| get(key).and_then(|r| r.get(2).copied());
        Self {
            battery: get("battery").and_then(battery),
            codec: value("codec").and_then(codec),
            noise_control: get("noise_control").and_then(noise_control),
            noise_button: value("noise_button").and_then(noise_button),
            equalizer: get("eq")
                .and_then(|eq| equalizer(eq, get("eq_capability"), get("eq_bands"))),
            dsee: value("dsee").and_then(on_is_one),
            connection_priority: value("connection_priority").and_then(connection_priority),
            speak_to_chat: value("speak_to_chat").and_then(on_is_zero).map(|on| {
                let config = |i: usize| get("speak_to_chat_config").and_then(|r| r.get(i).copied());
                SpeakToChat {
                    on,
                    sensitivity: config(2).and_then(sensitivity),
                    timeout: config(3).and_then(timeout),
                }
            }),
            touch_panel: general(replies, "TOUCH_PANEL_SETTING").and_then(|(_, on)| on),
            multipoint: general(replies, "MULTIPOINT_SETTING").and_then(|(_, on)| on),
            pause_when_removed: value("pause_when_removed").and_then(on_is_zero),
            auto_power_off: value("auto_power_off").and_then(auto_power_off),
            voice_assistant: value("voice_assistant").and_then(voice_assistant),
            voice_guidance: value("voice_guidance").and_then(on_is_zero),
            voice_guidance_volume: value("voice_guidance_volume").map(u8::cast_signed),
        }
    }
}

fn battery(reply: &[u8]) -> Option<Battery> {
    Some(Battery {
        percent: *reply.get(2)?,
        charging: *reply.get(3)? == 1,
    })
}

fn codec(byte: u8) -> Option<&'static str> {
    Some(match byte {
        0x00 => "none",
        0x01 => "SBC",
        0x02 => "AAC",
        0x10 => "LDAC",
        0x20 => "aptX",
        0x21 => "aptX HD",
        0x30 => "LC3",
        _ => return None,
    })
}

/// `67 <type> <changing> <on> <mode> <voice> <level>`; type 19 (WH-1000XM6) adds `<auto>
/// <sensitivity>`.
pub(crate) fn noise_control(reply: &[u8]) -> Option<NoiseControl> {
    let mode = match (on_is_one(*reply.get(3)?)?, reply.get(4)?) {
        (false, _) => NoiseMode::Off,
        (true, 0) => NoiseMode::Cancelling,
        (true, 1) => NoiseMode::Ambient,
        _ => return None,
    };
    Some(NoiseControl {
        mode,
        focus_on_voice: on_is_one(*reply.get(5)?)?,
        ambient_level: *reply.get(6)?,
        auto_ambient: match reply[1] {
            0x19 => on_is_one(*reply.get(7)?),
            _ => None,
        },
    })
}

pub(crate) fn noise_button(byte: u8) -> Option<NoiseButton> {
    Some(match byte {
        0x01 => NoiseButton::CancellingAmbientOff,
        0x02 => NoiseButton::CancellingAmbient,
        0x03 => NoiseButton::CancellingOff,
        0x04 => NoiseButton::AmbientOff,
        _ => return None,
    })
}

/// The equaliser reply is `57 00 <preset> <count> <step>...`. A step counts from the lowest
/// setting; the capability reply (`51 <type> <bands> <steps> ...`) says how many there are, so
/// the middle one is 0. The band reply (`5b 00 <count>`, then `<unit> <u16>` each) has the
/// frequencies; unit 10 is Clear Bass, which has none.
fn equalizer(reply: &[u8], capability: Option<&[u8]>, bands: Option<&[u8]>) -> Option<Equalizer> {
    let count = usize::from(*reply.get(3)?);
    let levels = reply.get(4..4 + count)?;
    let preset = preset(*reply.get(2)?);
    let steps = capability.filter(|c| c.get(2).copied().map(usize::from) == Some(count))?;
    let middle = i16::from(steps.get(3)?.checked_sub(1)? / 2);
    let info = bands?.get(3..)?;

    let mut equalizer = Equalizer {
        preset,
        clear_bass: None,
        bands: Vec::new(),
    };
    // A headset that lists only the real bands has one value more, which is Clear Bass first.
    let mut levels = levels.iter().map(|step| i16::from(*step) - middle);
    if info.len() / 3 + 1 == count {
        equalizer.clear_bass = levels.next();
    } else if info.len() / 3 != count {
        return None;
    }
    for (band, level) in info.as_chunks::<3>().0.iter().zip(levels) {
        let number = u16::from_be_bytes([band[1], band[2]]);
        match band[0] {
            0x01 => equalizer.bands.push(Band { hz: number, level }),
            0x02 => equalizer.bands.push(Band {
                hz: number.checked_mul(1000)?,
                level,
            }),
            0x10 => equalizer.clear_bass = Some(level),
            _ => return None,
        }
    }
    Some(equalizer)
}

fn preset(id: u8) -> String {
    let name = match id {
        0x00 => "Off",
        0x01 => "Rock",
        0x02 => "Pop",
        0x03 => "Jazz",
        0x04 => "Dance",
        0x05 => "EDM",
        0x06 => "R&B/Hip-Hop",
        0x07 => "Acoustic",
        0x10 => "Bright",
        0x11 => "Excited",
        0x12 => "Mellow",
        0x13 => "Relaxed",
        0x14 => "Vocal",
        0x15 => "Treble Boost",
        0x16 => "Bass Boost",
        0x17 => "Speech",
        0x20 => "Gaming",
        0x30 => "Heavy",
        0x31 => "Clear",
        0x32 => "Hard",
        0x33 => "Soft",
        0xa0 => "Manual",
        0xa1..=0xa5 => return format!("Custom {}", id - 0xa0),
        _ => return format!("Unknown ({id:02x})"),
    };
    name.to_owned()
}

fn connection_priority(byte: u8) -> Option<&'static str> {
    Some(match byte {
        0 => "sound quality",
        1 => "stable connection",
        2 => "low latency",
        _ => return None,
    })
}

fn sensitivity(byte: u8) -> Option<&'static str> {
    Some(match byte {
        0 => "auto",
        1 => "high",
        2 => "low",
        _ => return None,
    })
}

fn timeout(byte: u8) -> Option<&'static str> {
    Some(match byte {
        0 => "short",
        1 => "standard",
        2 => "long",
        3 => "never",
        _ => return None,
    })
}

fn auto_power_off(byte: u8) -> Option<&'static str> {
    Some(match byte {
        0x00 => "after 5 minutes",
        0x01 => "after 30 minutes",
        0x02 => "after 1 hour",
        0x03 => "after 3 hours",
        0x04 => "after 15 minutes",
        0x10 => "when taken off",
        0x11 => "never",
        _ => return None,
    })
}

fn voice_assistant(byte: u8) -> Option<&'static str> {
    Some(match byte {
        0x30 => "the phone's own",
        0x31 => "Google Assistant",
        0x32 => "Amazon Alexa",
        0x33 => "Tencent Xiaowei",
        0x34 => "Sony",
        0x3f => "set on another device",
        0xff => "none",
        _ => return None,
    })
}

/// Finds a "general setting" by the name the headset gives it: which number means what
/// differs between models. Returns its key and, if it is a switch, whether it is on.
fn general(replies: &Replies, name: &str) -> Option<(String, Option<bool>)> {
    (1..=4).find_map(|n| {
        let key = format!("general_{n}");
        // d1 <subject> <type> <format> <length> <name> <length> <summary>
        let info = &replies.get(&format!("{key}_name"))?.0;
        let length = usize::from(*info.get(4)?);
        if info.get(5..5 + length)? != name.as_bytes() {
            return None;
        }
        // d7 <subject> <type> <value>; type 0 is a switch.
        let on = match replies.get(&key)?.0[..] {
            [_, _, 0, value] => on_is_zero(value),
            _ => None,
        };
        Some((key, on))
    })
}

/// The settings as lines of text: a label and a value. Replies that couldn't be decoded are
/// shown as bytes, so nothing the headset said goes unseen.
pub fn rows(replies: &Replies) -> Vec<(String, String)> {
    let settings = Settings::decode(replies);
    let on = |on: bool| if on { "on" } else { "off" }.to_owned();
    let text = |text: &'static str| text.to_owned();
    // The replies that have a line, or need none.
    let mut shown = Vec::new();
    if settings.equalizer.is_some() {
        shown.extend(["eq_capability".to_owned(), "eq_bands".to_owned()]);
    }
    let mut rows = Vec::new();
    let mut add = |key: &str, label: &str, value: Option<String>| {
        if let Some(value) = value {
            shown.push(key.to_owned());
            rows.push((label.to_owned(), value));
        }
    };

    let battery = settings.battery.map(|b| {
        let charging = if b.charging { ", charging" } else { "" };
        format!("{}%{charging}", b.percent)
    });
    add("battery", "Battery", battery);
    add("codec", "Codec", settings.codec.map(text));
    add(
        "noise_control",
        "Noise control",
        settings.noise_control.map(|n| n.to_string()),
    );
    add(
        "noise_button",
        "Noise button",
        settings.noise_button.map(|b| b.to_string()),
    );
    if let Some(eq) = &settings.equalizer {
        add("eq", "Equaliser", Some(eq.preset.clone()));
        let level = |level: i16| {
            if level == 0 {
                "0".to_owned()
            } else {
                format!("{level:+}")
            }
        };
        add("eq", "  Clear Bass", eq.clear_bass.map(level));
        for band in &eq.bands {
            add("eq", &format!("  {} Hz", band.hz), Some(level(band.level)));
        }
    }
    add("dsee", "DSEE", settings.dsee.map(on));
    add(
        "connection_priority",
        "Connection priority",
        settings.connection_priority.map(text),
    );
    if let Some(chat) = &settings.speak_to_chat {
        add("speak_to_chat", "Speak-to-Chat", Some(on(chat.on)));
        if let (Some(sensitivity), Some(timeout)) = (chat.sensitivity, chat.timeout) {
            let config = format!("sensitivity {sensitivity}, timeout {timeout}");
            add("speak_to_chat_config", "  Options", Some(config));
        }
    }
    for (name, label, state) in [
        ("TOUCH_PANEL_SETTING", "Touch panel", settings.touch_panel),
        ("MULTIPOINT_SETTING", "Multipoint", settings.multipoint),
    ] {
        if let (Some((key, _)), Some(state)) = (general(replies, name), state) {
            add(&key, label, Some(on(state)));
            add(&format!("{key}_name"), "", None);
        }
    }
    add(
        "pause_when_removed",
        "Pause when removed",
        settings.pause_when_removed.map(on),
    );
    add(
        "auto_power_off",
        "Auto power off",
        settings.auto_power_off.map(text),
    );
    add(
        "voice_assistant",
        "Voice assistant",
        settings.voice_assistant.map(text),
    );
    add(
        "voice_guidance",
        "Voice guidance",
        settings.voice_guidance.map(on),
    );
    add(
        "voice_guidance_volume",
        "Voice guidance volume",
        settings.voice_guidance_volume.map(|v| format!("{v:+}")),
    );

    for item in ITEMS {
        let Some(reply) = replies.get(item.key) else {
            continue;
        };
        // The name of a general setting is only worth a line when its value isn't understood.
        let owner = item.key.strip_suffix("_name").unwrap_or(item.key);
        if !shown.iter().any(|key| key == item.key || key == owner) {
            shown.push(item.key.to_owned());
            let mut label = item.key.replace('_', " ");
            label[..1].make_ascii_uppercase();
            rows.push((label, format!("{} (not decoded)", to_hex(&reply.0))));
        }
    }
    rows
}
