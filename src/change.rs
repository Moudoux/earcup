//! Every message earcup can send that changes a setting. A [`Change`] can only be made in this
//! file, from a typed value, and making one whose table, command and subject aren't on the list
//! doesn't compile. The subject counts too: `f8 0c` is Speak-to-Chat, `f8 09` a factory reset.

use std::fmt::{self, Display};
use std::str::FromStr;

use anyhow::{Context, Result, bail};

use crate::failure::{Failure, Kind};
use crate::query::{
    AUTO_POWER_OFF, AUTO_POWER_OFF_OPTIONS, CONNECTION_PRIORITY, DSEE, EQ, EQ_BANDS, EQ_CAPABILITY,
    GENERAL, Item, NOISE_BUTTON, NOISE_CONTROL, PAUSE_WHEN_REMOVED, SPEAK_TO_CHAT,
    SPEAK_TO_CHAT_CONFIG, Table, VOICE_ASSISTANT, VOICE_GUIDANCE,
};
use crate::readout::{Functions, to_hex};
use crate::session::{Alert, Link, Session};
use crate::settings::{
    self, EqBand, EqLayout, Equalizer, NoiseButton, NoiseControl, NoiseMode, PowerOff, Preset,
    Priority, Sensitivity, Timeout,
};

/// The list, as table, command and subject. `docs/PLAN.md` has the ones agreed for later.
const fn is_allowed(table: Table, command: u8, subject: u8) -> bool {
    match table {
        Table::One => matches!(
            (command, subject),
            (0x28, 0x05) // auto power off
                | (0x58, 0x00) // equaliser
                | (0x68, 0x17) // noise control
                | (0x68, 0x30) // noise button
                | (0x94, 0x00) // asking before some changes
                | (0x98, 0x00) // yes, for the touch panel and multipoint only
                | (0xd8, 0xd1..=0xd4) // general settings, for the touch panel and multipoint only
                | (0xe8, 0x00) // connection priority
                | (0xe8, 0x01) // DSEE
                | (0xf8, 0x01) // pause when removed
                | (0xf8, 0x04) // voice assistant, the phone's own only
                | (0xf8, 0x0c) // Speak-to-Chat
                | (0xfc, 0x0c) // its options
        ),
        Table::Two => matches!((command, subject), (0x48, 0x01)), // voice guidance
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    table: Table,
    bytes: Vec<u8>,
    /// The question that whoever asks for this change has agreed to. Most have none.
    agreed: Option<Alert>,
}

impl Change {
    /// A message in table 1, where most settings are.
    fn new<const COMMAND: u8, const SUBJECT: u8>(values: &[u8]) -> Self {
        const {
            assert!(
                is_allowed(Table::One, COMMAND, SUBJECT),
                "not on the list of changes earcup makes"
            );
        }
        Self {
            table: Table::One,
            bytes: [&[COMMAND, SUBJECT], values].concat(),
            agreed: None,
        }
    }

    /// A message in table 2.
    fn in_table_two<const COMMAND: u8, const SUBJECT: u8>(values: &[u8]) -> Self {
        const {
            assert!(
                is_allowed(Table::Two, COMMAND, SUBJECT),
                "not on the list of changes earcup makes"
            );
        }
        Self {
            table: Table::Two,
            bytes: [&[COMMAND, SUBJECT], values].concat(),
            agreed: None,
        }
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

    /// Chooses a preset, with 0 levels. Never add levels for a fixed preset: a WF-LC900 then
    /// goes to Manual instead (`docs/PLAN.md`).
    fn preset(wanted: Preset) -> Self {
        Self::new::<0x58, 0x00>(&[wanted.0, 0])
    }

    /// Sets all levels of the active preset. `None` unless it is Manual or Custom.
    fn levels(preset: Preset, steps: &[u8]) -> Option<Self> {
        let count = u8::try_from(steps.len()).ok().filter(|count| *count > 0)?;
        let values = [&[preset.0, count], steps].concat();
        let made = Self::new::<0x58, 0x00>(&values);
        preset.takes_levels().then_some(made)
    }

    fn dsee(on: bool) -> Self {
        Self::new::<0xe8, 0x01>(&[u8::from(on)])
    }

    fn connection_priority(wanted: Priority) -> Self {
        Self::new::<0xe8, 0x00>(&[wanted as u8])
    }

    /// 0 is on. The last value is a preview mode, off in both sources.
    fn speak_to_chat(on: bool) -> Self {
        Self::new::<0xf8, 0x0c>(&[u8::from(!on), 1])
    }

    /// 0 is on.
    fn pause_when_removed(on: bool) -> Self {
        Self::new::<0xf8, 0x01>(&[u8::from(!on)])
    }

    /// The last value is the time picked last. Both sources send 0 with these two.
    fn auto_power_off(wanted: PowerOff) -> Self {
        Self::new::<0x28, 0x05>(&[wanted as u8, 0])
    }

    /// Makes the phone's own voice assistant the one that the headphones start.
    fn phone_assistant() -> Self {
        Self::new::<0xf8, 0x04>(&[0x30])
    }

    /// 0 is on. The language isn't sent, though the reply has it: neither source sends it.
    fn voice_guidance(on: bool) -> Self {
        Self::in_table_two::<0x48, 0x01>(&[u8::from(!on)])
    }

    /// Tells the headset that it can ask before it makes a change. 0 is on. Not a setting, but
    /// without it the WH-1000XM5 refuses to switch the touch panel off.
    fn alerts() -> Self {
        Self::new::<0x94, 0x00>(&[0])
    }

    /// Yes to a question that belongs to this change: whoever asked for the change agreed to it.
    /// `None` for all others.
    pub(crate) fn answer_to(&self, alert: Alert) -> Option<Self> {
        let agreed = self.agreed.filter(|agreed| *agreed == alert)?;
        Some(Self::new::<0x98, 0x00>(&[agreed.message, 1]))
    }

    /// Switches the touch panel, which is the general setting with this number. Agrees to the
    /// question that the headset asks about it.
    fn touch_panel(subject: u8, on: bool) -> Option<Self> {
        let agreed = Some(if on {
            Alert::TOUCH_PANEL_ON
        } else {
            Alert::TOUCH_PANEL_OFF
        });
        Self::general(subject, on).map(|change| Self { agreed, ..change })
    }

    /// Switches multipoint, which is the general setting with this number. Agrees that the headset
    /// drops its connections for it, but not that it disables LDAC, which is another question.
    fn multipoint(subject: u8, on: bool) -> Option<Self> {
        let agreed = Some(Alert::MULTIPOINT);
        Self::general(subject, on).map(|change| Self { agreed, ..change })
    }

    /// Switches a general setting. Which one a number is differs between models, so ask the
    /// headset for its name first. The type is 0, a switch, and then 0 is on. Agrees to no
    /// question.
    fn general(subject: u8, on: bool) -> Option<Self> {
        let values = [0, u8::from(!on)];
        Some(match subject {
            0xd1 => Self::new::<0xd8, 0xd1>(&values),
            0xd2 => Self::new::<0xd8, 0xd2>(&values),
            0xd3 => Self::new::<0xd8, 0xd3>(&values),
            0xd4 => Self::new::<0xd8, 0xd4>(&values),
            _ => return None,
        })
    }

    fn chat_options(wanted: ChatOptions) -> Self {
        Self::new::<0xfc, 0x0c>(&[wanted.sensitivity as u8, wanted.timeout as u8])
    }

    pub const fn table(&self) -> Table {
        self.table
    }

    pub fn payload(&self) -> &[u8] {
        &self.bytes
    }

    /// Whether the headset announces this very change: the command plus one, the same values.
    pub fn is_announced_by(&self, kind: u8, message: &[u8]) -> bool {
        let is_same = match self.bytes[..] {
            // Asked for with 0 levels, announced with the levels it has.
            [0x58, 0x00, preset, 0] => message.starts_with(&[0x59, 0x00, preset]),
            // The WH-1000XM5 leaves the language out; mos9527 also describes one with it.
            [0x48, 0x01, value] => message.starts_with(&[0x49, 0x01, value]),
            _ => message.first() == Some(&(self.bytes[0] + 1)) && message[1..] == self.bytes[1..],
        };
        kind == self.table() as u8 && is_same
    }
}

/// 1 to 20, the range of both `SonyHeadphonesClient` and Gadgetbridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AmbientLevel(u8);

impl AmbientLevel {
    pub(crate) const LOWEST: u8 = 1;
    pub(crate) const HIGHEST: u8 = 20;

    pub(crate) fn contains(level: u8) -> bool {
        (Self::LOWEST..=Self::HIGHEST).contains(&level)
    }
}

impl FromStr for AmbientLevel {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text.parse() {
            Ok(level @ Self::LOWEST..=Self::HIGHEST) => Ok(Self(level)),
            _ => Err("the level is a number from 1 to 20"),
        }
    }
}

/// A level for one band of the equaliser, written as `400=3` or `clear-bass=-2`. Which bands
/// and levels there are is up to the headset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BandLevel {
    pub band: EqBand,
    pub level: i16,
}

