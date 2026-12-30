//! Several changes at once, asked for as JSON in the shape and the words of `earcup status --json`.
//! This only checks them and says what they are: `restore.rs` has the order, and makes them.

use std::path::Path;

use anyhow::{Context, Result};
use clap::ValueEnum;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

use crate::change::{AmbientLevel, BandLevel, ChatOptions, decode_noise_control, decode_preset};
use crate::failure::{self, Failure, Kind};
use crate::readout::Replies;
use crate::restore::{Plan, Planned, Restored, Step, on_off};
use crate::settings::{
    self, Band, EqBand, NoiseButton, NoiseMode, PowerOff, Preset, Priority, Sensitivity, Settings,
    Timeout, signed,
};
use crate::status::{Options, Status};

/// What to change. Whatever isn't mentioned stays as it is.
#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Request {
    #[serde(deserialize_with = "given")]
    noise_control: Option<NoiseRequest>,
    #[serde(deserialize_with = "given")]
    noise_button: Option<NoiseButton>,
    #[serde(deserialize_with = "given")]
    equalizer: Option<EqRequest>,
    #[serde(deserialize_with = "given")]
    dsee: Option<bool>,
    #[serde(deserialize_with = "given")]
    connection_priority: Option<String>,
    #[serde(deserialize_with = "given")]
    speak_to_chat: Option<ChatRequest>,
    #[serde(deserialize_with = "given")]
    touch_panel: Option<bool>,
    #[serde(deserialize_with = "given")]
    multipoint: Option<bool>,
    #[serde(deserialize_with = "given")]
    pause_when_removed: Option<bool>,
    #[serde(deserialize_with = "given")]
    auto_power_off: Option<String>,
    #[serde(deserialize_with = "given")]
    voice_assistant: Option<String>,
    #[serde(deserialize_with = "given")]
    voice_guidance: Option<bool>,
}

#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct NoiseRequest {
    #[serde(deserialize_with = "given")]
    mode: Option<NoiseMode>,
    #[serde(deserialize_with = "given")]
    ambient_level: Option<u8>,
    #[serde(deserialize_with = "given")]
    focus_on_voice: Option<bool>,
}

#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct EqRequest {
    #[serde(deserialize_with = "given")]
    preset: Option<String>,
    #[serde(deserialize_with = "given")]
    clear_bass: Option<i16>,
    bands: Vec<Band>,
}

#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct ChatRequest {
    #[serde(deserialize_with = "given")]
    on: Option<bool>,
    #[serde(deserialize_with = "given")]
    sensitivity: Option<Sensitivity>,
    #[serde(deserialize_with = "given")]
    timeout: Option<Timeout>,
}

/// A value that is there. `null` isn't one, and shouldn't pass for "not mentioned".
fn given<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn invalid(message: impl Into<String>) -> anyhow::Error {
    Failure::new(Kind::Invalid, message).into()
}

/// The new value, or `None` if it is the same as now. What the headset has now can always be asked
/// for, anything else only if it's offered.
fn chosen<T: PartialEq + ToString>(
    name: &str,
    wanted: Option<T>,
    now: Option<&T>,
    offered: &[T],
) -> Result<Option<T>> {
    let Some(wanted) = wanted.filter(|wanted| now != Some(wanted)) else {
        return Ok(None);
    };
    if offered.is_empty() {
        return Err(cant(name));
    }
    if !offered.contains(&wanted) {
        let list: Vec<_> = offered.iter().map(ToString::to_string).collect();
        let (wanted, list) = (wanted.to_string(), list.join("\", \""));
        return Err(invalid(format!(
            "nothing changed: {name} can't be \"{wanted}\". It can be \"{list}\""
        )));
    }
    Ok(Some(wanted))
}

fn cant(name: &str) -> anyhow::Error {
    invalid(format!(
        "nothing changed: earcup can't change {name} of these headphones"
    ))
}

impl Request {
    pub fn parse(text: &str) -> Result<Self> {
        serde_json::from_str(text).map_err(|error| {
            invalid(format!(
                "nothing changed: earcup can't work with this JSON: {error}"
            ))
        })
    }

