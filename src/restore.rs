//! Restoring a backup: which settings differ, and what can't be restored. Also the order in which
//! several changes are made, and making them, which `apply.rs` uses too. It has no messages of its
//! own: everything is changed, and read back, by the functions of `change.rs`.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::backup::{Backup, settings_only};
use crate::change::{
    self, BandLevel, ChatOption, ChatOptions, Multipoint, decode_assistant, decode_chat_options,
    decode_dsee, decode_guidance, decode_noise_control, decode_pause, decode_preset,
    decode_priority, decode_speak_to_chat,
};
use crate::failure::{self, Failure, Kind};
use crate::query;
use crate::readout::{Functions, Replies, to_hex};
use crate::session::{Link, Session};
use crate::settings::{
    self, EqBand, EqLayout, Equalizer, MULTIPOINT, NoiseButton, NoiseControl, PowerOff, Preset,
    Priority, TOUCH_PANEL, general_name, on_is_zero,
};

/// A setting to change, with its values as people read them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub label: &'static str,
    pub now: String,
    pub wanted: String,
    step: Step,
}

impl Planned {
    /// Its name in [`settings::Settings`].
    pub const fn setting(&self) -> &'static str {
        self.step.setting()
    }

    /// What is asked for, in the shape of [`settings::Settings`].
    pub fn to_json(&self) -> Value {
        self.step.to_json()
    }

    /// For `earcup restore --json`, in words.
    pub fn in_words(&self) -> Value {
        json!({"setting": self.label, "before": self.now, "backup": self.wanted})
    }
}

/// A setting that differs, but that earcup can't restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub label: String,
    pub reason: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// In the order they have to be made.
    pub changes: Vec<Planned>,
    pub skipped: Vec<Skipped>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    NoiseButton(NoiseButton),
    Dsee(bool),
    SpeakToChat(bool),
    ChatOptions(ChatOptions),
    PauseWhenRemoved(bool),
    AutoPowerOff(PowerOff),
    VoiceGuidance(bool),
    /// The levels only if they can be set.
    Equaliser(Preset, Vec<BandLevel>),
    NoiseControl(NoiseControl),
    TouchPanel(bool),
    PhoneAssistant,
    ConnectionPriority(Priority),
    Multipoint(bool),
}

impl Plan {
    /// Compares a backup with what the headset has now.
    pub fn new(backup: &Replies, now: &Replies) -> Self {
        let mut plan = Self::default();
        let all = Compared { backup, now };

        let button = |r: &[u8]| match *r {
            [0x67, 0x30, value] => settings::noise_button(value),
            _ => None,
        };
        plan.add(
            &all,
            "noise_button",
            "Noise button",
            button,
            Step::NoiseButton,
        );
        let dsee = |r: &[u8]| decode_dsee(r);
        plan.add(&all, "dsee", "DSEE", dsee, |on| Step::Dsee(on.0));
        let chat = |r: &[u8]| decode_speak_to_chat(r);
        plan.add(&all, "speak_to_chat", "Speak-to-Chat", chat, |on| {
            Step::SpeakToChat(on.0)
        });
        let options = |r: &[u8]| decode_chat_options(r);
        let label = "Speak-to-Chat options";
        plan.add(
            &all,
            "speak_to_chat_config",
            label,
            options,
            Step::ChatOptions,
        );
        let pause = |r: &[u8]| decode_pause(r);
        plan.add(
            &all,
            "pause_when_removed",
            "Pause when removed",
            pause,
            |on| Step::PauseWhenRemoved(on.0),
        );
        plan.auto_power_off(&all);
        plan.voice_guidance(&all);

        plan.equaliser(&all);
        let noise = |r: &[u8]| decode_noise_control(r);
        plan.add(
            &all,
            "noise_control",
            "Noise control",
            noise,
            Step::NoiseControl,
        );
        plan.touch_panel_and_assistant(&all);
        plan.connection_priority(&all);
        plan.general(&all, MULTIPOINT, "Multipoint", Step::Multipoint);
        plan.others(&all);
        plan.sort();
        plan
    }

    /// Puts the changes in the order they have to be made.
    pub(crate) fn sort(&mut self) {
        self.changes.sort_by_key(|change| change.step.order());
    }

