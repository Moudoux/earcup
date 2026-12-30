//! What the replies mean. A reply that is too short or has an unknown value is left out here
//! (and shown as bytes by [`rows`]), never guessed.

use std::fmt::{self, Display};

use clap::ValueEnum;
use serde::{Deserialize, Serialize, Serializer};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
    pub const ALL: [Self; 4] = [
        Self::CancellingAmbientOff,
        Self::CancellingAmbient,
        Self::CancellingOff,
        Self::AmbientOff,
    ];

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
        Self::ALL.into_iter().find(|button| {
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Equalizer {
    pub preset: Preset,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear_bass: Option<i16>,
    pub bands: Vec<Band>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Band {
    pub hz: u16,
    pub level: i16,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SpeakToChat {
    pub on: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sensitivity: Option<Sensitivity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<Timeout>,
}

/// How easily Speak-to-Chat takes a sound for your voice. The numbers are the headset's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum Sensitivity {
    Auto = 0,
    High = 1,
    Low = 2,
}

impl Display for Sensitivity {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Auto => "auto",
            Self::High => "high",
            Self::Low => "low",
        })
    }
}

/// How long after you stop talking the music comes back. The numbers are the headset's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum Timeout {
    Short = 0,
    Standard = 1,
    Long = 2,
    Never = 3,
}

impl Display for Timeout {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Short => "short",
            Self::Standard => "standard",
            Self::Long => "long",
            Self::Never => "never",
        })
    }
}

/// In most replies 0 is on and 1 is off.
pub(crate) fn on_is_zero(byte: u8) -> Option<bool> {
    match byte {
        0 => Some(true),
        1 => Some(false),
        _ => None,
    }
}

pub(crate) fn on_is_one(byte: u8) -> Option<bool> {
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
            equalizer: get("eq_capability")
                .and_then(|capability| EqLayout::new(capability, get("eq_bands")?))
                .and_then(|layout| layout.decode(get("eq")?)),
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
            touch_panel: general(replies, TOUCH_PANEL).and_then(|(_, on)| on),
            multipoint: general(replies, MULTIPOINT).and_then(|(_, on)| on),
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

/// One slider of the equaliser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EqBand {
    ClearBass,
    Hz(u16),
}

impl Display for EqBand {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::ClearBass => f.write_str("Clear Bass"),
            Self::Hz(hz) => write!(f, "{hz} Hz"),
        }
    }
}

/// A level as people write it: `+3`, `0`, `-3`.
pub fn signed(level: i16) -> String {
    if level == 0 {
        "0".to_owned()
    } else {
        format!("{level:+}")
    }
}

impl Equalizer {
    pub fn level(&self, band: EqBand) -> Option<i16> {
        match band {
            EqBand::ClearBass => self.clear_bass,
            EqBand::Hz(hz) => self.bands.iter().find(|b| b.hz == hz).map(|b| b.level),
        }
    }

    pub(crate) fn level_mut(&mut self, band: EqBand) -> Option<&mut i16> {
        match band {
            EqBand::ClearBass => self.clear_bass.as_mut(),
            EqBand::Hz(hz) => {
                let mut bands = self.bands.iter_mut();
                bands.find(|b| b.hz == hz).map(|b| &mut b.level)
            }
        }
    }
}

impl Display for Equalizer {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let bass = self.clear_bass.map(|level| (EqBand::ClearBass, level));
        let bands = self.bands.iter().map(|b| (EqBand::Hz(b.hz), b.level));
        let levels = bass.into_iter().chain(bands);
        let levels: Vec<_> = levels
            .map(|(band, level)| format!("{band} {}", signed(level)))
            .collect();
        write!(f, "{} ({})", self.preset, levels.join(", "))
    }
}

/// Which slider each value of the equaliser reply is, and how many steps they have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EqLayout {
    pub(crate) bands: Vec<EqBand>,
    steps: u8,
}