    /// Checks everything that is asked for, and leaves out what already is that way. `options`
    /// says what can be chosen, and has to be from the same reading as `now`.
    pub fn plan(&self, now: &Replies, options: &Options) -> Result<Plan> {
        let mut plan = Plan::default();
        let has = Settings::decode(now);

        let button = chosen(
            "noise_button",
            self.noise_button,
            has.noise_button.as_ref(),
            options.noise_button.as_ref().map_or(&[], |all| all),
        )?;
        if let (Some(button), Some(before)) = (button, has.noise_button) {
            let step = Step::NoiseButton(button);
            plan.change("Noise button", before.to_string(), button.to_string(), step);
        }
        self.plan_switches(&mut plan, &has, options)?;
        self.plan_choices(&mut plan, &has, options)?;
        if let Some(chat) = &self.speak_to_chat {
            chat.plan(&mut plan, &has, options)?;
        }
        if let Some(noise) = &self.noise_control {
            noise.plan(&mut plan, now)?;
        }
        if let Some(equalizer) = &self.equalizer {
            equalizer.plan(&mut plan, now, &has, options)?;
        }
        plan.sort();
        Ok(plan)
    }

    fn plan_switches(&self, plan: &mut Plan, has: &Settings, options: &Options) -> Result<()> {
        type Make = fn(bool) -> Step;
        for (name, label, wanted, before, offered, step) in [
            (
                "dsee",
                "DSEE",
                self.dsee,
                has.dsee,
                options.dsee,
                Step::Dsee as Make,
            ),
            (
                "pause_when_removed",
                "Pause when removed",
                self.pause_when_removed,
                has.pause_when_removed,
                options.pause_when_removed,
                Step::PauseWhenRemoved,
            ),
            (
                "voice_guidance",
                "Voice guidance",
                self.voice_guidance,
                has.voice_guidance,
                options.voice_guidance,
                Step::VoiceGuidance,
            ),
            (
                "touch_panel",
                "Touch panel",
                self.touch_panel,
                has.touch_panel,
                options.touch_panel,
                Step::TouchPanel,
            ),
            (
                "multipoint",
                "Multipoint",
                self.multipoint,
                has.multipoint,
                options.multipoint,
                Step::Multipoint,
            ),
        ] {
            let offered = offered.as_ref().map_or(&[][..], |both| both);
            if let Some(on) = chosen(name, wanted, before.as_ref(), offered)? {
                plan.change(label, on_off(!on), on_off(on), step(on));
            }
        }
        Ok(())
    }

    /// Those with a name for each value.
    fn plan_choices(&self, plan: &mut Plan, has: &Settings, options: &Options) -> Result<()> {
        let (name, now) = ("connection_priority", has.connection_priority);
        let wanted = self.connection_priority.as_deref();
        if let Some(wanted) = chosen(name, wanted, now.as_ref(), &options.connection_priority)? {
            let mut all = Priority::value_variants().iter();
            let found = all.find(|p| settings::connection_priority(**p as u8) == Some(wanted));
            let step = Step::ConnectionPriority(*found.context("no such priority")?);
            let now = now.unwrap_or_default().to_owned();
            plan.change("Connection priority", now, wanted.to_owned(), step);
        }

        let (name, now) = ("auto_power_off", has.auto_power_off);
        let wanted = self.auto_power_off.as_deref();
        if let Some(wanted) = chosen(name, wanted, now.as_ref(), &options.auto_power_off)? {
            let mut all = PowerOff::value_variants().iter();
            let found = all.find(|when| settings::auto_power_off(**when as u8) == Some(wanted));
            let step = Step::AutoPowerOff(*found.context("no such option")?);
            let now = now.unwrap_or_default().to_owned();
            plan.change("Auto power off", now, wanted.to_owned(), step);
        }

        let (name, now) = ("voice_assistant", has.voice_assistant);
        let wanted = self.voice_assistant.as_deref();
        let new = chosen(name, wanted, now.as_ref(), &options.voice_assistant)?;
        // Switching the panel off sets it to none, and setting it while that is off wasn't tried.
        let goes_off = self.touch_panel == Some(false) && has.touch_panel != Some(false);
        let is_off = self.touch_panel.or(has.touch_panel) == Some(false);
        if (new.is_some() && is_off) || (goes_off && wanted.is_some_and(|w| w != "none")) {
            return Err(invalid(
                "nothing changed: the voice assistant needs the touch panel, and switching that off \
                 sets it to none",
            ));
        }
        if let Some(wanted) = new {
            let now = now.unwrap_or_default().to_owned();
            plan.change(
                "Voice assistant",
                now,
                wanted.to_owned(),
                Step::PhoneAssistant,
            );
        }
        Ok(())
    }
}