    /// Whether the headset drops all its Bluetooth connections for one of the changes.
    pub fn drops_connections(&self) -> bool {
        let mut steps = self.changes.iter().map(|change| &change.step);
        steps.any(|step| matches!(step, Step::Multipoint(_)))
    }

    /// Whether one of the changes interrupts the sound and changes the codec.
    pub fn changes_codec(&self) -> bool {
        let mut steps = self.changes.iter().map(|change| &change.step);
        steps.any(|step| matches!(step, Step::ConnectionPriority(_)))
    }

    /// What `earcup restore --dry-run --json` prints: what a restore of `backup`, which is in
    /// `file`, would do.
    pub fn preview(&self, file: &Path, backup: &Backup) -> Value {
        json!({
            "file": file,
            "created": backup.created,
            "firmware": backup.firmware,
            "changes": self.changes.iter().map(Planned::in_words).collect::<Vec<_>>(),
            "skipped": self.skipped_json(),
            "drops_connections": self.drops_connections(),
            "changes_codec": self.changes_codec(),
        })
    }

    pub fn skipped_json(&self) -> Vec<Value> {
        let skipped = self.skipped.iter();
        let skipped = skipped.map(|s| json!({"setting": s.label, "reason": s.reason}));
        skipped.collect()
    }

    fn skip(&mut self, label: impl Into<String>, reason: impl Into<String>) {
        let (label, reason) = (label.into(), reason.into());
        self.skipped.push(Skipped { label, reason });
    }

    pub(crate) fn change(&mut self, label: &'static str, now: String, wanted: String, step: Step) {
        self.changes.push(Planned {
            label,
            now,
            wanted,
            step,
        });
    }