impl FromStr for BandLevel {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (band, level) = text
            .split_once('=')
            .ok_or("write a band and its level, such as 400=3 or clear-bass=-2")?;
        let band = if band.eq_ignore_ascii_case("clear-bass") {
            EqBand::ClearBass
        } else {
            let hz = band
                .parse()
                .map_err(|_| "the band is clear-bass or its frequency in Hz")?;
            EqBand::Hz(hz)
        };
        let level = level.parse().map_err(|_| "the level is a whole number")?;
        Ok(Self { band, level })
    }
}

/// One part of the noise control settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoiseSetting {
    Mode(NoiseMode),
    FocusOnVoice(bool),
    AmbientLevel(AmbientLevel),
}

/// A setting that is on or off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OnOff(pub(crate) bool);

impl Display for OnOff {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(if self.0 { "on" } else { "off" })
    }
}

/// The options of Speak-to-Chat. The headset takes them only together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChatOptions {
    pub sensitivity: Sensitivity,
    pub timeout: Timeout,
}

impl Display for ChatOptions {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Self {
            sensitivity,
            timeout,
        } = self;
        write!(f, "sensitivity {sensitivity}, timeout {timeout}")
    }
}

/// One of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatOption {
    Sensitivity(Sensitivity),
    Timeout(Timeout),
}

/// Voice guidance, with the number of its language, which a change has to leave alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VoiceGuidance {
    pub(crate) on: bool,
    pub(crate) language: u8,
}

impl Display for VoiceGuidance {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} (language {:02x})", OnOff(self.on), self.language)
    }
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
    let before = current(session, functions, &NOISE_CONTROL, decode_noise_control)?;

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
    make(
        session,
        &NOISE_CONTROL,
        decode_noise_control,
        &change,
        before,
        wanted,
    )
}

