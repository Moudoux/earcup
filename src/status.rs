//! What `earcup status --json` prints: the settings, and what each can be set to. A setting that
//! isn't among the [`Options`] can't be changed.

use anyhow::Result;
use clap::ValueEnum;
use serde::Serialize;

use crate::change::{
    AmbientLevel, decode_assistant, decode_chat_options, decode_dsee, decode_guidance,
    decode_noise_control, decode_pause, decode_power_off, decode_preset, decode_priority,
    decode_speak_to_chat, power_off_options,
};
use crate::query::AUTO_POWER_OFF_OPTIONS;
use crate::readout::{self, Readout, Replies};
use crate::session::{Link, Session};
use crate::settings::{
    self, EqBand, EqLayout, MULTIPOINT, NoiseButton, NoiseMode, PowerOff, Preset, Priority,
    Sensitivity, Settings, TOUCH_PANEL, Timeout,
};

#[derive(Debug, Serialize)]
pub struct Status {
    /// The Bluetooth address, for `--device`.
    pub device: String,
    pub model: String,
    pub firmware: String,
    pub settings: Settings,
    /// What the headset says it has but gave no answer about.
    pub unanswered: Vec<&'static str>,
    pub options: Options,
}

impl Status {
    /// Reads everything, and what can be chosen. Also returns the replies.
    pub fn read<L: Link>(session: &mut Session<L>, device: String) -> Result<(Self, Readout)> {
        let readout = readout::read(session)?;
        let power_off = power_off_options(session, &readout.functions)?;
        let mut unanswered = readout.unanswered.clone();
        if power_off.is_none() && readout.replies.contains_key("auto_power_off") {
            unanswered.push(AUTO_POWER_OFF_OPTIONS.key);
        }
        let status = Self {
            device,
            model: readout.model.clone(),
            firmware: readout.firmware.clone(),
            settings: Settings::decode(&readout.replies),
            unanswered,
            options: Options::new(&readout.replies, &power_off.unwrap_or_default()),
        };
        Ok((status, readout))
    }
}

const SWITCH: [bool; 2] = [true, false];

/// What can be chosen, in the shape and the words of [`Settings`]: a list of values, or a range.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Options {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub noise_control: Option<NoiseOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub noise_button: Option<[NoiseButton; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub equalizer: Option<EqOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dsee: Option<[bool; 2]>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub connection_priority: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speak_to_chat: Option<SpeakToChatOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub touch_panel: Option<[bool; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub multipoint: Option<[bool; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pause_when_removed: Option<[bool; 2]>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub auto_power_off: Vec<&'static str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub voice_assistant: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice_guidance: Option<[bool; 2]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Range {
    pub min: i16,
    pub max: i16,
}

/// The level and focus on voice can only be set in ambient sound mode.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct NoiseOptions {
    pub mode: [NoiseMode; 3],
    pub ambient_level: Range,
    pub focus_on_voice: [bool; 2],
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct EqOptions {
    pub preset: Vec<Preset>,
    /// The levels of the others are fixed.
    pub presets_with_levels: Vec<Preset>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear_bass: Option<Range>,
    pub bands: Vec<BandRange>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct BandRange {
    pub hz: u16,
    #[serde(flatten)]
    pub range: Range,
}

impl EqOptions {
    pub(crate) fn range(&self, band: EqBand) -> Option<Range> {
        match band {
            EqBand::ClearBass => self.clear_bass,
            EqBand::Hz(hz) => self.bands.iter().find(|b| b.hz == hz).map(|b| b.range),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SpeakToChatOptions {
    pub on: [bool; 2],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub sensitivity: &'static [Sensitivity],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub timeout: &'static [Timeout],
}

impl Options {
    /// Goes by the same strict reading as the changes do: a setting with a value that earcup
    /// doesn't know can't be changed. `power_off` is the headset's own list of numbers.
    fn new(replies: &Replies, power_off: &[u8]) -> Self {
        let get = |key: &str| replies.get(key).map(|reply| reply.0.as_slice());
        let general = |name| settings::general(replies, name).and_then(|(_, on)| on);
        let chat = get("speak_to_chat").and_then(decode_speak_to_chat);
        let chat_options = get("speak_to_chat_config").and_then(decode_chat_options);
        let priority = get("connection_priority").and_then(decode_priority);
        let priorities = Priority::value_variants().iter();
        let when = get("auto_power_off").and_then(decode_power_off);
        let whens = PowerOff::value_variants().iter();
        let assistant = get("voice_assistant").and_then(decode_assistant);
        Self {
            noise_control: get("noise_control")
                .and_then(decode_noise_control)
                .map(|_| NoiseOptions {
                    mode: [NoiseMode::Cancelling, NoiseMode::Ambient, NoiseMode::Off],
                    ambient_level: Range {
                        min: i16::from(AmbientLevel::LOWEST),
                        max: i16::from(AmbientLevel::HIGHEST),
                    },
                    focus_on_voice: SWITCH,
                }),
            noise_button: get("noise_button")
                .and_then(crate::change::decode_button)
                .map(|_| NoiseButton::ALL),
            equalizer: EqOptions::new(replies),
            dsee: get("dsee").and_then(decode_dsee).map(|_| SWITCH),
            connection_priority: priorities
                .filter(|_| priority.is_some())
                .filter_map(|priority| settings::connection_priority(*priority as u8))
                .collect(),
            speak_to_chat: chat.map(|_| SpeakToChatOptions {
                on: SWITCH,
                sensitivity: chat_options.map_or(&[], |_| Sensitivity::value_variants()),
                timeout: chat_options.map_or(&[], |_| Timeout::value_variants()),
            }),
            touch_panel: general(TOUCH_PANEL).map(|_| SWITCH),
            multipoint: general(MULTIPOINT).map(|_| SWITCH),
            pause_when_removed: get("pause_when_removed")
                .and_then(decode_pause)
                .map(|_| SWITCH),
            auto_power_off: whens
                .map(|when| *when as u8)
                .filter(|number| when.is_some() && power_off.contains(number))
                .filter_map(settings::auto_power_off)
                .collect(),
            voice_assistant: assistant
                .map(|_| settings::PHONE_ASSISTANT)
                .into_iter()
                .collect(),
            voice_guidance: get("voice_guidance")
                .and_then(decode_guidance)
                .map(|_| SWITCH),
        }
    }
}

impl EqOptions {
    fn new(replies: &Replies) -> Option<Self> {
        let get = |key: &str| replies.get(key).map(|reply| reply.0.as_slice());
        decode_preset(get("eq")?)?;
        let capability = get("eq_capability")?;
        let mut preset = settings::presets(capability)?;
        // They are chosen by name.
        preset.retain(|preset| preset.name().is_some());
        let layout = get("eq_bands").and_then(|bands| EqLayout::new(capability, bands));
        let range = layout.as_ref().map(|layout| Range {
            min: -layout.highest(),
            max: layout.highest(),
        });
        let mut options = Self {
            presets_with_levels: Vec::new(),
            preset,
            clear_bass: None,
            bands: Vec::new(),
        };
        if let (Some(layout), Some(range)) = (layout, range) {
            let with_levels = options.preset.iter().filter(|p| p.takes_levels());
            options.presets_with_levels = with_levels.copied().collect();
            for band in layout.bands {
                match band {
                    EqBand::ClearBass => options.clear_bass = Some(range),
                    EqBand::Hz(hz) => options.bands.push(BandRange { hz, range }),
                }
            }
        }
        Some(options)
    }
}
