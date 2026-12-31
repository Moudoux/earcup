//! Backups: one JSON file with the headset's own replies, and the same settings in readable
//! form. Restoring uses the replies; the readable part is for people.

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::failure::{Failure, Kind};
use crate::query::ITEMS;
use crate::readout::{Functions, Readout, Replies, read};
use crate::session::{Link, Session};
use crate::settings::{Settings, rows};

const FORMAT: u32 = 1;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Backup {
    pub format: u32,
    /// UTC.
    pub created: String,
    pub model: String,
    pub firmware: String,
    pub settings: serde_json::Value,
    pub functions: Functions,
    pub replies: Replies,
}

/// Only the settings: the battery level and the codec aren't worth keeping or comparing.
pub fn settings_only(replies: &Replies) -> Replies {
    let is_setting = |key: &str| ITEMS.iter().any(|i| i.key == key && i.setting);
    let kept = replies.iter().filter(|(key, _)| is_setting(key));
    kept.map(|(key, reply)| (key.clone(), reply.clone()))
        .collect()
}

impl Backup {
    /// Fails if the headset left a question open: a backup with a hole isn't one.
    pub fn new(readout: &Readout, now: SystemTime) -> Result<Self> {
        if !readout.unanswered.is_empty() {
            let missing = readout.unanswered.join(", ");
            bail!("no backup made: the headset didn't answer about {missing}. Try again");
        }
        let replies = settings_only(&readout.replies);
        Ok(Self {
            format: FORMAT,
            created: timestamp(now),
            model: readout.model.clone(),
            firmware: readout.firmware.clone(),
            settings: serde_json::to_value(Settings::decode(&replies))?,
            functions: readout.functions.clone(),
            replies,
        })
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)
            .with_context(|| format!("can't read the backup {}", path.display()))?;
        let backup: Self = serde_json::from_str(&text)
            .with_context(|| format!("{} isn't an earcup backup", path.display()))?;
        if backup.format != FORMAT {
            bail!("{} was made by a newer earcup", path.display());
        }
        Ok(backup)
    }

    /// Writes a new file and reads it back. Never replaces an existing one, and leaves none behind
    /// if it fails: a broken one would be in the way of every later change.
    pub fn save(&self, path: &Path) -> Result<()> {
        let cant = || format!("can't write the backup {}", path.display());
        let mut json = serde_json::to_string_pretty(self)?;
        json.push('\n');
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .with_context(cant)?;
        let mut write = || {
            file.write_all(json.as_bytes()).with_context(cant)?;
            file.sync_all().with_context(cant)?;
            if Self::load(path)? != *self {
                bail!("the backup {} doesn't read back the same", path.display());
            }
            Ok(())
        };
        let result = write();
        if result.is_err() {
            // The first error says more than one about this.
            let _ = fs::remove_file(path);
        }
        result
    }

    pub fn default_name(&self) -> String {
        let model = self.model.replace(['/', '.'], "_");
        format!("{model}-{}.json", self.created.replace(':', ""))
    }
}

/// `$XDG_STATE_HOME/earcup/backups`, or the same in `~/.local/state`.
pub fn directory() -> Result<PathBuf> {
    let absolute = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let state = absolute("XDG_STATE_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/state")))
        .context("HOME isn't set, so name the file yourself")?;
    Ok(state.join("earcup/backups"))
}

/// Reads the headset and saves a dated file in `directory`.
pub fn make<L: Link>(session: &mut Session<L>, directory: &Path) -> Result<(PathBuf, Backup)> {
    save_new(&read(session)?, directory)
}

/// Saves what was read to a dated file in `directory`.
pub fn save_new(readout: &Readout, directory: &Path) -> Result<(PathBuf, Backup)> {
    let backup = Backup::new(readout, SystemTime::now())?;
    fs::create_dir_all(directory)
        .with_context(|| format!("can't create {}", directory.display()))?;
    let path = directory.join(backup.default_name());
    backup.save(&path)?;
    Ok((path, backup))
}

/// Before a change: makes a backup if `directory` has none of this model. Returns the new file.
pub fn ensure<L: Link>(
    session: &mut Session<L>,
    directory: &Path,
    model: &str,
) -> Result<Option<PathBuf>> {
    if newest(directory, model)?.is_some() {
        return Ok(None);
    }
    Ok(Some(make(session, directory)?.0))
}

/// The newest backup of this model in `directory`.
pub fn latest(directory: &Path, model: &str) -> Result<(PathBuf, Backup)> {
    newest(directory, model)?.with_context(|| {
        let message = format!("no backup of a {model} yet; make one with `earcup backup`");
        Failure::new(Kind::NoBackup, message)
    })
}

fn newest(directory: &Path, model: &str) -> Result<Option<(PathBuf, Backup)>> {
    let mut newest: Option<(PathBuf, Backup)> = None;
    for entry in fs::read_dir(directory).into_iter().flatten() {
        let path = entry?.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let backup = Backup::load(&path)?;
        let newer = newest
            .as_ref()
            .is_none_or(|(_, n)| backup.created > n.created);
        if backup.model == model && newer {
            newest = Some((path, backup));
        }
    }
    Ok(newest)
}

/// The lines that differ: label, value in `old`, value in `new`.
pub fn differences(old: &Replies, new: &Replies) -> Vec<(String, String, String)> {
    let (old, new) = (rows(&settings_only(old)), rows(&settings_only(new)));
    let find = |rows: &[(String, String)], label: &str| {
        let row = rows.iter().find(|(l, _)| l == label);
        row.map_or_else(|| "-".to_owned(), |(_, value)| value.clone())
    };
    let mut labels: Vec<&String> = old.iter().map(|(label, _)| label).collect();
    for (label, _) in &new {
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    let compared = labels
        .into_iter()
        .map(|l| (l.clone(), find(&old, l), find(&new, l)));
    compared.filter(|(_, a, b)| a != b).collect()
}

/// `2026-12-30T18:05:09Z`
fn timestamp(time: SystemTime) -> String {
    let seconds = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (mut days, rest) = (seconds / 86_400, seconds % 86_400);
    let leap = |y: u64| y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400));
    let mut year = 1970;
    while days >= 365 + u64::from(leap(year)) {
        days -= 365 + u64::from(leap(year));
        year += 1;
    }
    let february = 28 + u64::from(leap(year));
    let mut month = 1;
    for length in [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30] {
        if days < length {
            break;
        }
        days -= length;
        month += 1;
    }
    let (day, hour, minute, second) = (days + 1, rest / 3600, rest / 60 % 60, rest % 60);
    format!("{year}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn timestamps() {
        // Checked with `date -u -d @N +%FT%TZ`.
        for (seconds, expected) in [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (1_798_761_599, "2026-12-31T23:59:59Z"),
            (1_835_395_200, "2028-02-29T00:00:00Z"),
        ] {
            assert_eq!(
                timestamp(UNIX_EPOCH + Duration::from_secs(seconds)),
                expected
            );
        }
    }
}
