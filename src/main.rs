use std::io::{self, ErrorKind, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;
use serde_json::json;

use earcup::backup::{self, Backup};
use earcup::bluetooth::{Address, Rfcomm, connected_devices, service_channel};
use earcup::change::{
    self, AmbientLevel, BandLevel, Changed, ChatOption, Multipoint, NoiseSetting,
};
use earcup::functions;
use earcup::query::Table;
use earcup::readout;
use earcup::session::Session;
use earcup::settings::{
    Equalizer, NoiseButton, NoiseMode, PowerOff, Priority, Sensitivity, Settings, Timeout, rows,
    signed,
};

/// Read, back up and change the settings of Sony WH-1000XM headphones.
///
/// The headphones must be connected to this computer. Only `earcup set` changes anything.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// The headset's Bluetooth address, if several are connected
    #[arg(long, global = true, value_name = "ADDRESS")]
    device: Option<Address>,

    /// Print JSON
    #[arg(long, global = true)]
    json: bool,

    /// Print the messages to and from the headset on stderr
    #[arg(long, global = true)]
    trace: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Show the settings, the battery level and the codec (the default)
    Status,
    /// List the functions the headset says it has
    Features,
    /// Save the settings to a new file
    Backup {
        /// Default: a dated file in ~/.local/state/earcup/backups
        file: Option<PathBuf>,
    },
    /// Compare the settings with a backup; exits with 1 if they differ
    Diff {
        /// Default: the newest backup of this model
        file: Option<PathBuf>,
    },
    /// Change a setting, and read it back to check
    ///
    /// Makes a backup first if there is none of this model.
    #[command(subcommand)]
    Set(Setting),
}

#[derive(Subcommand)]
enum Setting {
    /// Noise cancelling, ambient sound or neither
    NoiseControl { mode: Mode },
    /// Let voices through more; only while in ambient sound mode
    FocusOnVoice { state: Switch },
    /// How much of the surroundings you hear; only while in ambient sound mode
    AmbientLevel {
        /// 1 to 20
        level: AmbientLevel,
    },
    /// Which modes the headset's button goes through: two of them, or all three
    NoiseButton {
        #[arg(num_args = 2..=3, required = true)]
        modes: Vec<Mode>,
    },
    /// Choose an equaliser preset
    #[command(alias = "equalizer")]
    Equaliser {
        /// Its name, such as `bright`, `bass-boost`, `manual` or `off`. A wrong one lists those
        /// the headset has
        preset: String,
    },
    /// Change levels of the equaliser; only while Manual or a Custom preset is active
    #[command(alias = "equalizer-levels")]
    EqualiserLevels {
        /// A band and its level, such as `400=3` or `clear-bass=-2`. The other bands stay as
        /// they are
        #[arg(required = true, value_name = "BAND=LEVEL")]
        levels: Vec<BandLevel>,
    },
    /// Sony's upscaling of compressed music
    Dsee { state: Switch },
    /// What comes first when the connection is poor. Changes the codec and interrupts the sound
    ConnectionPriority { priority: Priority },
    /// Pause the music and let sound in when you start talking
    SpeakToChat { state: Switch },
    /// How easily Speak-to-Chat takes a sound for your voice
    SpeakToChatSensitivity { sensitivity: Sensitivity },
    /// How long after you stop talking the music comes back
    SpeakToChatTimeout { timeout: Timeout },
    /// Pause the music when you take the headphones off
    PauseWhenRemoved { state: Switch },
    /// When the headphones switch themselves off
    AutoPowerOff { when: PowerOff },
    /// The touch controls on the ear cup
    TouchPanel { state: Switch },
    /// Stay connected to two devices at once. The headphones drop all their Bluetooth connections
    /// to change it
    Multipoint { state: Switch },
    /// Which voice assistant the headphones start
    VoiceAssistant { assistant: Assistant },
    /// The spoken messages
    VoiceGuidance { state: Switch },
}

#[derive(Clone, Copy, ValueEnum)]
enum Assistant {
    /// The phone's own
    Phone,
}