/// Puts all noise control settings back. The level and focus on voice can only be set in ambient
/// sound mode, so this goes through that mode if they differ.
pub(crate) fn restore_noise_control<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
    wanted: &NoiseControl,
) -> Result<()> {
    let now = current(session, functions, &NOISE_CONTROL, decode_noise_control)?;
    let mut set = |setting| set_noise_control(session, functions, setting);
    let same =
        now.ambient_level == wanted.ambient_level && now.focus_on_voice == wanted.focus_on_voice;
    let values = if same {
        Ok(())
    } else {
        (|| {
            let level = wanted.ambient_level;
            if !(1..=20).contains(&level) {
                bail!("the backup has {level} as the ambient level, not 1 to 20");
            }
            set(NoiseSetting::Mode(NoiseMode::Ambient))?;
            set(NoiseSetting::AmbientLevel(AmbientLevel(level)))?;
            set(NoiseSetting::FocusOnVoice(wanted.focus_on_voice))?;
            Ok(())
        })()
    };
    // Also if that failed, so that the headphones don't stay in ambient sound mode.
    let mode = set(NoiseSetting::Mode(wanted.mode));
    values.and(mode.map(|_| ()))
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

/// Chooses one of the headset's equaliser presets by name, and reads it back.
///
/// Only the preset is compared: the headset tells the levels of a preset only once it's active.
pub fn set_preset<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
    name: &str,
) -> Result<Changed<Preset>> {
    let before = current(session, functions, &EQ, decode_preset)?;

    let presets = current(
        session,
        functions,
        eq_capability(functions)?,
        settings::presets,
    )?;
    let wanted = presets.iter().find(|preset| preset.is_called(name));
    let wanted = *wanted.with_context(|| {
        let names: Vec<_> = presets.iter().filter_map(|preset| preset.name()).collect();
        let names = names.join(", ");
        format!("nothing changed: the headset has no preset \"{name}\". It has {names}")
    })?;
    if wanted == before {
        let after = before;
        return Ok(Changed { before, after });
    }
    let change = Change::preset(wanted);
    make(session, &EQ, decode_preset, &change, before, wanted)
}

/// Changes levels of the active equaliser preset, leaves the others alone, and reads them back.
///
/// Only of Manual and Custom. The headset takes the levels only all together.
pub fn set_levels<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
    levels: &[BandLevel],
) -> Result<Changed<Equalizer>> {
    let whole = |reply: &[u8]| Some(reply.to_vec());
    let capability = current(session, functions, eq_capability(functions)?, whole)?;
    let bands = current(session, functions, &EQ_BANDS, whole)?;
    let layout = EqLayout::new(&capability, &bands).with_context(|| {
        let (capability, bands) = (to_hex(&capability), to_hex(&bands));
        format!("nothing changed: earcup can't work with the eq replies {capability} and {bands}")
    })?;
    let decode = |reply: &[u8]| layout.decode(reply);
    let before = current(session, functions, &EQ, decode)?;
    if !before.preset.takes_levels() {
        bail!(
            "nothing changed: the levels of {} are fixed. `earcup set equaliser manual` switches \
             to a preset with levels of your own",
            before.preset
        );
    }

    let mut wanted = before.clone();
    let highest = layout.highest();
    for (i, BandLevel { band, level }) in levels.iter().enumerate() {
        if levels[..i].iter().any(|earlier| earlier.band == *band) {
            bail!("nothing changed: {band} is given twice");
        }
        let current = wanted.level_mut(*band).with_context(|| {
            let names: Vec<_> = layout.bands.iter().map(EqBand::to_string).collect();
            let names = names.join(", ");
            format!("nothing changed: the headset has no band {band}. It has {names}")
        })?;
        if !(-highest..=highest).contains(level) {
            bail!("nothing changed: the level of {band} is from -{highest} to {highest}");
        }
        *current = *level;
    }
    if wanted == before {
        let after = wanted;
        return Ok(Changed { before, after });
    }
    let steps = layout.encode(&wanted);
    let change = steps.and_then(|steps| Change::levels(wanted.preset, &steps));
    let change = change.context("nothing changed: earcup can't write these levels")?;
    make(session, &EQ, decode, &change, before, wanted)
}

/// Switches DSEE on or off, and reads it back.
pub fn set_dsee<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
    on: bool,
) -> Result<Changed<bool>> {
    let change = Change::dsee(on);
    switch(session, functions, &DSEE, decode_dsee, &change, on)
}

/// Puts the sound quality or a stable connection first, and reads it back.
///
/// If the headset asks a question about it, that is an error: it gets no answer.
pub fn set_connection_priority<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
    priority: Priority,
) -> Result<Changed<&'static str>> {
    let item = &CONNECTION_PRIORITY;
    let before = current(session, functions, item, decode_priority)?;
    let change = Change::connection_priority(priority);
    let wanted = settings::connection_priority(priority as u8).context("no such priority")?;
    if wanted == before {
        let after = before;
        return Ok(Changed { before, after });
    }
    make(session, item, decode_priority, &change, before, wanted)
}

/// Reads whether this comes first.
pub(crate) fn has_priority<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
    priority: Priority,
) -> Result<bool> {
    let now = current(session, functions, &CONNECTION_PRIORITY, decode_priority)?;
    Ok(settings::connection_priority(priority as u8) == Some(now))
}

/// Switches Speak-to-Chat on or off, and reads it back.
pub fn set_speak_to_chat<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
    on: bool,
) -> Result<Changed<bool>> {
    let change = Change::speak_to_chat(on);
    switch(
        session,
        functions,
        &SPEAK_TO_CHAT,
        decode_speak_to_chat,
        &change,
        on,
    )
}

/// Changes one option of Speak-to-Chat, leaves the other alone, and reads them back.
pub fn set_chat_option<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
    option: ChatOption,
) -> Result<Changed<ChatOptions>> {
    let item = &SPEAK_TO_CHAT_CONFIG;
    let before = current(session, functions, item, decode_chat_options)?;
    let mut wanted = before;
    match option {
        ChatOption::Sensitivity(sensitivity) => wanted.sensitivity = sensitivity,
        ChatOption::Timeout(timeout) => wanted.timeout = timeout,
    }
    if wanted == before {
        let after = before;
        return Ok(Changed { before, after });
    }
    let change = Change::chat_options(wanted);
    make(session, item, decode_chat_options, &change, before, wanted)
}

