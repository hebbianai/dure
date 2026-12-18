//! Keeps an account's settings file when a launch replaces something in it
//! that Dure didn't write.
//!
//! A provider saves what a person changes in an account's session, such as an
//! MCP server, in that account's own files, and every launch writes those files
//! again from the provider's home. [`keep_replaced`] runs inside the launch's
//! transaction, which still holds the replaced file itself, and has it kept
//! beside the new one when a setting would be lost with it.
//!
//! A kept copy can hold tokens. Nothing here logs or returns a setting, a value
//! or a copy's name, and the record of what Dure wrote holds only digests.

use super::{
    FaultInjection, OverlayTransaction, atomic_replace_regular_file, read_owned_file, typed_error,
};
use chrono::{DateTime, NaiveDateTime, TimeDelta, Utc};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The most copies kept of one settings file; the oldest go first.
const KEPT_COPIES: usize = 5;
/// The UTC time in a kept copy's name, as in `config.toml.kept-2026-12-19T035512Z`.
const KEPT_AT: &str = "%Y-%m-%dT%H%M%SZ";
/// The settings in the account's files that came from Dure, as digests.
pub(super) const RECORD_FILE: &str = ".dure-written-settings-v1";

/// A file Dure writes into an account before each launch, and in which the
/// provider saves what a person changes there.
pub(super) struct SettingsFile {
    pub(super) name: &'static str,
    /// Where the provider saves state of its own, with nobody changing a
    /// setting. Losing it at the next launch loses nothing of the person's.
    pub(super) provider_state: &'static [&'static [&'static str]],
}

/// One digest per setting: its place in the file together with its value.
type Settings = BTreeSet<String>;
/// Stands for a file that can't be read. No digest equals it.
const UNREADABLE: &str = "unreadable";

impl SettingsFile {
    /// The settings in `content`. A file without a structure Dure can read is
    /// one setting as a whole.
    fn settings(&self, content: &[u8]) -> Settings {
        let mut settings = Settings::new();
        match self.parse(content) {
            Some(document) => self.collect(&mut Vec::new(), &document, &mut settings),
            None if content.is_empty() => {}
            None => {
                settings.insert(digest(content));
            }
        }
        settings
    }

    fn parse(&self, content: &[u8]) -> Option<Value> {
        let content = std::str::from_utf8(content).ok()?;
        match Path::new(self.name).extension()?.to_str()? {
            "toml" => toml::from_str(content).ok(),
            "json" => serde_json::from_str(content).ok(),
            _ => None,
        }
    }

    fn collect(&self, place: &mut Vec<String>, value: &Value, settings: &mut Settings) {
        if self.provider_state.iter().any(|state| place == state) {
            return;
        }
        let Value::Object(entries) = value else {
            settings.insert(digest(
                serde_json::json!([place, value]).to_string().as_bytes(),
            ));
            return;
        };
        for (name, value) in entries {
            place.push(name.clone());
            self.collect(place, value, settings);
            place.pop();
        }
    }

    /// The settings of the file at `path`, none when there is no such file.
    fn read(&self, path: &Path) -> Result<Settings, String> {
        Ok(read_owned_file(path)?
            .map(|(content, _)| self.settings(&content))
            .unwrap_or_default())
    }

    /// The copies of this file Dure kept in `directory`, oldest first. A file
    /// whose name carries no such time is the person's and is not among them.
    fn kept_copies(&self, directory: &Path) -> Vec<(DateTime<Utc>, PathBuf)> {
        let mut copies: Vec<_> = std::fs::read_dir(directory)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name();
                let kept_at = name
                    .to_str()?
                    .strip_prefix(self.name)?
                    .strip_prefix(".kept-")?;
                let kept_at = NaiveDateTime::parse_from_str(kept_at, KEPT_AT).ok()?;
                Some((kept_at.and_utc(), entry.path()))
            })
            .collect();
        copies.sort();
        copies
    }

    /// The name of a copy kept now. It is later than every earlier copy's, so
    /// two in one second or a clock set back never make the newest the oldest.
    fn kept_path(&self, directory: &Path, newest: Option<DateTime<Utc>>) -> PathBuf {
        let now = DateTime::<Utc>::from(std::time::SystemTime::now());
        let kept_at = newest.map_or(now, |newest| now.max(newest + TimeDelta::seconds(1)));
        directory.join(format!("{}.kept-{}", self.name, kept_at.format(KEPT_AT)))
    }
}