    /// The replies about a setting if they differ. A setting that the headset doesn't have now is
    /// skipped; one that the backup doesn't have is none of its business.
    fn differing<'a>(
        &mut self,
        all: &Compared<'a>,
        key: &str,
        label: &str,
    ) -> Option<(&'a [u8], &'a [u8])> {
        let backup = all.backup.get(key)?;
        let Some(now) = all.now.get(key) else {
            self.skip(label, "the headphones don't have it now");
            return None;
        };
        (backup != now).then_some((&backup.0, &now.0))
    }

    /// Adds a setting if it differs and earcup knows both values, or skips it.
    fn add<T: PartialEq + ToString>(
        &mut self,
        all: &Compared,
        key: &str,
        label: &'static str,
        decode: impl Fn(&[u8]) -> Option<T>,
        step: impl Fn(T) -> Step,
    ) {
        let Some((backup, now)) = self.differing(all, key, label) else {
            return;
        };
        match (decode(backup), decode(now)) {
            (None, _) => self.skip(label, unknown_backup(backup)),
            (_, None) => self.skip(label, unknown_now(now)),
            (Some(backup), Some(now)) if backup != now => {
                self.change(label, now.to_string(), backup.to_string(), step(backup));
            }
            _ => {}
        }
    }

    fn auto_power_off(&mut self, all: &Compared) {
        let (key, label) = ("auto_power_off", "Auto power off");
        let Some((backup, now)) = self.differing(all, key, label) else {
            return;
        };
        let wanted = match *backup {
            [0x27, 0x05, 0x10, 0] => PowerOff::WhenTakenOff,
            [0x27, 0x05, 0x11, 0] => PowerOff::Never,
            _ => return self.skip(label, unknown_backup(backup)),
        };
        // A time can't be set, but it can be replaced.
        let Some(now) = change::decode_power_off(now) else {
            return self.skip(label, unknown_now(now));
        };
        let name = settings::auto_power_off(wanted as u8).unwrap_or_default();
        self.change(
            label,
            now.to_owned(),
            name.to_owned(),
            Step::AutoPowerOff(wanted),
        );
    }

    fn connection_priority(&mut self, all: &Compared) {
        let (key, label) = ("connection_priority", "Connection priority");
        let Some((backup, now)) = self.differing(all, key, label) else {
            return;
        };
        let wanted = match *backup {
            [0xe7, 0x00, 0] => Priority::SoundQuality,
            [0xe7, 0x00, 1] => Priority::StableConnection,
            _ => return self.skip(label, unknown_backup(backup)),
        };
        let Some(now) = decode_priority(now) else {
            return self.skip(label, unknown_now(now));
        };
        let name = settings::connection_priority(wanted as u8).unwrap_or_default();
        let step = Step::ConnectionPriority(wanted);
        self.change(label, now.to_owned(), name.to_owned(), step);
    }

    /// The language can't be set.
    fn voice_guidance(&mut self, all: &Compared) {
        let (key, label) = ("voice_guidance", "Voice guidance");
        let Some((backup, now)) = self.differing(all, key, label) else {
            return;
        };
        let (Some(wanted), Some(has)) = (decode_guidance(backup), decode_guidance(now)) else {
            let reason = if decode_guidance(backup).is_none() {
                unknown_backup(backup)
            } else {
                unknown_now(now)
            };
            return self.skip(label, reason);
        };
        if wanted.on != has.on {
            let step = Step::VoiceGuidance(wanted.on);
            self.change(label, on_off(has.on), on_off(wanted.on), step);
        }
        if wanted.language != has.language {
            let reason = format!(
                "earcup can't set it (language {:02x}, in the backup {:02x})",
                has.language, wanted.language
            );
            self.skip("Voice guidance language", reason);
        }
    }

    /// The preset and its levels go together: only the levels of the active preset can be set, or
    /// even read.
    fn equaliser(&mut self, all: &Compared) {
        let (key, label) = ("eq", "Equaliser");
        let Some((backup, now)) = self.differing(all, key, label) else {
            return;
        };
        let Some(preset) = decode_preset(backup) else {
            return self.skip(label, unknown_backup(backup));
        };
        let Some(preset_now) = decode_preset(now) else {
            return self.skip(label, unknown_now(now));
        };
        if !preset.takes_levels() {
            if preset == preset_now {
                let reason = format!("the levels of {preset} are fixed");
                return self.skip("Equaliser levels", reason);
            }
            let step = Step::Equaliser(preset, Vec::new());
            return self.change(label, preset_now.to_string(), preset.to_string(), step);
        }
        let Some(wanted) = equalizer(all.backup) else {
            return self.skip(label, unknown_backup(backup));
        };
        let has = equalizer(all.now).map_or_else(|| preset_now.to_string(), |eq| eq.to_string());
        let step = Step::Equaliser(preset, levels(&wanted));
        self.change(label, has, wanted.to_string(), step);
    }

    /// A switch among the general settings, which are found by name.
    fn general(
        &mut self,
        all: &Compared,
        name: &str,
        label: &'static str,
        step: impl Fn(bool) -> Step,
    ) {
        let Some(backup) = general(all.backup, name.as_bytes()) else {
            return;
        };
        let Some(now) = general(all.now, name.as_bytes()) else {
            return self.skip(label, "the headphones don't have it now");
        };
        match (switch(backup), switch(now)) {
            _ if backup == now => {}
            (None, _) => self.skip(label, unknown_backup(backup)),
            (_, None) => self.skip(label, unknown_now(now)),
            (Some(backup), Some(now)) => {
                self.change(label, on_off(now), on_off(backup), step(backup));
            }
        }
    }

    fn touch_panel_and_assistant(&mut self, all: &Compared) {
        self.general(all, TOUCH_PANEL, "Touch panel", Step::TouchPanel);
        let label = "Voice assistant";
        let goes_off = |change: &Planned| change.step == Step::TouchPanel(false);
        let goes_off = self.changes.iter().any(goes_off);
        let panel = general(all.now, TOUCH_PANEL.as_bytes()).and_then(switch);
        let goes_on = |change: &Planned| change.step == Step::TouchPanel(true);
        let stays_off = panel == Some(false) && !self.changes.iter().any(goes_on);

        let Some(backup) = all.backup.get("voice_assistant") else {
            return;
        };
        let Some(now) = all.now.get("voice_assistant") else {
            return self.skip(label, "the headphones don't have it now");
        };
        let (Some(wanted), Some(has)) = (decode_assistant(&backup.0), decode_assistant(&now.0))
        else {
            if backup != now {
                let reason = if decode_assistant(&backup.0).is_none() {
                    unknown_backup(&backup.0)
                } else {
                    unknown_now(&now.0)
                };
                self.skip(label, reason);
            }
            return;
        };
        // What it will be once the panel is done.
        let then = if goes_off { "none" } else { has };
        if wanted == then {
            return;
        }
        if wanted != "the phone's own" {
            let reason = format!("earcup can only set the phone's own, not {wanted}");
            self.skip(label, reason);
        } else if goes_off || stays_off {
            self.skip(
                label,
                "it needs the touch panel, which is off in the backup",
            );
        } else {
            self.change(
                label,
                has.to_owned(),
                wanted.to_owned(),
                Step::PhoneAssistant,
            );
        }
    }

    /// Everything else that differs is skipped, but not silently.
    fn others(&mut self, all: &Compared) {
        const HANDLED: [&str; 11] = [
            "noise_button",
            "dsee",
            "speak_to_chat",
            "speak_to_chat_config",
            "pause_when_removed",
            "auto_power_off",
            "voice_guidance",
            "eq",
            "noise_control",
            "voice_assistant",
            "connection_priority",
        ];
        for key in settings_only(all.backup).keys() {
            // What the equaliser can do isn't a setting, and the general ones go by name.
            let is_other = !key.starts_with("general_")
                && !["eq_capability", "eq_bands"].contains(&key.as_str())
                && !HANDLED.contains(&key.as_str());
            if is_other {
                let mut label = key.replace('_', " ");
                if let Some(first) = label.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                if self.differing(all, key, &label).is_some() {
                    self.skip(label, "earcup can't set it");
                }
            }
        }
        for (name, backup) in generals(all.backup) {
            if [TOUCH_PANEL.as_bytes(), MULTIPOINT.as_bytes()].contains(&name) {
                continue;
            }
            let label = String::from_utf8_lossy(name).into_owned();
            match general(all.now, name) {
                None => self.skip(label, "the headphones don't have it now"),
                Some(now) if now != backup => self.skip(label, "earcup can't set it"),
                Some(_) => {}
            }
        }
    }
}