impl EqLayout {
    /// The capability reply is `51 <type> <bands> <steps> ...`. The band reply (`5b 00 <count>`,
    /// then `<unit> <u16>` each) has the frequencies; unit 10 is Clear Bass, which has none.
    pub(crate) fn new(capability: &[u8], bands: &[u8]) -> Option<Self> {
        let [0x51, _, count, steps, ..] = *capability else {
            return None;
        };
        let [0x5b, _, listed, ref info @ ..] = *bands else {
            return None;
        };
        let (info, rest) = info.as_chunks::<3>();
        let complete = rest.is_empty() && info.len() == usize::from(listed);
        // The middle step is level 0, so there has to be one.
        if !complete || steps % 2 == 0 {
            return None;
        }
        let mut bands = Vec::new();
        // A headset that lists only the real bands has one value more, which is Clear Bass first.
        if info.len() + 1 == usize::from(count) {
            bands.push(EqBand::ClearBass);
        }
        for [unit, high, low] in info {
            let number = u16::from_be_bytes([*high, *low]);
            let band = match unit {
                0x01 => EqBand::Hz(number),
                0x02 => EqBand::Hz(number.checked_mul(1000)?),
                0x10 => EqBand::ClearBass,
                _ => return None,
            };
            if bands.contains(&band) {
                return None;
            }
            bands.push(band);
        }
        (bands.len() == usize::from(count)).then_some(Self { bands, steps })
    }

    /// The highest level; the lowest is as far below 0.
    pub(crate) fn highest(&self) -> i16 {
        i16::from(self.steps / 2)
    }

    /// The equaliser reply is `57 00 <preset> <count> <step>...`. A step counts from the lowest
    /// level.
    pub(crate) fn decode(&self, reply: &[u8]) -> Option<Equalizer> {
        let [0x57, 0x00, preset, count, ref steps @ ..] = *reply else {
            return None;
        };
        let complete = steps.len() == usize::from(count) && steps.len() == self.bands.len();
        if !complete || steps.iter().any(|step| *step >= self.steps) {
            return None;
        }
        let mut equalizer = Equalizer {
            preset: Preset(preset),
            clear_bass: None,
            bands: Vec::new(),
        };
        for (band, step) in self.bands.iter().zip(steps) {
            let level = i16::from(*step) - self.highest();
            match *band {
                EqBand::ClearBass => equalizer.clear_bass = Some(level),
                EqBand::Hz(hz) => equalizer.bands.push(Band { hz, level }),
            }
        }
        Some(equalizer)
    }

    /// The other way around: the steps, in the headset's order. `None` if a level is missing or
    /// out of range.
    pub(crate) fn encode(&self, equalizer: &Equalizer) -> Option<Vec<u8>> {
        let step = |band: &EqBand| {
            let step = equalizer.level(*band)?.checked_add(self.highest())?;
            u8::try_from(step).ok().filter(|step| *step < self.steps)
        };
        self.bands.iter().map(step).collect()
    }
}

/// A preset of the equaliser, by the number the headset uses for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preset(pub(crate) u8);

impl Preset {
    /// `None` for a number that isn't in the sources.
    pub const fn name(self) -> Option<&'static str> {
        Some(match self.0 {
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
            0xa1 => "Custom 1",
            0xa2 => "Custom 2",
            0xa3 => "Custom 3",
            0xa4 => "Custom 4",
            0xa5 => "Custom 5",
            _ => return None,
        })
    }

    /// Whether its levels can be set: Manual and Custom. Those of the others are Sony's.
    pub const fn takes_levels(self) -> bool {
        matches!(self.0, 0xa0..=0xa5)
    }

    /// Whether `text` is its name, give or take capitals, spaces and punctuation, so that
    /// `bass-boost` is Bass Boost.
    pub fn is_called(self, text: &str) -> bool {
        let plain = |text: &str| {
            let letters = text.chars().filter(char::is_ascii_alphanumeric);
            letters.collect::<String>().to_ascii_lowercase()
        };
        self.name().is_some_and(|name| plain(name) == plain(text))
    }
}