fn digest(content: &[u8]) -> String {
    format!("{:x}", Sha256::digest(content))
}

/// Has `transaction` keep each settings file it replaced that held a setting
/// Dure didn't write and the new file doesn't have, then records what in the
/// new files came from Dure. A setting an earlier kept copy already has is not
/// kept again, so a repeated loss never pushes out a copy that still matters.
pub(super) fn keep_replaced(
    files: &[SettingsFile],
    canonical: &Path,
    account_directory: &Path,
    transaction: &mut OverlayTransaction,
    fault: &mut FaultInjection,
) -> Result<(), String> {
    let record_path = account_directory.join(RECORD_FILE);
    // Without a readable record nothing is known to be Dure's, so more is kept.
    let recorded: BTreeMap<String, Settings> = read_owned_file(&record_path)
        .ok()
        .flatten()
        .and_then(|(content, _)| serde_json::from_slice(&content).ok())
        .unwrap_or_default();
    let mut record = BTreeMap::new();
    for file in files {
        let path = account_directory.join(file.name);
        let dures = recorded.get(file.name).cloned().unwrap_or_default();
        let shared = file.read(&canonical.join(file.name)).unwrap_or_default();
        let published = file.read(&path).unwrap_or_default();
        let replaced = match transaction.replaced(&path) {
            // What can't be read can't be compared, so it counts as a loss.
            Some(replaced) => file
                .read(replaced)
                .unwrap_or_else(|_| Settings::from([UNREADABLE.to_string()])),
            None => Settings::new(),
        };

        let mut lost = &(&replaced - &published) - &dures;
        if !lost.is_empty() {
            let copies = file.kept_copies(account_directory);
            for (_, copy) in &copies {
                lost = &lost - &file.read(copy).unwrap_or_default();
            }
            if !lost.is_empty() {
                let newest = copies.last().map(|(kept_at, _)| *kept_at);
                transaction.keep_replaced(&path, file.kept_path(account_directory, newest));
            }
        }

        // What this launch wrote is Dure's, unless the account already had it
        // and the home doesn't. A provider may have saved to the new file
        // since; then only the home and the record tell.
        let written_now = transaction.still_publishes(&path);
        let from_dure: Settings = published
            .into_iter()
            .filter(|setting| {
                shared.contains(setting)
                    || dures.contains(setting)
                    || (written_now && !replaced.contains(setting))
            })
            .collect();
        record.insert(file.name.to_string(), from_dure);
    }
    if record == recorded {
        return Ok(());
    }
    let record = serde_json::to_vec(&record)
        .map_err(|_| typed_error("credential_overlay_io", "encode the settings record"))?;
    atomic_replace_regular_file(
        &record_path,
        transaction,
        fault,
        |file| {
            file.write_all(&record)
                .map_err(|error| typed_error("credential_overlay_io", error.to_string()))
        },
        || Ok(()),
    )
    .map(drop)
}

/// Removes the oldest kept copies beyond the last few. What cannot be removed
/// now is tried again at the next launch.
pub(super) fn prune(files: &[SettingsFile], account_directory: &Path) {
    for file in files {
        let copies = file.kept_copies(account_directory);
        for (_, copy) in copies.iter().rev().skip(KEPT_COPIES) {
            let _ = std::fs::remove_file(copy);
        }
    }
}
