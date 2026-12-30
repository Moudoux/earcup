use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::SystemTime;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use serde_json::json;

use earcup::backup::{self, Backup};
use earcup::bluetooth::{Address, Rfcomm, connected_devices, service_channel};
use earcup::functions;
use earcup::query::Table;
use earcup::readout;
use earcup::session::Session;
use earcup::settings::{Settings, rows};

/// Read and back up the settings of Sony WH-1000XM headphones.
///
/// The headphones must be connected to this computer. earcup only reads: it has no way to
/// change a setting.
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
            let backup = Backup::new(&readout::read(&mut session)?, SystemTime::now())?;
            let path = if let Some(file) = file {
                file.clone()
            } else {
                let directory = backup::directory()?;
                fs::create_dir_all(&directory)
                    .with_context(|| format!("can't create {}", directory.display()))?;
                directory.join(backup.default_name())
            };
            backup.save(&path)?;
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
    };
    Ok((text, code))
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
