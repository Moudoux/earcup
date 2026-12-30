use std::io::{self, ErrorKind, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::SystemTime;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use serde_json::json;

use earcup::backup::{self, Backup};
use earcup::bluetooth::{Address, Rfcomm, connected_devices, service_channel};
use earcup::change::{self, AmbientLevel, NoiseSetting};
use earcup::functions;
use earcup::query::Table;
use earcup::readout;
use earcup::session::Session;
use earcup::settings::{NoiseMode, Settings, rows};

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
}

#[derive(Clone, Copy, ValueEnum)]
enum Mode {
    Cancelling,
    Ambient,
    Off,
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
    let mut session = Session::new(connect(cli.device)?).with_trace(cli.trace);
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
            let wanted = match setting {
                Setting::NoiseControl { mode } => NoiseSetting::Mode(match mode {
                    Mode::Cancelling => NoiseMode::Cancelling,
                    Mode::Ambient => NoiseMode::Ambient,
                    Mode::Off => NoiseMode::Off,
                }),
                Setting::FocusOnVoice { state } => {
                    NoiseSetting::FocusOnVoice(matches!(state, Switch::On))
                }
                Setting::AmbientLevel { level } => NoiseSetting::AmbientLevel(*level),
            };
            let changed = change::set_noise_control(&mut session, &headset.functions, wanted)?;
            let (old, new) = (changed.before, changed.after);
            let (key, label, old, new) = match setting {
                Setting::NoiseControl { .. } => {
                    ("mode", "Noise control", json!(old.mode), json!(new.mode))
                }
                Setting::FocusOnVoice { .. } => (
                    "focus_on_voice",
                    "Focus on voice",
                    json!(old.focus_on_voice),
                    json!(new.focus_on_voice),
                ),
                Setting::AmbientLevel { .. } => (
                    "ambient_level",
                    "Ambient level",
                    json!(old.ambient_level),
                    json!(new.ambient_level),
                ),
            };
            if cli.json {
                pretty(
                    &json!({"setting": format!("noise_control.{key}"), "before": old, "now": new}),
                )?
            } else {
                let (old, new) = (plain(&old), plain(&new));
                if old == new {
                    format!("{label} is already {new}\n")
                } else {
                    format!("{label}  {old} -> {new}\n")
                }
            }
        }
    };
    Ok((text, code))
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

fn connect(device: Option<Address>) -> Result<Rfcomm> {
    let (device, channel) = match device {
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
    };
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