struct Compared<'a> {
    backup: &'a Replies,
    now: &'a Replies,
}

fn unknown_backup(reply: &[u8]) -> String {
    format!("earcup can't set what the backup has ({})", to_hex(reply))
}

fn unknown_now(reply: &[u8]) -> String {
    format!(
        "earcup doesn't know the value it has now ({})",
        to_hex(reply)
    )
}

pub(crate) fn on_off(on: bool) -> String {
    if on { "on" } else { "off" }.to_owned()
}

/// The equaliser with its levels.
fn equalizer(replies: &Replies) -> Option<Equalizer> {
    let get = |key: &str| replies.get(key).map(|reply| reply.0.as_slice());
    EqLayout::new(get("eq_capability")?, get("eq_bands")?)?.decode(get("eq")?)
}

fn levels(equalizer: &Equalizer) -> Vec<BandLevel> {
    let bass = equalizer.clear_bass.map(|level| BandLevel {
        band: EqBand::ClearBass,
        level,
    });
    let bands = equalizer.bands.iter().map(|band| BandLevel {
        band: EqBand::Hz(band.hz),
        level: band.level,
    });
    bass.into_iter().chain(bands).collect()
}

/// The general settings: the name of each, and its type and value.
fn generals(replies: &Replies) -> impl Iterator<Item = (&[u8], &[u8])> {
    (1..=4).filter_map(|n| {
        let name = general_name(&replies.get(&format!("general_{n}_name"))?.0)?;
        let value = replies.get(&format!("general_{n}"))?.0.get(2..)?;
        Some((name, value))
    })
}

fn general<'a>(replies: &'a Replies, name: &[u8]) -> Option<&'a [u8]> {
    generals(replies).find_map(|(n, value)| (n == name).then_some(value))
}

/// Type 0 is a switch.
fn switch(value: &[u8]) -> Option<bool> {
    match *value {
        [0, value] => on_is_zero(value),
        _ => None,
    }
}

/// How far a step got.
enum Outcome {
    Done,
    /// The headset dropped the connection for it, so it has to be read over a new one.
    Dropped,
}

impl Step {
    /// When it's its turn.
    const fn order(&self) -> u8 {
        match self {
            // These don't depend on each other.
            Self::NoiseButton(_) => 0,
            Self::Dsee(_) => 1,
            Self::SpeakToChat(_) => 2,
            Self::ChatOptions(_) => 3,
            Self::PauseWhenRemoved(_) => 4,
            Self::AutoPowerOff(_) => 5,
            Self::VoiceGuidance(_) => 6,
            Self::Equaliser(..) => 7,
            Self::NoiseControl(_) => 8,
            // Switching the panel off sets the assistant to none, so the panel goes first.
            Self::TouchPanel(_) => 9,
            Self::PhoneAssistant => 10,
            // It can reset the connection, and multipoint always drops it.
            Self::ConnectionPriority(_) => 11,
            Self::Multipoint(_) => 12,
        }
    }