/// Switches pausing when the headphones are taken off on or off, and reads it back.
pub fn set_pause_when_removed<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
    on: bool,
) -> Result<Changed<bool>> {
    let change = Change::pause_when_removed(on);
    switch(
        session,
        functions,
        &PAUSE_WHEN_REMOVED,
        decode_pause,
        &change,
        on,
    )
}

/// Chooses when the headphones switch themselves off, and reads it back.
///
/// Only what the headset lists: a `LinkBuds S` turns the others into "when taken off".
pub fn set_auto_power_off<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
    when: PowerOff,
) -> Result<Changed<&'static str>> {
    let item = &AUTO_POWER_OFF;
    let before = current(session, functions, item, decode_power_off)?;
    let wanted = settings::auto_power_off(when as u8).context("no such option")?;
    if wanted == before {
        let after = before;
        return Ok(Changed { before, after });
    }
    let options = &AUTO_POWER_OFF_OPTIONS;
    let options = current(session, functions, options, decode_power_off_options)?;
    if !options.contains(&(when as u8)) {
        let names = options.iter().map(|option| {
            let name = settings::auto_power_off(*option);
            name.map_or_else(|| format!("{option:02x}"), str::to_owned)
        });
        let names = names.collect::<Vec<_>>().join(", ");
        bail!("nothing changed: the headset can't switch itself off \"{wanted}\". It has {names}");
    }
    let change = Change::auto_power_off(when);
    make(session, item, decode_power_off, &change, before, wanted)
}

/// Which options for [`set_auto_power_off`] the headset lists, by number. `None` if it has none or
/// they can't be read.
pub(crate) fn power_off_options<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
) -> Result<Option<Vec<u8>>> {
    let item = &AUTO_POWER_OFF_OPTIONS;
    if !item.applies(functions.of(item.query.table())) {
        return Ok(None);
    }
    let reply = session.ask(&item.query)?;
    Ok(reply.as_deref().and_then(decode_power_off_options))
}

/// The function of a headset that can ask before it makes a change.
const ALERTS: u8 = 0x90;

/// Switches the touch panel on or off, and reads it back.
///
/// It is found by the name the headset gives it: on the WH-1000XM5 the next number is multipoint.
///
/// Also returns the voice assistant before and after, if the headset has one: switching the panel
/// off sets it to none, and switching it on doesn't bring it back.
pub fn set_touch_panel<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
    on: bool,
) -> Result<(Changed<bool>, Changed<Option<&'static str>>)> {
    let (subject, item) = find_general(session, functions, settings::TOUCH_PANEL)?
        .context("nothing changed: the headset has no setting for a touch panel")?;
    let change = Change::touch_panel(subject, on).context("not a general setting")?;
    let before = assistant(session, functions);
    let changed = switch_general(session, functions, item, &change, on).context("touch panel")?;
    let after = assistant(session, functions);
    Ok((changed, Changed { before, after }))
}

/// The connection was lost after a yes to the headset's question.
#[derive(Debug)]
pub(crate) struct Dropped;

impl Display for Dropped {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(
            "the connection was lost after a yes to the headset's question, so the setting may or \
             may not have changed; `earcup` shows it",
        )
    }
}

/// How far switching multipoint got.
#[derive(Debug, PartialEq, Eq)]
pub enum Multipoint {
    /// It was read back.
    Changed(Changed<bool>),
    /// The headset dropped the connection, as it said it would. Whether it made the change has to
    /// be read over a new one, with [`multipoint`].
    Dropped,
}

/// Switches multipoint, a connection to two devices at once, on or off, and reads it back if the
/// connection is still there.
///
/// It is found by its name, like the touch panel. The WH-1000XM5 asks first whether it may drop
/// all its connections, which gets a yes. Any other question gets no answer and is an error.
pub fn set_multipoint<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
    on: bool,
) -> Result<Multipoint> {
    let (subject, item) = find_general(session, functions, settings::MULTIPOINT)?
        .context("nothing changed: the headset has no setting for multipoint")?;
    let change = Change::multipoint(subject, on).context("not a general setting")?;
    match switch_general(session, functions, item, &change, on) {
        Ok(changed) => Ok(Multipoint::Changed(changed)),
        Err(error) if error.is::<Dropped>() => Ok(Multipoint::Dropped),
        Err(error) => Err(error.context("multipoint")),
    }
}

/// Reads whether multipoint is on.
pub fn multipoint<L: Link>(session: &mut Session<L>, functions: &Functions) -> Result<bool> {
    let (subject, item) = find_general(session, functions, settings::MULTIPOINT)?
        .context("the headset has no setting for multipoint")?;
    let decode = |reply: &[u8]| decode_general(subject, reply);
    Ok(current(session, functions, item, decode)?.0)
}

/// Finds a general setting by the name the headset gives it. Returns its number, and the
/// question for its value.
fn find_general<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
    wanted: &str,
) -> Result<Option<(u8, &'static Item)>> {
    let whole = |reply: &[u8]| Some(reply.to_vec());
    for (name, value) in &GENERAL {
        if name.applies(functions.of(Table::One)) {
            let info = current(session, functions, name, whole)?;
            if settings::general_name(&info) == Some(wanted.as_bytes()) {
                return Ok(Some((value.query.payload()[1], value)));
            }
        }
    }
    Ok(None)
}

/// Makes a change that switches a general setting, unless it already is that way.
fn switch_general<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
    item: &Item,
    change: &Change,
    on: bool,
) -> Result<Changed<bool>> {
    let subject = item.query.payload()[1];
    let decode = |reply: &[u8]| decode_general(subject, reply);
    let before = current(session, functions, item, decode)?;
    let wanted = OnOff(on);
    let changed = if wanted == before {
        let after = before;
        Changed { before, after }
    } else {
        allow_questions(session, functions)?;
        make(session, item, decode, change, before, wanted)?
    };
    Ok(changed.map(|state| state.0))
}

