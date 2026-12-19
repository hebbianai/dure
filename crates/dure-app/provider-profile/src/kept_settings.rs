//! Keeps an account's settings file when a launch replaces something in it
//! that Dure didn't write.
//!
//! A provider saves what a person changes in an account's session, such as an
//! MCP server, in that account's own files, and every launch writes those files
//! again from the provider's home. What was changed in the account stays where
//! a file has [`Rules`] for that. The [`SettingsKeeper`] of a launch links a
//! file under a second name right before it is replaced, when a setting would
//! be lost with it. When that fails, the file is not replaced.
//!
//! A kept copy can hold tokens. Nothing here logs or returns a setting, a value
//! or a copy's name, and the record of what Dure wrote holds only digests.

use super::{
    DiskFault, FaultInjection, OverlayTransaction, WriteFailure, WriteStep,
    atomic_replace_regular_file, is_managed_notify,
    own_settings::{self, Merged, Rules, digests},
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
    /// Whose value counts where the account's and the home's differ. Without
    /// them it is always the home's.
    rules: Option<&'static Rules>,
}

pub(super) const CODEX_FILES: &[SettingsFile] = &[
    SettingsFile {
        name: "config.toml",
        strip: strip_codex_config,
        rules: Some(&own_settings::CODEX_CONFIG),
    },
    SettingsFile {
        name: "hooks.json",
        strip: |_| {},
        rules: Some(&own_settings::CODEX_HOOKS),
    },
];
pub(super) const CLAUDE_FILES: &[SettingsFile] = &[
    SettingsFile {
        name: "CLAUDE.md",
        strip: |_| {},
        rules: None,
    },
    SettingsFile {
        name: "settings.json",
        strip: |_| {},
        rules: None,
    },
    SettingsFile {
        name: "settings.local.json",
        strip: |_| {},
        rules: None,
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

    /// What the account's file gets from the home's and its own.
    fn merge(&self, home: &[u8], account: &[u8], last: Option<&Value>) -> Merged {
        self.rules.map_or(Merged::Homes, |rules| {
            if self.is_toml() {
                rules.merge_content::<toml::Value>(home, account, last)
            } else {
                rules.merge_content::<Value>(home, account, last)
            }
        })
    }

    /// Whether the account's content has every limit that [`Self::merge`] would
    /// give it.
    fn has_every_limit(&self, home: &[u8], account: &[u8], last: Option<&Value>) -> bool {
        self.rules.is_some_and(|rules| {
            if self.is_toml() {
                rules.has_every_limit::<toml::Value>(home, account, last)
            } else {
                rules.has_every_limit::<Value>(home, account, last)
            }
        })
    }

    fn is_toml(&self) -> bool {
        Path::new(self.name)
            .extension()
            .is_some_and(|it| it == "toml")
    }

    fn parse(&self, content: &[u8]) -> Option<Value> {
        let content = std::str::from_utf8(content).ok()?;
        match Path::new(self.name).extension()?.to_str()? {
            "toml" => toml::from_str(content).ok(),
            "json" => serde_json::from_str(content).ok(),
            _ => None,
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

/// What two [`digests`] have in common.
fn common(one: &Value, other: &Value) -> Value {
    if let (Value::Array(one), Value::Array(other)) = (one, other) {
        let both = one.iter().filter(|entry| other.contains(entry));
        return both.cloned().collect();
    }
    let (Value::Object(one), Value::Object(other)) = (one, other) else {
        return if one == other {
            one.clone()
        } else {
            unread(&[])
        };
    };
    let common = one.iter().filter_map(|(name, value)| {
        let value = common(value, other.get(name)?);
        Some((name.clone(), value))
    });
    Value::Object(common.collect())
}

pub(super) fn digest(content: &[u8]) -> String {
    format!("{:x}", Sha256::digest(content))
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
struct Record {
    /// What the home had, by file, as [`digests`].
    settings: BTreeMap<String, Value>,
    /// Each of the home's files as a whole, so that any change shows, one that
    /// [`SettingsFile::strip`] takes out too.
    home: BTreeMap<String, String>,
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
    /// The home's files when this launch began, none when one can't be read.
    home: Option<BTreeMap<String, String>>,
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
            home: whole_files(files, canonical),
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
        account: &[u8],
    ) -> Result<Vec<u8>, String> {
        let Some(file) = self.files.iter().find(|file| file.name == name) else {
            return Ok(home.to_vec());
        };
        let last = self.recorded.settings.get(name);
        let (content, from) = match file.merge(home, account, last) {
            Merged::From(content, from) => (content, from),
            Merged::Unreadable if file.is_toml() => {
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

    /// Whether the home's files are the ones the last launch wrote from. One
    /// the home doesn't have is none a launch writes. In doubt they are not.
    fn is_home_unchanged(&self) -> bool {
        let recorded = |(name, content)| self.recorded.home.get(name) == Some(content);
        self.home
            .as_ref()
            .is_some_and(|home| home.iter().all(recorded))
    }

    /// Whether the account, as its files are, allows nothing beyond what this
    /// launch would give it. Where nobody can tell a limit, the home's file
    /// must be the one the last launch wrote from. In doubt it allows more.
    pub(super) fn has_every_limit(&self) -> bool {
        let Some(home) = &self.home else {
            return false;
        };
        let files = self.files.iter();
        files
            .filter_map(|file| Some((file, home.get(file.name)?)))
            .all(|(file, whole)| {
                let read = |folder: &Path| {
                    let (content, _) = read_settings_file(&folder.join(file.name)).ok()??;
                    Some(content)
                };
                if file.rules.is_none() {
                    return self.recorded.home.get(file.name) == Some(whole);
                }
                // The account's own value can be a looser one, so its file is
                // looked at whatever the home has.
                read(self.canonical)
                    .zip(read(self.directory))
                    .is_some_and(|(home, account)| {
                        let last = self.recorded.settings.get(file.name);
                        file.has_every_limit(&home, &account, last)
                    })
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
        let recorded = self.recorded.settings.get(name);
        let from_home = recorded.map(single_settings);
        let is_missing = from_home.as_ref().is_some_and(|it| !it.is_subset(&next));
        let is_outdated = if file.rules.is_none() {
            is_missing || !self.is_home_unchanged()
        } else {
            self.outdated_record(name).is_some()
        };
        if is_outdated {
            let _ = std::fs::remove_file(self.directory.join(RECORD_FILE));
        }
        if let Some(from_home) = &from_home {
            lost = &lost - from_home;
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
        // One that changed meanwhile may not be what was written.
        if let Some(home) = &self.home
            && whole_files(self.files, self.canonical).as_ref() == Some(home)
        {
            record.home = home.clone();
        }
        for file in self.files {
            let home = self.merged_from.remove(file.name).or_else(|| {
                let digests = |path: &Path| {
                    let (content, _) = read_settings_file(path).ok()??;
                    Some(file.digests(&content))
                };
                // A merged file says above what it was merged from.
                let home = file
                    .rules
                    .is_none()
                    .then(|| digests(&self.canonical.join(file.name)));
                let published = digests(&self.directory.join(file.name));
                Some(common(&published?, &home??))
            });
            // While the home has no such file, the account keeps the values it
            // had from there, and they are still not the person's.
            let home = home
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

/// The digest of each of `files` in `folder` as a whole, without those that
/// are not there. None when one can't be read.
fn whole_files(files: &[SettingsFile], folder: &Path) -> Option<BTreeMap<String, String>> {
    let mut whole = BTreeMap::new();
    for file in files {
        if let Some((content, _)) = read_settings_file(&folder.join(file.name)).ok()? {
            whole.insert(file.name.to_string(), digest(&content));
        }
    }
    Some(whole)
}

/// The record at `path`, empty when there is none that can be read.
fn read_record(path: &Path) -> Record {
    read_settings_file(path)
        .ok()
        .flatten()
        .and_then(|(content, _)| serde_json::from_slice(&content).ok())
        .unwrap_or_default()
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