impl NoiseRequest {
    fn plan(&self, plan: &mut Plan, now: &Replies) -> Result<()> {
        let name = "noise_control";
        let before = now.get(name).and_then(|r| decode_noise_control(&r.0));
        let before = before.ok_or_else(|| cant(name))?;
        let mut wanted = before;
        wanted.mode = self.mode.unwrap_or(before.mode);
        wanted.ambient_level = self.ambient_level.unwrap_or(before.ambient_level);
        wanted.focus_on_voice = self.focus_on_voice.unwrap_or(before.focus_on_voice);
        if wanted == before {
            return Ok(());
        }
        let other_level = wanted.ambient_level != before.ambient_level;
        if other_level && !AmbientLevel::contains(wanted.ambient_level) {
            return Err(invalid(
                "nothing changed: noise_control.ambient_level is a number from 1 to 20",
            ));
        }
        let other_values = other_level || wanted.focus_on_voice != before.focus_on_voice;
        if other_values && wanted.mode != NoiseMode::Ambient {
            return Err(invalid(format!(
                "nothing changed: the ambient level and focus on voice can only be set in ambient \
                 sound mode, and the mode would be {}",
                wanted.mode
            )));
        }
        let step = Step::NoiseControl(wanted);
        plan.change(
            "Noise control",
            before.to_string(),
            wanted.to_string(),
            step,
        );
        Ok(())
    }
}

impl ChatRequest {
    fn plan(&self, plan: &mut Plan, has: &Settings, options: &Options) -> Result<()> {
        let now = has.speak_to_chat.as_ref();
        let offered = options.speak_to_chat.as_ref();
        let on = chosen(
            "speak_to_chat.on",
            self.on,
            now.map(|chat| &chat.on),
            offered.map_or(&[], |chat| &chat.on),
        )?;
        if let Some(on) = on {
            let step = Step::SpeakToChat(on);
            plan.change("Speak-to-Chat", on_off(!on), on_off(on), step);
        }
        let sensitivity = chosen(
            "speak_to_chat.sensitivity",
            self.sensitivity,
            now.and_then(|chat| chat.sensitivity.as_ref()),
            offered.map_or(&[], |chat| chat.sensitivity),
        )?;
        let timeout = chosen(
            "speak_to_chat.timeout",
            self.timeout,
            now.and_then(|chat| chat.timeout.as_ref()),
            offered.map_or(&[], |chat| chat.timeout),
        )?;
        if sensitivity.is_none() && timeout.is_none() {
            return Ok(());
        }
        let before = now.and_then(|chat| {
            Some(ChatOptions {
                sensitivity: chat.sensitivity?,
                timeout: chat.timeout?,
            })
        });
        let before = before.ok_or_else(|| cant("speak_to_chat"))?;
        let wanted = ChatOptions {
            sensitivity: sensitivity.unwrap_or(before.sensitivity),
            timeout: timeout.unwrap_or(before.timeout),
        };
        let (old, new) = (before.to_string(), wanted.to_string());
        plan.change("Speak-to-Chat options", old, new, Step::ChatOptions(wanted));
        Ok(())
    }
}

impl EqRequest {
    fn plan(
        &self,
        plan: &mut Plan,
        now: &Replies,
        has: &Settings,
        options: &Options,
    ) -> Result<()> {
        let before = now.get("eq").and_then(|reply| decode_preset(&reply.0));
        let (Some(before), Some(offered)) = (before, &options.equalizer) else {
            return Err(cant("equalizer"));
        };
        let presets: Vec<_> = offered.preset.iter().filter_map(|p| p.name()).collect();
        let wanted = self.preset.as_deref();
        let wanted = chosen("equalizer.preset", wanted, before.name().as_ref(), &presets)?;
        let mut all = offered.preset.iter();
        let preset = match wanted {
            Some(name) => *all
                .find(|p| p.name() == Some(name))
                .context("no such preset")?,
            None => before,
        };
        let levels = self.levels(preset == before, has, options)?;
        if preset == before && levels.is_empty() {
            return Ok(());
        }
        if !levels.is_empty() && !offered.presets_with_levels.contains(&preset) {
            return Err(invalid(format!(
                "nothing changed: the levels of {preset} are fixed"
            )));
        }
        let level_now = |band| has.equalizer.as_ref().and_then(|eq| eq.level(band));
        let old: Vec<_> = levels
            .iter()
            .filter_map(|l| Some((l.band, level_now(l.band)?)))
            .collect();
        let new: Vec<_> = levels.iter().map(|l| (l.band, l.level)).collect();
        let (old, new) = (eq_text(before, &old), eq_text(preset, &new));
        plan.change("Equaliser", old, new, Step::Equaliser(preset, levels));
        Ok(())
    }