#[derive(Clone, Copy, ValueEnum)]
enum Mode {
    Cancelling,
    Ambient,
    Off,
}

impl From<Mode> for NoiseMode {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Cancelling => Self::Cancelling,
            Mode::Ambient => Self::Ambient,
            Mode::Off => Self::Off,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum Switch {
    On,
    Off,
}

fn main() -> ExitCode {
    let result = run(&Cli::parse()).and_then(|(text, code)| {
        match io::stdout().write_all(text.as_bytes()) {
            // `earcup | head` isn't an error.
            Err(e) if e.kind() != ErrorKind::BrokenPipe => Err(e.into()),
            _ => Ok(code),
        }
    });
    result.unwrap_or_else(|error| {
        eprintln!("earcup: {error:#}");
        ExitCode::from(2)
    })
}

fn run(cli: &Cli) -> Result<(String, ExitCode)> {
    let (device, channel) = find(cli.device)?;
    let mut session = Session::new(connect(device, channel)?).with_trace(cli.trace);
    let mut code = ExitCode::SUCCESS;
    let text = match cli.command.as_ref().unwrap_or(&Command::Status) {
        Command::Status => {
            let readout = readout::read(&mut session)?;
            if !readout.unanswered.is_empty() {
                let missing = readout.unanswered.join(", ");
                eprintln!("earcup: the headset didn't answer about {missing}");
            }
            if cli.json {
                pretty(&json!({
                    "model": readout.model,
                    "firmware": readout.firmware,
                    "settings": Settings::decode(&readout.replies),
                }))?
            } else {
                let title = format!("{} (firmware {})\n\n", readout.model, readout.firmware);
                title + &table(&rows(&readout.replies))
            }
        }
        Command::Features => {
            let functions = readout::identify(&mut session)?.functions;
            let named = |table: Table| {
                let ids = functions.of(table).iter();
                ids.map(move |id| (*id, functions::name(table, *id).unwrap_or("unknown")))
            };
            if cli.json {
                let list = |table| {
                    let entries = named(table).map(|(id, name)| json!({"id": id, "name": name}));
                    entries.collect::<Vec<_>>()
                };
                pretty(&json!({"table_1": list(Table::One), "table_2": list(Table::Two)}))?
            } else {
                let line = |n: u8| move |(id, name)| format!("{n}:{id:02x}  {name}\n");
                let one = named(Table::One).map(line(1));
                one.chain(named(Table::Two).map(line(2))).collect()
            }
        }
        Command::Backup { file } => {
            let (path, backup) = if let Some(file) = file {
                let backup = Backup::new(&readout::read(&mut session)?, SystemTime::now())?;
                backup.save(file)?;
                (file.clone(), backup)
            } else {
                backup::make(&mut session, &backup::directory()?)?
            };
            if cli.json {
                pretty(&json!({"file": path, "settings": backup.settings}))?
            } else {
                format!("Saved {} settings to {}\n", backup.model, path.display())
            }
        }
        Command::Diff { file } => {
            let readout = readout::read(&mut session)?;
            let (path, backup) = match file {
                Some(file) => (file.clone(), Backup::load(file)?),
                None => backup::latest(&backup::directory()?, &readout.model)?,
            };
            if backup.model != readout.model {
                bail!(
                    "{} is of a {}, not a {}",
                    path.display(),
                    backup.model,
                    readout.model
                );
            }
            let differences = backup::differences(&backup.replies, &readout.replies);
            if !differences.is_empty() {
                code = ExitCode::from(1);
            }
            if cli.json {
                let changes = differences.iter().map(|(setting, then, now)| {
                    json!({"setting": setting.trim(), "backup": then, "now": now})
                });
                pretty(&json!({"file": path, "differences": changes.collect::<Vec<_>>()}))?
            } else if differences.is_empty() {
                format!("Same as {}\n", path.display())
            } else {
                let lines = differences.into_iter();
                let lines: Vec<_> = lines
                    .map(|(label, then, now)| (label.trim().to_owned(), format!("{then} -> {now}")))
                    .collect();
                format!("Changed since {}\n\n{}", path.display(), table(&lines))
            }
        }
        Command::Set(setting) => {
            let headset = readout::identify(&mut session)?;
            let directory = backup::directory()?;
            if let Some(path) = backup::ensure(&mut session, &directory, &headset.model)? {
                eprintln!("earcup: saved a backup to {} first", path.display());
            }
            let functions = &headset.functions;
            let mut noise = |setting| change::set_noise_control(&mut session, functions, setting);
            let (key, label, changed) = match setting {
                Setting::NoiseControl { mode } => (
                    "noise_control.mode",
                    "Noise control",
                    values(noise(NoiseSetting::Mode((*mode).into()))?.map(|n| n.mode))?,
                ),
                Setting::FocusOnVoice { state } => {
                    let on = matches!(state, Switch::On);
                    (
                        "noise_control.focus_on_voice",
                        "Focus on voice",
                        values(noise(NoiseSetting::FocusOnVoice(on))?.map(|n| n.focus_on_voice))?,
                    )
                }
                Setting::AmbientLevel { level } => (
                    "noise_control.ambient_level",
                    "Ambient level",
                    values(noise(NoiseSetting::AmbientLevel(*level))?.map(|n| n.ambient_level))?,
                ),
                Setting::NoiseButton { modes } => {
                    let modes: Vec<_> = modes.iter().map(|mode| (*mode).into()).collect();
                    let button = NoiseButton::from_modes(&modes);
                    let button = button.context("nothing changed: a mode is given twice")?;
                    (
                        "noise_button",
                        "Noise button",
                        values(change::set_noise_button(&mut session, functions, button)?)?,
                    )
                }
                Setting::Equaliser { preset } => (
                    "equalizer.preset",
                    "Equaliser",
                    values(change::set_preset(&mut session, functions, preset)?)?,
                ),
                Setting::EqualiserLevels { levels } => {
                    let changed = change::set_levels(&mut session, functions, levels)?;
                    if !cli.json {
                        return Ok((level_lines(levels, &changed), code));
                    }
                    ("equalizer", "Equaliser", values(changed)?)
                }
                Setting::Dsee { state } => {
                    let on = matches!(state, Switch::On);
                    let changed = change::set_dsee(&mut session, functions, on)?;
                    ("dsee", "DSEE", values(changed)?)
                }
                Setting::ConnectionPriority { priority } => {
                    let changed =
                        change::set_connection_priority(&mut session, functions, *priority)?;
                    (
                        "connection_priority",
                        "Connection priority",
                        values(changed)?,
                    )
                }
                Setting::SpeakToChat { state } => {
                    let on = matches!(state, Switch::On);
                    let changed = change::set_speak_to_chat(&mut session, functions, on)?;
                    ("speak_to_chat.on", "Speak-to-Chat", values(changed)?)
                }
                Setting::SpeakToChatSensitivity { sensitivity } => {
                    let option = ChatOption::Sensitivity(*sensitivity);
                    let changed = change::set_chat_option(&mut session, functions, option)?;
                    (
                        "speak_to_chat.sensitivity",
                        "Speak-to-Chat sensitivity",
                        values(changed.map(|options| options.sensitivity))?,
                    )
                }
                Setting::SpeakToChatTimeout { timeout } => {
                    let option = ChatOption::Timeout(*timeout);
                    let changed = change::set_chat_option(&mut session, functions, option)?;
                    (
                        "speak_to_chat.timeout",
                        "Speak-to-Chat timeout",
                        values(changed.map(|options| options.timeout))?,
                    )
                }
                Setting::PauseWhenRemoved { state } => {
                    let on = matches!(state, Switch::On);
                    let changed = change::set_pause_when_removed(&mut session, functions, on)?;
                    ("pause_when_removed", "Pause when removed", values(changed)?)
                }
                Setting::AutoPowerOff { when } => {
                    let changed = change::set_auto_power_off(&mut session, functions, *when)?;
                    ("auto_power_off", "Auto power off", values(changed)?)
                }
                Setting::TouchPanel { state } => {
                    let on = matches!(state, Switch::On);
                    let (changed, assistant) =
                        change::set_touch_panel(&mut session, functions, on)?;
                    if let Some(notice) = assistant_notice(on, &assistant) {
                        eprintln!("earcup: {notice}");
                    }
                    ("touch_panel", "Touch panel", values(changed)?)
                }
                Setting::Multipoint { state } => {
                    let on = matches!(state, Switch::On);
                    let changed = match change::set_multipoint(&mut session, functions, on)? {
                        Multipoint::Changed(changed) => changed,
                        Multipoint::Dropped => {
                            // Close this side too.
                            drop(session);
                            let after = multipoint_after_drop(device, on, cli.trace)?;
                            Changed { before: !on, after }
                        }
                    };
                    ("multipoint", "Multipoint", values(changed)?)
                }
                Setting::VoiceAssistant {
                    assistant: Assistant::Phone,
                } => {
                    let changed = change::set_phone_assistant(&mut session, functions)?;
                    ("voice_assistant", "Voice assistant", values(changed)?)
                }
                Setting::VoiceGuidance { state } => {
                    let on = matches!(state, Switch::On);
                    let changed = change::set_voice_guidance(&mut session, functions, on)?;
                    ("voice_guidance", "Voice guidance", values(changed)?)
                }
            };
            let (old, new) = (changed.before, changed.after);
            if cli.json {
                pretty(&json!({"setting": key, "before": old, "now": new}))?
            } else {
                change_line(label, &plain(&old), &plain(&new))
            }
        }
    };
    Ok((text, code))
}

/// What to say about the voice assistant after switching the touch panel, which it needs.
fn assistant_notice(panel_on: bool, assistant: &Changed<Option<&str>>) -> Option<String> {
    let (before, after) = (assistant.before?, assistant.after?);
    let hint = "`earcup set voice-assistant phone` brings back the phone's own";
    if before != after {
        let when = if panel_on {
            ""
        } else {
            ", once the touch panel is on again"
        };
        Some(format!(
            "this also changed the voice assistant: {before} -> {after}. {hint}{when}"
        ))
    } else if panel_on && after == "none" {
        Some(format!("the voice assistant is none. {hint}"))
    } else {
        None
    }
}

fn change_line(label: &str, old: &str, new: &str) -> String {
    if old == new {
        format!("{label} is already {new}\n")
    } else {
        format!("{label}  {old} -> {new}\n")
    }
}

/// A line for each band that was asked for.
fn level_lines(levels: &[BandLevel], changed: &Changed<Equalizer>) -> String {
    let line = |BandLevel { band, .. }: &BandLevel| {
        let level = |eq: &Equalizer| eq.level(*band).map_or_else(|| "-".to_owned(), signed);
        change_line(
            &band.to_string(),
            &level(&changed.before),
            &level(&changed.after),
        )
    };
    levels.iter().map(line).collect()
}

fn values<T: Serialize>(changed: Changed<T>) -> Result<Changed<serde_json::Value>> {
    Ok(Changed {
        before: serde_json::to_value(changed.before)?,
        after: serde_json::to_value(changed.after)?,
    })
}

/// A JSON value as people write it.
fn plain(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Bool(true) => "on".to_owned(),
        serde_json::Value::Bool(false) => "off".to_owned(),
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Waits for the headphones to come back after they dropped the connection to switch multipoint,
/// and reads it over a new one.
fn multipoint_after_drop(device: Address, on: bool, trace: bool) -> Result<bool> {
    const LIMIT: Duration = Duration::from_secs(60);
    const HINT_AFTER: Duration = Duration::from_secs(8);

    eprintln!("earcup: the headphones dropped their connections to do this; waiting for them");
    let start = Instant::now();
    let mut hinted = false;
    read_until(LIMIT, Duration::from_secs(1), on, || {
        // Asking a device that isn't connected would make a connection without sound.
        if !connected_devices()?.contains(&device) {
            if !hinted && start.elapsed() > HINT_AFTER {
                hinted = true;
                eprintln!("earcup: they aren't back yet; connect them again as you usually do");
            }
            bail!("the headphones aren't connected");
        }
        let (device, channel) = find(Some(device))?;
        let mut session = Session::new(connect(device, channel)?).with_trace(trace);
        let functions = readout::identify(&mut session)?.functions;
        change::multipoint(&mut session, &functions)
    })
}

/// Reads multipoint until it is `wanted` or the time is up: right after a dropped connection,
/// reading can fail, or still give the old state.
fn read_until(
    limit: Duration,
    pause: Duration,
    wanted: bool,
    mut read: impl FnMut() -> Result<bool>,
) -> Result<bool> {
    let start = Instant::now();
    loop {
        let state = read();
        if matches!(state, Ok(on) if on == wanted) {
            return state;
        }
        if start.elapsed() >= limit {
            state.context(
                "multipoint may or may not have changed: the headphones didn't come back in time. \
                 Connect them again; `earcup` shows it",
            )?;
            bail!("the headset said it would switch multipoint, but it didn't");
        }
        sleep(pause);
    }
}

/// The headset and the channel of its settings service.
fn find(device: Option<Address>) -> Result<(Address, u8)> {
    Ok(match device {
        Some(device) => {
            let channel = service_channel(device)
                .with_context(|| format!("can't reach {device}; is it connected?"))?;
            let channel = channel.with_context(|| {
                format!("{device} doesn't offer Sony's settings service (WH-1000XM5 or later)")
            })?;
            (device, channel)
        }
        None => {
            let devices = connected_devices().context("can't list the Bluetooth devices")?;
            let offers = |d: &Address| Some((*d, service_channel(*d).ok()??));
            let headsets: Vec<_> = devices.iter().filter_map(offers).collect();
            match headsets[..] {
                [headset] => headset,
                [] => bail!(
                    "no Sony headphones with a known settings service are connected \
                     (WH-1000XM5 or later)"
                ),
                _ => {
                    let list: Vec<_> = headsets.iter().map(|(d, _)| d.to_string()).collect();
                    bail!(
                        "several are connected; pick one with --device: {}",
                        list.join(", ")
                    )
                }
            }
        }
    })
}

fn connect(device: Address, channel: u8) -> Result<Rfcomm> {
    Rfcomm::connect(device, channel).context("can't connect to the headset's settings service")
}

fn pretty(value: &serde_json::Value) -> Result<String> {
    Ok(serde_json::to_string_pretty(value)? + "\n")
}

fn table(rows: &[(String, String)]) -> String {
    let width = rows.iter().map(|(label, _)| label.len()).max().unwrap_or(0);
    let line = |(label, value): &(String, String)| format!("{label:width$}  {value}\n");
    rows.iter().map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multipoint_is_read_until_it_changed_or_the_time_is_up() {
        let read = |limit, mut states: Vec<Result<bool>>| {
            states.reverse();
            let next = || states.pop().unwrap_or_else(|| bail!("gone"));
            read_until(limit, Duration::from_millis(1), false, next)
        };
        let long = Duration::from_secs(60);
        let states = vec![Err(anyhow::anyhow!("gone")), Ok(true), Ok(false)];
        assert!(!read(long, states).unwrap());
        let error = read(Duration::ZERO, vec![]).unwrap_err().to_string();
        assert!(error.contains("may or may not have changed"), "{error}");
        let error = read(Duration::ZERO, vec![Ok(true)]).unwrap_err();
        assert!(error.to_string().contains("but it didn't"), "{error}");
    }

    #[test]
    fn the_voice_assistant_is_mentioned_when_it_matters() {
        let notice = |on, before, after| assistant_notice(on, &Changed { before, after });
        let (own, none) = (Some("the phone's own"), Some("none"));
        let off = notice(false, own, none).unwrap();
        assert!(off.contains("the phone's own -> none"), "{off}");
        assert!(off.contains("once the touch panel is on"), "{off}");
        let on = notice(true, none, none).unwrap();
        assert!(on.starts_with("the voice assistant is none"), "{on}");
        for (on, before, after) in [(true, own, own), (false, none, none), (false, None, None)] {
            assert_eq!(notice(on, before, after), None);
        }
    }
}