/// The voice assistant, or `None` if the headset has none to choose or it isn't known.
fn assistant<L: Link>(session: &mut Session<L>, functions: &Functions) -> Option<&'static str> {
    current(session, functions, &VOICE_ASSISTANT, decode_assistant).ok()
}

/// Makes the phone's own voice assistant the one that the headphones start, and reads it back.
///
/// Switching the touch panel off sets it to none, and switching that on doesn't bring it back.
pub fn set_phone_assistant<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
) -> Result<Changed<&'static str>> {
    let item = &VOICE_ASSISTANT;
    let before = current(session, functions, item, decode_assistant)?;
    let change = Change::phone_assistant();
    let wanted = settings::voice_assistant(change.payload()[2]).context("no such assistant")?;
    if wanted == before {
        let after = before;
        return Ok(Changed { before, after });
    }
    allow_questions(session, functions)?;
    make(session, item, decode_assistant, &change, before, wanted)
}

/// Switches the spoken messages on or off, and reads it back. The language has to stay the same.
pub fn set_voice_guidance<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
    on: bool,
) -> Result<Changed<bool>> {
    let item = &VOICE_GUIDANCE;
    let before = current(session, functions, item, decode_guidance)?;
    let wanted = VoiceGuidance { on, ..before };
    let changed = if wanted == before {
        let after = before;
        Changed { before, after }
    } else {
        let change = Change::voice_guidance(on);
        make(session, item, decode_guidance, &change, before, wanted)?
    };
    Ok(changed.map(|guidance| guidance.on))
}

/// Tells the headset that it can ask before it makes a change, if it knows how to.
fn allow_questions<L: Link>(session: &mut Session<L>, functions: &Functions) -> Result<()> {
    if functions.of(Table::One).contains(&ALERTS) {
        let sent = session.change(&Change::alerts());
        sent.context("nothing changed")?;
    }
    Ok(())
}

/// Makes a change that switches something on or off, unless it already is.
fn switch<L: Link>(
    session: &mut Session<L>,
    functions: &Functions,
    item: &Item,
    decode: impl Fn(&[u8]) -> Option<OnOff>,
    change: &Change,
    on: bool,
) -> Result<Changed<bool>> {
    let before = current(session, functions, item, &decode)?;
    let wanted = OnOff(on);
    let changed = if wanted == before {
        let after = before;
        Changed { before, after }
    } else {
        make(session, item, decode, change, before, wanted)?
    };
    Ok(changed.map(|state| state.0))
}

fn eq_capability(functions: &Functions) -> Result<&'static Item> {
    let one = functions.of(Table::One);
    let mut variants = EQ_CAPABILITY.iter();
    let found = variants.find(|item| item.applies(one));
    found.context("earcup can't change the eq of this headset yet")
}

/// Reads a setting before a change. Fails if earcup doesn't know all of the reply.
fn current<L: Link, T>(
    session: &mut Session<L>,
    functions: &Functions,
    item: &Item,
    decode: impl Fn(&[u8]) -> Option<T>,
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
    decode: impl Fn(&[u8]) -> Option<T>,
    change: &Change,
    before: T,
    wanted: T,
) -> Result<Changed<T>> {
    let name = item.key.replace('_', " ");
    let unsure = || {
        let message = format!("the {name} may or may not have changed; `earcup` shows it");
        Failure::new(Kind::Unsure, message)
    };
    let changed = session.change(change);
    let read = changed.and_then(|alert| Ok((alert, session.ask(&item.query)?)));
    let (alert, reply) = read.map_err(|error| {
        if session.said_yes() {
            error.context(Dropped)
        } else {
            error.context(unsure())
        }
    })?;
    let after = reply.as_deref().and_then(&decode).with_context(unsure)?;
    if after != wanted {
        if let Some(Alert { message, kind }) = alert {
            let message = format!(
                "the headset asks for a confirmation first (alert {message:02x}, type {kind:02x}), \
                 which earcup doesn't give: asked for {wanted}, but it has {after}"
            );
            bail!(Failure::new(Kind::Question, message));
        }
        let message =
            format!("the headset didn't keep the change: asked for {wanted}, but it has {after}");
        bail!(Failure::new(Kind::NotKept, message));
    }
    Ok(Changed { before, after })
}

/// The reply to [`NOISE_CONTROL`], if it is exactly what earcup knows.
pub(crate) fn decode_noise_control(reply: &[u8]) -> Option<NoiseControl> {
    let known = reply.starts_with(&[0x67, 0x17]) && reply.len() == 7;
    settings::noise_control(reply).filter(|_| known)
}

/// The reply to [`NOISE_BUTTON`], likewise.
pub(crate) fn decode_button(reply: &[u8]) -> Option<NoiseButton> {
    match *reply {
        [0x67, 0x30, value] => settings::noise_button(value),
        _ => None,
    }
}

/// The preset in the reply to [`EQ`], likewise.
pub(crate) fn decode_preset(reply: &[u8]) -> Option<Preset> {
    match *reply {
        [0x57, 0x00, id, count, ref levels @ ..] if levels.len() == usize::from(count) => {
            Some(Preset(id)).filter(|preset| preset.name().is_some())
        }
        _ => None,
    }
}

/// The reply to [`DSEE`], likewise. 1 is on, unlike in most replies.
pub(crate) fn decode_dsee(reply: &[u8]) -> Option<OnOff> {
    match *reply {
        [0xe7, 0x01, value] => settings::on_is_one(value).map(OnOff),
        _ => None,
    }
}

/// The reply to [`CONNECTION_PRIORITY`], likewise.
pub(crate) fn decode_priority(reply: &[u8]) -> Option<&'static str> {
    match *reply {
        [0xe7, 0x00, value] => settings::connection_priority(value),
        _ => None,
    }
}