    /// The levels to set, checked. Those of another preset aren't known, so then it's all of them.
    fn levels(&self, same: bool, has: &Settings, options: &Options) -> Result<Vec<BandLevel>> {
        let bass = self.clear_bass.map(|level| (EqBand::ClearBass, level));
        let bands = self.bands.iter().map(|b| (EqBand::Hz(b.hz), b.level));
        let mut levels: Vec<BandLevel> = Vec::new();
        for (band, level) in bass.into_iter().chain(bands) {
            let range = options.equalizer.as_ref().and_then(|eq| eq.range(band));
            let Some(range) = range else {
                return Err(invalid(format!(
                    "nothing changed: the headset has no band {band}"
                )));
            };
            if !(range.min..=range.max).contains(&level) {
                let (min, max) = (range.min, range.max);
                return Err(invalid(format!(
                    "nothing changed: the level of {band} is from {min} to {max}"
                )));
            }
            if levels.iter().any(|earlier| earlier.band == band) {
                return Err(invalid(format!("nothing changed: {band} is given twice")));
            }
            levels.push(BandLevel { band, level });
        }
        if same && let Some(now) = &has.equalizer {
            levels.retain(|l| now.level(l.band) != Some(l.level));
        }
        Ok(levels)
    }
}

fn eq_text(preset: Preset, levels: &[(EqBand, i16)]) -> String {
    if levels.is_empty() {
        return preset.to_string();
    }
    let levels: Vec<_> = levels
        .iter()
        .map(|(band, level)| format!("{band} {}", signed(*level)))
        .collect();
    format!("{preset} ({})", levels.join(", "))
}

/// What came of it, as JSON. `before` is from the reading that the plan was made with, `status` from
/// the one at the end, or `None` if that failed.
pub fn report(
    restored: &Restored,
    before: &Settings,
    backup: Option<&Path>,
    status: Option<&Status>,
) -> Result<Value> {
    let before = serde_json::to_value(before)?;
    let entry = |change: &Planned, name: &str| {
        let mut wanted = change.to_json();
        let mut old = same_parts(&before[change.setting()], &wanted);
        // The headset takes some settings only together; mention what changes. For the equaliser
        // all of it was asked for.
        if change.setting() != "equalizer" {
            drop_equal(&mut old, &mut wanted);
        }
        json!({"setting": change.setting(), "before": old, name: wanted})
    };
    let applied = restored.done.iter().map(|change| entry(change, "after"));
    let failed = restored.failed.iter().map(|(change, error)| {
        let mut entry = entry(change, "wanted");
        entry["error"] = failure::to_json(failure::kind_of_change(error), error);
        entry
    });
    let left = restored.left.iter().map(|change| entry(change, "wanted"));
    Ok(json!({
        "backup": backup,
        "applied": applied.collect::<Vec<_>>(),
        "failed": failed.collect::<Vec<_>>(),
        "not_tried": left.collect::<Vec<_>>(),
        "status": status,
    }))
}

/// The parts of `all` that `like` has too. Bands go by their frequency.
fn same_parts(all: &Value, like: &Value) -> Value {
    match (all, like) {
        (Value::Object(all), Value::Object(like)) => {
            let parts = like.iter().filter_map(|(key, like)| {
                let part = same_parts(all.get(key)?, like);
                Some((key.clone(), part))
            });
            Value::Object(parts.collect())
        }
        (Value::Array(all), Value::Array(like)) => {
            let has = |band: &&Value| like.iter().any(|l| l["hz"] == band["hz"]);
            Value::Array(all.iter().filter(has).cloned().collect())
        }
        _ => all.clone(),
    }
}

fn drop_equal(old: &mut Value, new: &mut Value) {
    if let (Value::Object(old), Value::Object(new)) = (old, new) {
        new.retain(|key, value| old.get(key) != Some(value));
        old.retain(|key, _| new.contains_key(key));
    }
}
