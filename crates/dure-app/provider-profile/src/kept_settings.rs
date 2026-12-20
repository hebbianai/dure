//! Keeps an account's settings file when a launch replaces something in it
//! that Dure didn't write.
//!
//! A provider saves what a person changes in an account's session, such as an
//! MCP server, in that account's own files, and every launch writes those files
//! again from the provider's home. What was changed in the account stays, by
//! the [`Rules`] of the file. The [`SettingsKeeper`] of a launch links a file
//! under a second name right before it is replaced, when a setting would be lost
//! with it. When that fails, the file is not replaced.
//!
//! A kept copy can hold tokens. Nothing here logs or returns a setting, a value
//! or a copy's name, and the record of what Dure wrote holds only digests.

use super::{
    DiskFault, FaultInjection, OverlayTransaction, WriteFailure, WriteStep,
    atomic_replace_regular_file, is_managed_notify,
    own_settings::{self, Document, Merged, Rules, Text, as_text, digests},
    read_settings_file,
};
use chrono::{DateTime, NaiveDateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The most copies kept of one settings file; the oldest go first.
const KEPT_COPIES: usize = 5;
/// The UTC time in a kept copy's name, as in `config.toml.kept-2026-12-19T035512Z`.
const KEPT_AT: &str = "%Y-%m-%dT%H%M%SZ";
/// What the last launch wrote from the home, as digests ([`Record`]).
pub(super) const RECORD_FILE: &str = ".dure-written-settings-v2";
/// The record before accounts had settings of their own. It says too little.
const EARLIER_RECORD_FILE: &str = ".dure-written-settings-v1";

/// A file Dure writes into an account before each launch, and in which the
/// provider saves what a person changes there.
pub(super) struct SettingsFile {
    pub(super) name: &'static str,
    /// Takes out what is in the file without a person having set it. Losing
    /// that at the next launch loses nothing of theirs.
    strip: fn(&mut Value),
    /// Whose value counts where the account's and the home's differ.
    rules: &'static Rules,
    /// Whether the provider's limits are in it. Then an account waits while the
    /// home's has a mistake in it: Codex refuses such a file, and Claude leaves
    /// out every rule in it.
    has_limits: bool,
}

enum Format {
    Toml,
    Json,
    Text,
}

pub(super) const CODEX_FILES: &[SettingsFile] = &[
    SettingsFile {
        name: "config.toml",
        strip: strip_codex_config,
        rules: &own_settings::CODEX_CONFIG,
        has_limits: true,
    },
    SettingsFile {
        name: "hooks.json",
        strip: |_| {},
        rules: &own_settings::CODEX_HOOKS,
        has_limits: false,
    },
];
pub(super) const CLAUDE_FILES: &[SettingsFile] = &[
    SettingsFile {
        name: "CLAUDE.md",
        strip: |_| {},
        rules: &own_settings::CLAUDE_INSTRUCTIONS,
        has_limits: false,
    },
    SettingsFile {
        name: "settings.json",
        strip: |_| {},
        rules: &own_settings::CLAUDE_SETTINGS,
        has_limits: true,
    },
    SettingsFile {
        name: "settings.local.json",
        strip: |_| {},
        rules: &own_settings::CLAUDE_SETTINGS,
        has_limits: true,
    },
];

fn strip_codex_config(document: &mut Value) {
    // Codex saves these by itself, the first at every start.
    for (table, setting) in [
        ("tui", "screen_reader_detection_done"),
        ("tui", "model_availability_nux"),
        ("notice", "external_config_migration_prompts"),
    ] {
        if let Some(table) = document.get_mut(table).and_then(Value::as_object_mut) {
            table.remove(setting);
        }
    }
    // Codex asks again about a hook whose approval went.
    if let Some(hooks) = document.get_mut("hooks").and_then(Value::as_object_mut) {
        hooks.remove("state");
    }
    // A Chat that skips permissions has Codex trust its repository by itself.
    // Any other answer is a person's.
    let projects = document.get_mut("projects").and_then(Value::as_object_mut);
    for project in projects.into_iter().flat_map(|all| all.values_mut()) {
        if let Some(project) = project.as_object_mut()
            && project.get("trust_level").and_then(Value::as_str) == Some("trusted")
        {
            project.remove("trust_level");
        }
    }
    // Dure puts its own program in front of the person's.
    if let Some(Value::Array(programs)) = document.get_mut("notify") {
        programs.retain(|program| !program.as_str().is_some_and(is_managed_notify));
        if programs.is_empty()
            && let Some(document) = document.as_object_mut()
        {
            document.remove("notify");
        }
    }
}

/// One digest per setting: its place in the file together with its value.
type Settings = BTreeSet<String>;
/// Stands for a file that can't be read. No digest equals it.
const UNREADABLE: &str = "unreadable";

impl SettingsFile {
    /// The settings in `content`. A file without a structure Dure can read is
    /// one setting as a whole.
    fn settings(&self, content: &[u8]) -> Settings {
        self.parse(content).map_or_else(
            || single_settings(&unread(content)),
            |mut document| {
                (self.strip)(&mut document);
                single_settings(&digests(&document))
            },
        )
    }

    /// [`digests`] of `content`.
    fn digests(&self, content: &[u8]) -> Value {
        self.parse(content)
            .map_or_else(|| unread(content), |document| digests(&document))
    }

    /// What the account's file gets from the home's and its own, if any.
    fn merge(&self, home: &[u8], account: Option<&[u8]>, last: Option<&Value>) -> Merged {
        match self.format() {
            Format::Toml => self.rules.merge_content::<toml::Value>(home, account, last),
            Format::Json => self.rules.merge_content::<Value>(home, account, last),
            Format::Text => self.rules.merge_content::<Text>(home, account, last),
        }
    }

    /// Whether the account's content allows nothing beyond what
    /// [`Self::merge`] would give it.
    fn has_every_limit(&self, home: &[u8], account: &[u8], last: Option<&Value>) -> bool {
        match self.format() {
            Format::Toml => (self.rules).has_every_limit::<toml::Value>(home, account, last),
            Format::Json => self.rules.has_every_limit::<Value>(home, account, last),
            Format::Text => self.rules.has_every_limit::<Text>(home, account, last),
        }
    }

    fn format(&self) -> Format {
        match Path::new(self.name).extension().and_then(|it| it.to_str()) {
            Some("toml") => Format::Toml,
            Some("json") => Format::Json,
            _ => Format::Text,
        }
    }

    fn parse(&self, content: &[u8]) -> Option<Value> {
        let content = as_text(content)?;
        match self.format() {
            Format::Toml => toml::from_str(content).ok(),
            Format::Json => Value::read(content),
            Format::Text => (!content.is_empty()).then(|| content.into()),
        }
    }

    /// The settings of the file at `path`, none when there is no such file.
    fn read(&self, path: &Path) -> Result<Settings, String> {
        Ok(read_settings_file(path)?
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

/// [`digests`] of a file that can't be taken apart: one value, if any.
fn unread(content: &[u8]) -> Value {
    if content.is_empty() {
        Value::Object(Default::default())
    } else {
        digest(content).into()
    }
}

/// Every single setting in `digests`, and every entry of a list.
fn single_settings(digests: &Value) -> Settings {
    match digests {
        Value::Object(entries) => entries.values().flat_map(single_settings).collect(),
        Value::Array(list) => list.iter().flat_map(single_settings).collect(),
        single => single.as_str().map(String::from).into_iter().collect(),
    }
}

pub(super) fn digest(content: &[u8]) -> String {
    format!("{:x}", Sha256::digest(content))
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
struct Record {
    /// What the home had, by file, as [`digests`].
    settings: BTreeMap<String, Value>,
}

/// Keeps one account's settings files through one launch. The caller holds the
/// account's lock, and ends with [`Self::finish`] or [`Self::undo`].
pub(super) struct SettingsKeeper<'a> {
    files: &'a [SettingsFile],
    directory: &'a Path,
    canonical: &'a Path,
    /// Without a readable record nobody knows what the home had, so more is
    /// kept.
    recorded: Record,
    /// What each file was merged from at this launch, as [`digests`].
    merged_from: BTreeMap<String, Value>,
    /// The files this launch kept, with the name each copy got.
    kept: Vec<(PathBuf, PathBuf)>,
    disk: DiskFault,
}

impl<'a> SettingsKeeper<'a> {
    pub(super) fn open(
        files: &'a [SettingsFile],
        directory: &'a Path,
        canonical: &'a Path,
        disk: DiskFault,
    ) -> Self {
        Self {
            files,
            directory,
            canonical,
            recorded: read_record(&directory.join(RECORD_FILE)),
            merged_from: BTreeMap::new(),
            kept: Vec::new(),
            disk,
        }
    }

    /// What the account's `name` gets from the home's file and its own. An
    /// error when the home's is one the provider can't read either: without it
    /// the account's limits are not known.
    pub(super) fn merge(
        &mut self,
        name: &str,
        home: &[u8],
        account: Option<&[u8]>,
    ) -> Result<Vec<u8>, String> {
        let Some(file) = self.files.iter().find(|file| file.name == name) else {
            return Ok(home.to_vec());
        };
        let last = self.recorded.settings.get(name);
        let (content, from) = match file.merge(home, account, last) {
            Merged::From(content, from) => (content, from),
            Merged::Unreadable if file.has_limits => {
                return Err(super::typed_error(
                    "credential_overlay_home_unreadable",
                    format!(
                        "{name} in the provider's own folder has a mistake in it, and the \
                         account's limits come from there. Correct it and start again."
                    ),
                ));
            }
            Merged::Homes | Merged::Unreadable => (home.to_vec(), file.digests(home)),
        };
        self.merged_from.insert(name.to_string(), from);
        Ok(content)
    }

    /// The record, when it is of another home than `name` was merged from. A
    /// launch that ends before [`Self::finish`] must not leave it, so it goes
    /// right before the file takes its place. Not earlier: without room for the
    /// file there is none for the record either.
    pub(super) fn outdated_record(&self, name: &str) -> Option<PathBuf> {
        let merged_from = self.merged_from.get(name);
        (merged_from.is_some() && merged_from != self.recorded.settings.get(name))
            .then(|| self.directory.join(RECORD_FILE))
    }

    /// Whether two contents of `name` hold the same settings.
    pub(super) fn is_same(&self, name: &str, one: &[u8], other: &[u8]) -> bool {
        let file = self.files.iter().find(|file| file.name == name);
        one == other
            || file.is_some_and(|file| {
                file.parse(one)
                    .is_some_and(|one| Some(one) == file.parse(other))
            })
    }

    /// Whether the account, as its files are, allows nothing beyond what this
    /// launch would give it. In doubt it allows more.
    pub(super) fn has_every_limit(&self) -> bool {
        self.files.iter().all(|file| {
            let read = |folder: &Path| read_settings_file(&folder.join(file.name));
            match (read(self.canonical), read(self.directory)) {
                // A launch doesn't write what the home doesn't have.
                (Ok(None), _) => true,
                (Ok(Some((home, _))), Ok(Some((account, _)))) => {
                    let last = self.recorded.settings.get(file.name);
                    file.has_every_limit(&home, &account, last)
                }
                _ => false,
            }
        })
    }

    /// Keeps the account's `name` when it holds a setting that isn't in `next`
    /// and didn't come from the home. `replaced` is the file about to be
    /// replaced and `next` the one that takes its place, so a copy that can't
    /// be made leaves the file where it is.
    pub(super) fn before_replacing(
        &mut self,
        name: &str,
        replaced: &Path,
        next: &Path,
    ) -> Result<(), WriteFailure> {
        let Some(file) = self.files.iter().find(|file| file.name == name) else {
            return Ok(());
        };
        let next = file.read(next)?;
        // What can't be read can't be compared, so it counts as a loss.
        let current = file
            .read(replaced)
            .unwrap_or_else(|_| Settings::from([UNREADABLE.to_string()]));
        let mut lost = &current - &next;
        if let Some(record) = self.outdated_record(name) {
            let _ = std::fs::remove_file(record);
        }
        if let Some(from_home) = self.recorded.settings.get(name) {
            lost = &lost - &single_settings(from_home);
        }
        if lost.is_empty() {
            return Ok(());
        }

        let copies = file.kept_copies(self.directory);
        let kept = file.kept_path(self.directory, copies.last().map(|(kept_at, _)| *kept_at));
        let holds_it = |copy: &Path| file.read(copy).is_ok_and(|copy| lost.is_subset(&copy));
        match copies.iter().rposition(|(_, copy)| holds_it(copy)) {
            Some(newest) if newest + 1 == copies.len() => return Ok(()),
            // Lost again: the copy that has it becomes the newest, so the
            // last few copies always have the last few losses.
            Some(older) => std::fs::rename(&copies[older].1, kept),
            None => self
                .disk
                .check(WriteStep::Keep)
                .and_then(|()| std::fs::hard_link(replaced, &kept))
                .map(|()| self.kept.push((self.directory.join(name), kept))),
        }
        .map_err(WriteFailure::at(WriteStep::Keep))
    }

    /// The launch's files are in place: records what the home had and removes
    /// the oldest copies beyond the last few.
    pub(super) fn finish(mut self) {
        let mut record = Record::default();
        for file in self.files {
            // While the home has no such file, the account keeps the values it
            // had from there, and they are still not the person's.
            let home = self
                .merged_from
                .remove(file.name)
                .or_else(|| self.recorded.settings.get(file.name).cloned())
                .unwrap_or_else(|| unread(&[]));
            record.settings.insert(file.name.to_string(), home);

            let copies = file.kept_copies(self.directory);
            for (_, copy) in copies.iter().rev().skip(KEPT_COPIES) {
                // One that stays is tried again at the next launch.
                let _ = std::fs::remove_file(copy);
            }
        }
        self.record(&record);
        let _ = std::fs::remove_file(self.directory.join(EARLIER_RECORD_FILE));
    }

    /// The launch's files were put back: a copy of one that is in its place
    /// again goes. Where another session has saved since, the copy stays.
    pub(super) fn undo(self) {
        for (path, kept) in &self.kept {
            let identity = |path: &Path| {
                std::fs::symlink_metadata(path)
                    .map(|metadata| (metadata.dev(), metadata.ino()))
                    .ok()
            };
            if identity(path) == identity(kept) {
                let _ = std::fs::remove_file(kept);
            }
        }
        self.record(&self.recorded);
    }

    /// Saves `record`, unless the account has it already. An old one could
    /// pass a person's setting off as the home's, so one that can't be saved
    /// is removed. Without a record the next launch keeps more copies, and
    /// takes the home's value of every setting that both have.
    fn record(&self, record: &Record) {
        let path = self.directory.join(RECORD_FILE);
        if *record == read_record(&path) {
            return;
        }
        if save(&path, record).is_err() {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// The record at `path`, empty when there is none that can be read.
fn read_record(path: &Path) -> Record {
    read_settings_file(path)
        .ok()
        .flatten()
        .and_then(|(content, _)| serde_json::from_slice(&content).ok())
        .unwrap_or_default()
}

/// Forgets that the home had `entries` in a table of its `name`, so that what
/// the account has there from now on counts as its own.
pub(super) fn forget<'a>(
    directory: &Path,
    name: &str,
    table: &str,
    entries: impl Iterator<Item = &'a String>,
) -> Result<(), String> {
    let path = directory.join(RECORD_FILE);
    let mut record = read_record(&path);
    let table = digest(table.as_bytes());
    let table = record
        .settings
        .get_mut(name)
        .and_then(|it| it.get_mut(table));
    let Some(table) = table.and_then(Value::as_object_mut) else {
        return Ok(());
    };
    let before = table.len();
    for entry in entries {
        table.remove(&digest(entry.as_bytes()));
    }
    if table.len() == before {
        return Ok(());
    }
    save(&path, &record)
}

fn save(path: &Path, record: &Record) -> Result<(), String> {
    let record = serde_json::json!(record).to_string();
    let mut transaction = OverlayTransaction::default();
    atomic_replace_regular_file(
        path,
        &mut transaction,
        &mut FaultInjection::default(),
        |file| {
            file.write_all(record.as_bytes())
                .map_err(|error| WriteFailure::at(WriteStep::Stage)(error).into())
        },
        || Ok(()),
    )?;
    transaction.commit()
}