    const fn setting(&self) -> &'static str {
        match self {
            Self::NoiseButton(_) => "noise_button",
            Self::Dsee(_) => "dsee",
            Self::SpeakToChat(_) | Self::ChatOptions(_) => "speak_to_chat",
            Self::PauseWhenRemoved(_) => "pause_when_removed",
            Self::AutoPowerOff(_) => "auto_power_off",
            Self::VoiceGuidance(_) => "voice_guidance",
            Self::Equaliser(..) => "equalizer",
            Self::NoiseControl(_) => "noise_control",
            Self::TouchPanel(_) => "touch_panel",
            Self::PhoneAssistant => "voice_assistant",
            Self::ConnectionPriority(_) => "connection_priority",
            Self::Multipoint(_) => "multipoint",
        }
    }

    fn to_json(&self) -> Value {
        match self {
            Self::NoiseButton(button) => json!(button),
            Self::Dsee(on)
            | Self::PauseWhenRemoved(on)
            | Self::VoiceGuidance(on)
            | Self::TouchPanel(on)
            | Self::Multipoint(on) => json!(on),
            Self::SpeakToChat(on) => json!({"on": on}),
            Self::ChatOptions(ChatOptions {
                sensitivity,
                timeout,
            }) => json!({"sensitivity": sensitivity, "timeout": timeout}),
            Self::AutoPowerOff(when) => json!(settings::auto_power_off(*when as u8)),
            Self::ConnectionPriority(priority) => {
                json!(settings::connection_priority(*priority as u8))
            }
            Self::PhoneAssistant => json!(settings::PHONE_ASSISTANT),
            Self::NoiseControl(noise) => json!(noise),
            Self::Equaliser(preset, levels) => {
                let mut json = json!({"preset": preset});
                let mut bands = Vec::new();
                for BandLevel { band, level } in levels {
                    match band {
                        EqBand::ClearBass => json["clear_bass"] = json!(level),
                        EqBand::Hz(hz) => bands.push(json!({"hz": hz, "level": level})),
                    }
                }
                if !bands.is_empty() {
                    json["bands"] = json!(bands);
                }
                json
            }
        }
    }

    fn make<L: Link>(&self, session: &mut Session<L>, functions: &Functions) -> Result<Outcome> {
        match self {
            Self::NoiseButton(button) => {
                change::set_noise_button(session, functions, *button)?;
            }
            Self::Dsee(on) => {
                change::set_dsee(session, functions, *on)?;
            }
            Self::SpeakToChat(on) => {
                change::set_speak_to_chat(session, functions, *on)?;
            }
            Self::ChatOptions(ChatOptions {
                sensitivity,
                timeout,
            }) => {
                let sensitivity = ChatOption::Sensitivity(*sensitivity);
                change::set_chat_option(session, functions, sensitivity)?;
                change::set_chat_option(session, functions, ChatOption::Timeout(*timeout))?;
            }
            Self::PauseWhenRemoved(on) => {
                change::set_pause_when_removed(session, functions, *on)?;
            }
            Self::AutoPowerOff(when) => {
                change::set_auto_power_off(session, functions, *when)?;
            }
            Self::VoiceGuidance(on) => {
                change::set_voice_guidance(session, functions, *on)?;
            }
            Self::Equaliser(preset, levels) => {
                let name = preset.name().context("the preset has no name")?;
                change::set_preset(session, functions, name)?;
                if !levels.is_empty() {
                    change::set_levels(session, functions, levels)?;
                }
            }
            Self::NoiseControl(wanted) => {
                change::restore_noise_control(session, functions, wanted)?;
            }
            Self::TouchPanel(on) => {
                change::set_touch_panel(session, functions, *on)?;
            }
            Self::PhoneAssistant => {
                change::set_phone_assistant(session, functions)?;
            }
            Self::ConnectionPriority(priority) => {
                change::set_connection_priority(session, functions, *priority)?;
            }
            Self::Multipoint(on) => {
                let result = change::set_multipoint(session, functions, *on)?;
                if result == Multipoint::Dropped {
                    return Ok(Outcome::Dropped);
                }
            }
        }
        Ok(Outcome::Done)
    }

    /// Whether the connection may be gone after it.
    const fn can_drop(&self) -> bool {
        matches!(self, Self::ConnectionPriority(_) | Self::Multipoint(_))
    }

    /// For those that can drop the connection: fails unless the headset has the new value.
    fn check<L: Link>(&self, session: &mut Session<L>, functions: &Functions) -> Result<()> {
        let is_made = match self {
            Self::ConnectionPriority(priority) => {
                change::has_priority(session, functions, *priority)?
            }
            Self::Multipoint(on) => change::multipoint(session, functions)? == *on,
            _ => true,
        };
        if !is_made {
            bail!(Failure::new(
                Kind::NotKept,
                "the headset came back with the old value"
            ));
        }
        Ok(())
    }
}

