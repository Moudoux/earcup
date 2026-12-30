use std::io::{self, ErrorKind, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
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
use earcup::readout::{self, Functions, Readout};
use earcup::restore::{self, Patience, Plan, Planned, Restored};
use earcup::session::Session;
use earcup::settings::{
    Equalizer, NoiseButton, NoiseMode, PowerOff, Priority, Sensitivity, Settings, Timeout, rows,
    signed,
};

/// Read, back up and change the settings of Sony WH-1000XM headphones.
///
/// The headphones must be connected to this computer. Only `earcup set` and `earcup restore` change
/// anything.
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
    /// Put the settings back as they are in a backup; exits with 1 if something still differs
    ///
    /// Shows what differs and asks first. Changes only that, and reads it back to check. What the
    /// headphones have now is saved first, in `before-restore` next to the backups.
    Restore {
        /// Default: the newest backup of this model
        file: Option<PathBuf>,
        /// Don't ask, for scripts
        #[arg(long)]
        yes: bool,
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
            let (path, backup) = backup_of(&readout.model, file.as_deref())?;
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
        Command::Restore { file, yes } => {
            let now = readout::read(&mut session)?;
            // Not kept open while someone reads a question.
            drop(session);
            return run_restore(cli, device, file.as_deref(), &now, *yes);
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

/// How long to wait for headphones that dropped the connection.
const PATIENCE: Patience = Patience {
    limit: Duration::from_secs(60),
    pause: Duration::from_secs(1),
};

/// Waits for the headphones to come back after they dropped the connection to switch multipoint,
/// and reads it over a new one.
fn multipoint_after_drop(device: Address, on: bool, trace: bool) -> Result<bool> {
    eprintln!("earcup: the headphones dropped their connections to do this; waiting for them");
    let mut connect = connector(device, trace);
    let read = PATIENCE.retry(|| {
        let (mut session, functions) = connect()?;
        if change::multipoint(&mut session, &functions)? != on {
            bail!("the headset came back with the old value");
        }
        Ok(on)
    });
    read.context("multipoint may or may not have changed; `earcup` shows it")
}

/// Makes a new connection to headphones that may have dropped the last one, one attempt a call.
/// Says so once if they stay away.
fn connector(device: Address, trace: bool) -> impl FnMut() -> Result<(Session<Rfcomm>, Functions)> {
    const HINT_AFTER: Duration = Duration::from_secs(8);
    let mut away: Option<Instant> = None;
    let mut hinted = false;
    move || {
        // Asking a device that isn't connected would make a connection without sound.
        if !connected_devices()?.contains(&device) {
            let since = *away.get_or_insert_with(Instant::now);
            if !hinted && since.elapsed() > HINT_AFTER {
                hinted = true;
                eprintln!("earcup: they aren't back yet; connect them again as you usually do");
            }
            bail!("the headphones aren't connected");
        }
        away = None;
        let (device, channel) = find(Some(device))?;
        let mut session = Session::new(connect(device, channel)?).with_trace(trace);
        let functions = readout::identify(&mut session)?.functions;
        Ok((session, functions))
    }
}

/// The backup in `file`, or the newest one. It has to be of this model.
fn backup_of(model: &str, file: Option<&Path>) -> Result<(PathBuf, Backup)> {
    let (path, backup) = match file {
        Some(file) => (file.to_owned(), Backup::load(file)?),
        None => backup::latest(&backup::directory()?, model)?,
    };
    if backup.model != model {
        bail!("{} is of a {}, not a {model}", path.display(), backup.model);
    }
    Ok((path, backup))
}

fn run_restore(
    cli: &Cli,
    device: Address,
    file: Option<&Path>,
    now: &Readout,
    yes: bool,
) -> Result<(String, ExitCode)> {
    let (path, backup) = backup_of(&now.model, file)?;
    let plan = Plan::new(&backup.replies, &now.replies);
    if backup.firmware != now.firmware {
        eprintln!(
            "earcup: the backup is from firmware {}, and the headphones have {} now",
            backup.firmware, now.firmware
        );
    }
    if plan.changes.is_empty() {
        let restored = Restored::default();
        return restore_report(cli.json, &path, &plan, &restored, &[]);
    }
    if !cli.json || !yes {
        eprint!("{}", plan_text(&path, &plan));
    }
    if !yes && !confirmed()? {
        bail!("nothing changed");
    }
    let (saved, _) = backup::save_new(now, &backup::directory()?.join("before-restore"))?;
    eprintln!("earcup: saved the settings of now to {}", saved.display());

    let mut connect = connector(device, cli.trace);
    let restored = restore::restore(&plan, PATIENCE, &mut connect)?;
    let after = PATIENCE.retry(|| readout::read(&mut connect()?.0));
    let after = after.with_context(|| {
        let failed = restored.failed.iter();
        let failed: String = failed
            .map(|(change, error)| format!("{}: {error:#}; ", change.label))
            .collect();
        format!(
            "{failed}some settings may have changed, but reading them again failed; `earcup diff` \
             compares them"
        )
    })?;
    let differences = backup::differences(&backup.replies, &after.replies);
    restore_report(cli.json, &path, &plan, &restored, &differences)
}

/// What a restore will do, before the question.
fn plan_text(path: &Path, plan: &Plan) -> String {
    let changes = plan.changes.iter();
    let rows: Vec<_> = changes
        .map(|c| (c.label.to_owned(), format!("{} -> {}", c.now, c.backup)))
        .collect();
    let mut text = format!("Restoring {}\n\n{}", path.display(), table(&rows));
    text += &skipped_text(plan);
    text.push('\n');
    if plan.changes_codec() {
        text += "The connection priority changes the codec and interrupts the sound.\n";
    }
    if plan.drops_connections() {
        text += "The headphones drop all their Bluetooth connections to switch multipoint.\n";
    }
    text
}

fn skipped_text(plan: &Plan) -> String {
    if plan.skipped.is_empty() {
        return String::new();
    }
    let skipped = plan.skipped.iter();
    let rows: Vec<_> = skipped
        .map(|s| (s.label.clone(), s.reason.clone()))
        .collect();
    format!("\nNot restored:\n\n{}", table(&rows))
}

/// Asks on the terminal. Only a clear yes counts.
fn confirmed() -> Result<bool> {
    if !io::stdin().is_terminal() {
        bail!(
            "nothing changed: there is no terminal to ask on. Add --yes to restore without asking"
        );
    }
    eprint!("Restore these? [y/N] ");
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    Ok(is_yes(&answer))
}

fn is_yes(answer: &str) -> bool {
    ["y", "yes"].contains(&answer.trim().to_ascii_lowercase().as_str())
}

/// The result, and exit code 1 if anything still differs from the backup.
fn restore_report(
    json: bool,
    path: &Path,
    plan: &Plan,
    restored: &Restored,
    differences: &[(String, String, String)],
) -> Result<(String, ExitCode)> {
    let is_same = plan.skipped.is_empty()
        && restored.failed.is_empty()
        && restored.left.is_empty()
        && differences.is_empty();
    let code = if is_same {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    };
    if json {
        let change = |c: &Planned| json!({"setting": c.label, "before": c.now, "backup": c.backup});
        let failed = restored.failed.iter().map(|(c, error)| {
            json!({"setting": c.label, "before": c.now, "backup": c.backup, "error": format!("{error:#}")})
        });
        let differences = differences.iter().map(
            |(setting, then, now)| json!({"setting": setting.trim(), "backup": then, "now": now}),
        );
        let skipped = plan.skipped.iter();
        let skipped = skipped.map(|s| json!({"setting": s.label, "reason": s.reason}));
        let text = pretty(&json!({
            "file": path,
            "restored": restored.done.iter().map(change).collect::<Vec<_>>(),
            "failed": failed.collect::<Vec<_>>(),
            "not_tried": restored.left.iter().map(change).collect::<Vec<_>>(),
            "skipped": skipped.collect::<Vec<_>>(),
            "differences": differences.collect::<Vec<_>>(),
        }))?;
        return Ok((text, code));
    }
    let mut text = String::new();
    for c in &restored.done {
        text += &change_line(c.label, &c.now, &c.backup);
    }
    for (c, error) in &restored.failed {
        text += &format!("{} failed: {error:#}\n", c.label);
    }
    for c in &restored.left {
        text += &format!("{} wasn't tried: the connection was lost\n", c.label);
    }
    text += &skipped_text(plan);
    if !text.is_empty() {
        text.push('\n');
    }
    if differences.is_empty() {
        let but = if is_same {
            ""
        } else {
            ", except for the above"
        };
        text += &format!("Same as {}{but}\n", path.display());
    } else {
        let rows = differences.iter();
        let rows: Vec<_> = rows
            .map(|(label, then, now)| {
                (
                    label.trim().to_owned(),
                    format!("{now}, in the backup {then}"),
                )
            })
            .collect();
        text += &format!(
            "Still different from {}\n\n{}",
            path.display(),
            table(&rows)
        );
    }
    Ok((text, code))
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
    fn only_a_clear_yes_counts() {
        for answer in ["y\n", "Y", " yes \n"] {
            assert!(is_yes(answer), "{answer:?}");
        }
        for answer in ["", "\n", "n\n", "yep", "yes no"] {
            assert!(!is_yes(answer), "{answer:?}");
        }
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