/// The reply to [`SPEAK_TO_CHAT`], likewise. The last value is the preview mode.
pub(crate) fn decode_speak_to_chat(reply: &[u8]) -> Option<OnOff> {
    match *reply {
        [0xf7, 0x0c, value, 0..=1] => settings::on_is_zero(value).map(OnOff),
        _ => None,
    }
}

/// The reply to [`PAUSE_WHEN_REMOVED`], likewise.
pub(crate) fn decode_pause(reply: &[u8]) -> Option<OnOff> {
    match *reply {
        [0xf7, 0x01, value] => settings::on_is_zero(value).map(OnOff),
        _ => None,
    }
}

/// The reply to [`AUTO_POWER_OFF`], likewise. Another time picked last than 0 hasn't been seen,
/// and a change would lose it.
pub(crate) fn decode_power_off(reply: &[u8]) -> Option<&'static str> {
    match *reply {
        [0x27, 0x05, value, 0] => settings::auto_power_off(value),
        _ => None,
    }
}

/// The reply to [`AUTO_POWER_OFF_OPTIONS`]: how many, and their numbers.
fn decode_power_off_options(reply: &[u8]) -> Option<Vec<u8>> {
    match *reply {
        [0x21, 0x05, count, ref options @ ..] if options.len() == usize::from(count) => {
            Some(options.to_vec())
        }
        _ => None,
    }
}

/// The reply to [`VOICE_ASSISTANT`], likewise.
pub(crate) fn decode_assistant(reply: &[u8]) -> Option<&'static str> {
    match *reply {
        [0xf7, 0x04, value] => settings::voice_assistant(value),
        _ => None,
    }
}

/// The reply to [`VOICE_GUIDANCE`], likewise.
pub(crate) fn decode_guidance(reply: &[u8]) -> Option<VoiceGuidance> {
    match *reply {
        [0x47, 0x01, value, language] => Some(VoiceGuidance {
            on: settings::on_is_zero(value)?,
            language,
        }),
        _ => None,
    }
}

/// The reply about a general setting that is a switch, likewise.
fn decode_general(subject: u8, reply: &[u8]) -> Option<OnOff> {
    match *reply {
        [0xd7, about, 0, value] if about == subject => settings::on_is_zero(value).map(OnOff),
        _ => None,
    }
}