/// How long to wait for a headset that dropped the connection.
#[derive(Debug, Clone, Copy)]
pub struct Patience {
    pub limit: Duration,
    pub pause: Duration,
}

impl Patience {
    /// Tries until it works or the time is up. Right after a dropped connection a new one can fail,
    /// or still give the old state.
    pub fn retry<T>(&self, mut attempt: impl FnMut() -> Result<T>) -> Result<T> {
        let start = Instant::now();
        loop {
            let result = attempt();
            if result.is_ok() || start.elapsed() >= self.limit {
                return result;
            }
            std::thread::sleep(self.pause);
        }
    }
}

/// What came of a plan.
#[derive(Debug, Default)]
pub struct Restored {
    /// Those that were made and read back.
    pub done: Vec<Planned>,
    pub failed: Vec<(Planned, anyhow::Error)>,
    /// Those that weren't tried, because the connection was lost.
    pub left: Vec<Planned>,
}

/// Makes the changes of a plan, in order.
///
/// One that fails doesn't stop the others, unless the connection is gone when it shouldn't be.
/// `connect` makes one attempt at a new connection.
pub fn restore<L: Link>(
    plan: &Plan,
    patience: Patience,
    mut connect: impl FnMut() -> Result<(Session<L>, Functions)>,
) -> Result<Restored> {
    let mut restored = Restored::default();
    let mut connection = None;
    let mut changes = plan.changes.iter().cloned();
    for change in changes.by_ref() {
        if connection.is_none() {
            let made = patience.retry(&mut connect);
            // Nothing was sent for this change yet.
            match made {
                Ok(made) => connection = Some(made),
                Err(error) if restored.done.is_empty() && restored.failed.is_empty() => {
                    return Err(error.context("nothing changed"));
                }
                Err(error) => {
                    restored.failed.push((change, error));
                    break;
                }
            }
        }
        let Some((session, functions)) = connection.as_mut() else {
            break;
        };
        let step = &change.step;
        let mut result = step.make(session, functions);
        let mut is_lost = matches!(result, Ok(Outcome::Dropped));
        if result.is_err() {
            is_lost = session.ask(&query::PROTOCOL).is_err();
        }
        // After a failure the headset may still wait for an answer, which a new connection ends.
        if is_lost || result.is_err() || step.can_drop() {
            connection = None;
        }
        if is_lost && step.can_drop() {
            let checked = patience.retry(|| {
                let (mut session, functions) = connect()?;
                step.check(&mut session, &functions)
            });
            is_lost = checked.is_err();
            result = checked.map(|()| Outcome::Done).map_err(|error| {
                // The old value, still there when the time was up, is an answer too.
                let kind = match failure::kind(&error) {
                    Kind::NotKept => Kind::NotKept,
                    _ => Kind::Unsure,
                };
                error.context(Failure::new(kind, "it may or may not have changed"))
            });
        }
        match result {
            Ok(_) => restored.done.push(change),
            Err(error) => restored.failed.push((change, error)),
        }
        if is_lost {
            break;
        }
    }
    restored.left = changes.collect();
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_until_it_works_or_the_time_is_up() {
        let patience = |seconds| Patience {
            limit: Duration::from_secs(seconds),
            pause: Duration::from_millis(1),
        };
        let mut tries = 0;
        let mut third = || {
            tries += 1;
            if tries < 3 {
                bail!("gone");
            }
            Ok(tries)
        };
        assert_eq!(patience(60).retry(&mut third).unwrap(), 3);
        let error = patience(0).retry(|| -> Result<()> { bail!("gone") });
        assert_eq!(error.unwrap_err().to_string(), "gone");
    }
}