impl Display for Preset {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self.name() {
            Some(name) => f.write_str(name),
            None => write!(f, "Unknown ({:02x})", self.0),
        }
    }
}

impl Serialize for Preset {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// The presets the headset has, if all of the reply makes sense: `51 <type> <bands> <steps>
/// <count>`, then a number, a length and a name (empty on the WH-1000XM5) each.
pub(crate) fn presets(capability: &[u8]) -> Option<Vec<Preset>> {
    let [0x51, _, _, _, count, rest @ ..] = capability else {
        return None;
    };
    let mut rest = rest;
    let mut presets = Vec::new();
    for _ in 0..*count {
        let [id, length, after @ ..] = rest else {
            return None;
        };
        presets.push(Preset(*id));
        rest = after.get(usize::from(*length)..)?;
    }
    rest.is_empty().then_some(presets)
}

/// What comes first when the connection is poor. The numbers are the headset's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[repr(u8)]
pub enum Priority {
    /// The best codec, such as LDAC
    SoundQuality = 0,
    /// Fewer dropouts
    StableConnection = 1,
}

pub(crate) fn connection_priority(byte: u8) -> Option<&'static str> {
    Some(match byte {
        0 => "sound quality",
        1 => "stable connection",
        2 => "low latency",
        _ => return None,
    })
}

pub(crate) fn sensitivity(byte: u8) -> Option<Sensitivity> {
    Some(match byte {
        0 => Sensitivity::Auto,
        1 => Sensitivity::High,
        2 => Sensitivity::Low,
        _ => return None,
    })
}

pub(crate) fn timeout(byte: u8) -> Option<Timeout> {
    Some(match byte {
        0 => Timeout::Short,
        1 => Timeout::Standard,
        2 => Timeout::Long,
        3 => Timeout::Never,
        _ => return None,
    })
}

/// When the headphones switch themselves off. The numbers are the headset's. The times aren't
/// here: the sources disagree on the message for them, and the WH-1000XM5 has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[repr(u8)]
pub enum PowerOff {
    WhenTakenOff = 0x10,
    Never = 0x11,
}

pub(crate) fn auto_power_off(byte: u8) -> Option<&'static str> {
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

/// The only voice assistant that earcup sets.
pub(crate) const PHONE_ASSISTANT: &str = "the phone's own";

pub(crate) fn voice_assistant(byte: u8) -> Option<&'static str> {
    Some(match byte {
        0x30 => PHONE_ASSISTANT,
        0x31 => "Google Assistant",
        0x32 => "Amazon Alexa",
        0x33 => "Tencent Xiaowei",
        0x34 => "Sony",
        0x3f => "set on another device",
        0xff => "none",
        _ => return None,
    })
}

/// The names of general settings that earcup knows.
pub(crate) const TOUCH_PANEL: &str = "TOUCH_PANEL_SETTING";
pub(crate) const MULTIPOINT: &str = "MULTIPOINT_SETTING";

/// The name in the reply `d1 <subject> <type> <format> <length> <name> <length> <summary>`.
pub(crate) fn general_name(info: &[u8]) -> Option<&[u8]> {
    let length = usize::from(*info.get(4)?);
    info.get(5..5 + length)
}

/// Finds a "general setting" by the name the headset gives it: which number means what
/// differs between models. Returns its key and, if it is a switch, whether it is on.
pub(crate) fn general(replies: &Replies, name: &str) -> Option<(String, Option<bool>)> {
    (1..=4).find_map(|n| {
        let key = format!("general_{n}");
        let info = &replies.get(&format!("{key}_name"))?.0;
        if general_name(info)? != name.as_bytes() {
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
        add("eq", "Equaliser", Some(eq.preset.to_string()));
        add("eq", "  Clear Bass", eq.clear_bass.map(signed));
        for band in &eq.bands {
            add("eq", &format!("  {} Hz", band.hz), Some(signed(band.level)));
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
        (TOUCH_PANEL, "Touch panel", settings.touch_panel),
        (MULTIPOINT, "Multipoint", settings.multipoint),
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