/// The reply to [`SPEAK_TO_CHAT_CONFIG`], likewise.
pub(crate) fn decode_chat_options(reply: &[u8]) -> Option<ChatOptions> {
    match *reply {
        [0xfb, 0x0c, sensitivity, timeout] => Some(ChatOptions {
            sensitivity: settings::sensitivity(sensitivity)?,
            timeout: settings::timeout(timeout)?,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_list_is_allowed() {
        let everything = (0..=255).flat_map(|command| (0..=255).map(move |s| (command, s)));
        for (command, subject) in everything {
            let listed = [
                (0x28, 0x05),
                (0x58, 0x00),
                (0x68, 0x17),
                (0x68, 0x30),
                (0x94, 0x00),
                (0x98, 0x00),
                (0xd8, 0xd1),
                (0xd8, 0xd2),
                (0xd8, 0xd3),
                (0xd8, 0xd4),
                (0xe8, 0x00),
                (0xe8, 0x01),
                (0xf8, 0x01),
                (0xf8, 0x04),
                (0xf8, 0x0c),
                (0xfc, 0x0c),
            ];
            let one = listed.contains(&(command, subject));
            let two = (command, subject) == (0x48, 0x01);
            for (table, listed) in [(Table::One, one), (Table::Two, two)] {
                assert_eq!(
                    is_allowed(table, command, subject),
                    listed,
                    "{table:?} {command:#x} {subject:#x}"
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
    fn dsee_messages_read_back_the_same() {
        for (on, value) in [(false, 0), (true, 1)] {
            let change = Change::dsee(on);
            assert_eq!(change.payload(), [0xe8, 0x01, value]);
            assert_eq!(decode_dsee(&[0xe7, 0x01, value]), Some(OnOff(on)));
            assert!(change.is_announced_by(0x0c, &[0xe9, 0x01, value]));
            assert!(!change.is_announced_by(0x0c, &[0xe9, 0x01, 1 - value]));
            // Whether it can be used right now, and the connection priority.
            assert!(!change.is_announced_by(0x0c, &[0xe5, 0x01, value]));
            assert!(!change.is_announced_by(0x0c, &[0xe9, 0x00, value]));
        }
        for unknown in [
            &[0xe7, 0x01, 2][..],
            &[0xe7, 0x01],
            &[0xe7, 0x01, 1, 0],
            &[0xe7, 0x00, 1],
        ] {
            assert_eq!(decode_dsee(unknown), None, "{unknown:02x?}");
        }
    }

    #[test]
    fn connection_priority_messages_read_back_the_same() {
        for (priority, value, name) in [
            (Priority::SoundQuality, 0, "sound quality"),
            (Priority::StableConnection, 1, "stable connection"),
        ] {
            let change = Change::connection_priority(priority);
            assert_eq!(change.payload(), [0xe8, 0x00, value]);
            assert_eq!(decode_priority(&[0xe7, 0x00, value]), Some(name));
            assert!(change.is_announced_by(0x0c, &[0xe9, 0x00, value]));
            assert!(!change.is_announced_by(0x0c, &[0xe9, 0x00, 1 - value]));
            // DSEE.
            assert!(!change.is_announced_by(0x0c, &[0xe9, 0x01, value]));
        }
        for unknown in [
            &[0xe7, 0x00, 3][..],
            &[0xe7, 0x00],
            &[0xe7, 0x00, 1, 0],
            &[0xe7, 0x01, 1],
        ] {
            assert_eq!(decode_priority(unknown), None, "{unknown:02x?}");
        }
    }

    #[test]
    fn speak_to_chat_messages_read_back_the_same() {
        for (on, value) in [(true, 0), (false, 1)] {
            let change = Change::speak_to_chat(on);
            assert_eq!(change.payload(), [0xf8, 0x0c, value, 1]);
            assert!(change.is_announced_by(0x0c, &[0xf9, 0x0c, value, 1]));
            for preview in [0, 1] {
                let reply = [0xf7, 0x0c, value, preview];
                assert_eq!(decode_speak_to_chat(&reply), Some(OnOff(on)));
            }
        }
        for unknown in [
            &[0xf7, 0x0c, 2, 1][..],
            &[0xf7, 0x0c, 1, 2],
            &[0xf7, 0x0c, 1],
            &[0xf7, 0x01, 1, 1],
        ] {
            assert_eq!(decode_speak_to_chat(unknown), None, "{unknown:02x?}");
        }
    }

    #[test]
    fn pause_messages_read_back_the_same() {
        for (on, value) in [(true, 0), (false, 1)] {
            let change = Change::pause_when_removed(on);
            assert_eq!(change.payload(), [0xf8, 0x01, value]);
            assert_eq!(decode_pause(&[0xf7, 0x01, value]), Some(OnOff(on)));
            assert!(change.is_announced_by(0x0c, &[0xf9, 0x01, value]));
            assert!(!change.is_announced_by(0x0c, &[0xf9, 0x0c, value, 1]));
        }
        for unknown in [
            &[0xf7, 0x01, 2][..],
            &[0xf7, 0x01],
            &[0xf7, 0x01, 1, 1],
            &[0xf7, 0x0c, 1],
        ] {
            assert_eq!(decode_pause(unknown), None, "{unknown:02x?}");
        }
    }

    #[test]
    fn general_messages_read_back_the_same() {
        for subject in 0..=255 {
            for (on, value) in [(true, 0), (false, 1)] {
                let Some(change) = Change::general(subject, on) else {
                    assert!(!(0xd1..=0xd4).contains(&subject));
                    continue;
                };
                assert_eq!(change.payload(), [0xd8, subject, 0, value]);
                for same in [Change::touch_panel, Change::multipoint] {
                    assert_eq!(same(subject, on).unwrap().payload(), change.payload());
                }
                let reply = [0xd7, subject, 0, value];
                assert_eq!(decode_general(subject, &reply), Some(OnOff(on)));
                assert!(change.is_announced_by(0x0c, &[0xd9, subject, 0, value]));
            }
        }
        for unknown in [
            &[0xd7, 0xd1, 0, 2][..],
            &[0xd7, 0xd1, 1, 0],
            &[0xd7, 0xd2, 0, 0],
            &[0xd7, 0xd1, 0],
            &[0xd7, 0xd1, 0, 0, 0],
        ] {
            assert_eq!(decode_general(0xd1, unknown), None, "{unknown:02x?}");
        }
    }

    #[test]
    fn only_the_agreed_questions_get_a_yes() {
        let panel = |on| Change::touch_panel(0xd1, on).unwrap();
        let multipoint = |on| Change::multipoint(0xd2, on).unwrap();
        // One that is neither, whichever number it has.
        let general = |subject, on| Change::general(subject, on).unwrap();
        for message in 0..=255 {
            for kind in 0..=3 {
                let alert = Alert { message, kind };
                for (change, expected) in [
                    (panel(false), Some(0x0a)),
                    (panel(true), Some(0x0c)),
                    (multipoint(false), Some(0x07)),
                    (multipoint(true), Some(0x07)),
                    (general(0xd1, false), None),
                    (general(0xd1, true), None),
                    (general(0xd2, false), None),
                    (general(0xd2, true), None),
                    (Change::dsee(false), None),
                    (Change::pause_when_removed(false), None),
                    (Change::preset(Preset(0xa0)), None),
                    (Change::alerts(), None),
                    (Change::phone_assistant(), None),
                    (Change::voice_guidance(false), None),
                    (Change::auto_power_off(PowerOff::Never), None),
                    (Change::connection_priority(Priority::SoundQuality), None),
                    (
                        Change::connection_priority(Priority::StableConnection),
                        None,
                    ),
                ] {
                    let answer = change.answer_to(alert);
                    if kind == 1 && expected == Some(message) {
                        assert_eq!(answer.unwrap().payload(), [0x98, 0x00, message, 1]);
                    } else {
                        assert_eq!(answer, None, "{change:02x?} {alert:02x?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_phone_assistant_message_reads_back_the_same() {
        let change = Change::phone_assistant();
        assert_eq!(change.payload(), [0xf8, 0x04, 0x30]);
        assert!(change.is_announced_by(0x0c, &[0xf9, 0x04, 0x30]));
        let read = |value| decode_assistant(&[0xf7, 0x04, value]);
        assert_eq!(read(0x30), Some("the phone's own"));
        assert_eq!(read(0xff), Some("none"));
        assert_eq!(read(0x77), None);
        assert_eq!(decode_assistant(&[0xf7, 0x04, 0x30, 0]), None);
    }

    #[test]
    fn auto_power_off_messages_read_back_the_same() {
        for (when, value, name) in [
            (PowerOff::WhenTakenOff, 0x10, "when taken off"),
            (PowerOff::Never, 0x11, "never"),
        ] {
            let change = Change::auto_power_off(when);
            assert_eq!(change.payload(), [0x28, 0x05, value, 0]);
            assert_eq!(decode_power_off(&[0x27, 0x05, value, 0]), Some(name));
            assert!(change.is_announced_by(0x0c, &[0x29, 0x05, value, 0]));
            assert!(!change.is_announced_by(0x0c, &[0x29, 0x05, value ^ 1, 0]));
        }
        for unknown in [
            &[0x27, 0x05, 0x12, 0][..],
            &[0x27, 0x05, 0x10, 1],
            &[0x27, 0x05, 0x10],
            &[0x27, 0x04, 0x10, 0],
        ] {
            assert_eq!(decode_power_off(unknown), None, "{unknown:02x?}");
        }
        let options = decode_power_off_options(&[0x21, 0x05, 2, 0x10, 0x11]);
        assert_eq!(options, Some(vec![0x10, 0x11]));
        for unknown in [
            &[0x21, 0x05, 3, 0x10, 0x11][..],
            &[0x21, 0x05],
            &[0x21, 0x04, 0],
        ] {
            assert_eq!(decode_power_off_options(unknown), None, "{unknown:02x?}");
        }
    }

    #[test]
    fn voice_guidance_messages_read_back_the_same() {
        for (on, value) in [(true, 0), (false, 1)] {
            let change = Change::voice_guidance(on);
            assert_eq!(change.payload(), [0x48, 0x01, value]);
            assert_eq!(change.table(), Table::Two);
            let language = 1;
            let expected = Some(VoiceGuidance { on, language });
            assert_eq!(decode_guidance(&[0x47, 0x01, value, language]), expected);
            for (kind, message, expected) in [
                (0x0e, &[0x49, 0x01, value][..], true),
                (0x0e, &[0x49, 0x01, value, language], true),
                (0x0e, &[0x49, 0x01, 1 - value, language], false),
                (0x0e, &[0x49, 0x20, value], false),
                (0x0e, &[0x47, 0x01, value, language], false),
                (0x0c, &[0x49, 0x01, value], false),
                (0x0e, &[], false),
            ] {
                let announced = change.is_announced_by(kind, message);
                assert_eq!(announced, expected, "{kind:02x} {message:02x?}");
            }
        }
        for unknown in [
            &[0x47, 0x01, 2, 1][..],
            &[0x47, 0x01, 0],
            &[0x47, 0x01, 0, 1, 0],
            &[0x47, 0x20, 0, 1],
        ] {
            assert_eq!(decode_guidance(unknown), None, "{unknown:02x?}");
        }
    }

    #[test]
    fn chat_options_messages_read_back_the_same() {
        for sensitivity in 0..=2 {
            for timeout in 0..=3 {
                let options = decode_chat_options(&[0xfb, 0x0c, sensitivity, timeout]).unwrap();
                let change = Change::chat_options(options);
                assert_eq!(change.payload(), [0xfc, 0x0c, sensitivity, timeout]);
            }
        }
        for unknown in [
            &[0xfb, 0x0c, 3, 0][..],
            &[0xfb, 0x0c, 0, 4],
            &[0xfb, 0x0c, 0],
            &[0xfb, 0x0c, 0, 0, 0],
        ] {
            assert_eq!(decode_chat_options(unknown), None, "{unknown:02x?}");
        }
    }

    #[test]
    fn a_preset_is_chosen_without_levels_and_announced_with_them() {
        let change = Change::preset(Preset(0x10));
        assert_eq!(change.payload(), [0x58, 0x00, 0x10, 0]);
        for (kind, message, expected) in [
            (0x0c, &[0x59, 0x00, 0x10, 2, 9, 9][..], true),
            (0x0c, &[0x59, 0x00, 0x10, 0], true),
            (0x0c, &[0x59, 0x00, 0xa0, 2, 9, 9], false),
            (0x0c, &[0x57, 0x00, 0x10, 2, 9, 9], false),
            (0x0e, &[0x59, 0x00, 0x10, 2, 9, 9], false),
            (0x0c, &[0x59, 0x00], false),
            (0x0c, &[], false),
        ] {
            let announced = change.is_announced_by(kind, message);
            assert_eq!(announced, expected, "{kind:02x} {message:02x?}");
        }
    }

    #[test]
    fn only_manual_and_custom_take_levels() {
        for id in 0..=255 {
            let made = Change::levels(Preset(id), &[9, 8]);
            let expected = (0xa0..=0xa5).contains(&id);
            assert_eq!(made.is_some(), expected, "{id:02x}");
        }
        let change = Change::levels(Preset(0xa0), &[9, 8]).unwrap();
        assert_eq!(change.payload(), [0x58, 0x00, 0xa0, 2, 9, 8]);
        assert!(change.is_announced_by(0x0c, &[0x59, 0x00, 0xa0, 2, 9, 8]));
        assert!(!change.is_announced_by(0x0c, &[0x59, 0x00, 0xa0, 2, 9, 9]));
        // With no levels it would choose the preset.
        assert_eq!(Change::levels(Preset(0xa0), &[]), None);
    }

    #[test]
    fn band_levels() {
        let is = |band, level| Ok(BandLevel { band, level });
        assert_eq!("400=3".parse(), is(EqBand::Hz(400), 3));
        assert_eq!("16000=+6".parse(), is(EqBand::Hz(16000), 6));
        assert_eq!("clear-bass=-10".parse(), is(EqBand::ClearBass, -10));
        for text in [
            "", "400", "400=", "=3", "bass=3", "400=1.5", "400=x", "1=2=3",
        ] {
            assert!(text.parse::<BandLevel>().is_err(), "{text}");
        }
    }

    #[test]
    fn unknown_presets_and_cut_off_levels_are_refused() {
        assert_eq!(decode_preset(&[0x57, 0, 0xa0, 2, 9, 9]), Some(Preset(0xa0)));
        for unknown in [
            &[0x57, 0, 0xff, 2, 9, 9][..],
            &[0x57, 0, 0xa0, 2, 9],
            &[0x57, 0, 0xa0, 2, 9, 9, 9],
            &[0x57, 1, 0xa0, 2, 9, 9],
            &[0x57, 0, 0xa0],
            &[],
        ] {
            assert_eq!(decode_preset(unknown), None, "{unknown:02x?}");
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
            assert_eq!(decode_noise_control(unknown), None, "{unknown:02x?}");
        }
    }
}
