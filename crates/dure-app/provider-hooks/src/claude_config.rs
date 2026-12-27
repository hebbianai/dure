//! Claude Code's global config (`$CLAUDE_CONFIG_DIR/.claude.json`, or
//! `~/.claude.json` without one; the older `.config.json` in the config
//! folder, where it is there and not empty, goes before either), where it records what a person answered and
//! who signed in. Read only, with a bounded read of a file its owner is
//! checked for.

use std::ffi::OsString;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use serde_json::Value;

/// The environment a provider starts with, by variable name.
pub type Environment<'a> = &'a dyn Fn(&str) -> Option<OsString>;

/// The variable that names Claude Code's config folder.
pub(crate) const CONFIG_FOLDER: &str = "CLAUDE_CONFIG_DIR";

/// The largest global config read; Claude Code's own stays far below it.
pub(crate) const MAX_CONFIG_BYTES: u64 = 16 * 1024 * 1024;

/// What is at the config's place.
pub(crate) enum Document {
    Read(Value),
    /// The provider has written none yet.
    Absent,
    /// Something is there that cannot be read as this user's config.
    Unreadable,
}

/// Claude Code's global config for the account its environment selects: in
/// its config folder, or else in the home folder it resolves.
pub(crate) fn global_config(environment: Environment<'_>) -> Option<PathBuf> {
    #[cfg(windows)]
    const HOME_VARIABLES: [&str; 2] = ["USERPROFILE", "HOME"];
    #[cfg(not(windows))]
    const HOME_VARIABLES: [&str; 1] = ["HOME"];
    let directory = |name: &str| environment(name).filter(|value| !value.is_empty());
    let (folder, beside) = match directory(CONFIG_FOLDER).map(PathBuf::from) {
        Some(folder) => (folder.clone(), folder),
        None => {
            let home = HOME_VARIABLES.iter().find_map(|name| directory(name))?;
            (Path::new(&home).join(".claude"), PathBuf::from(home))
        }
    };
    let older = folder.join(".config.json");
    let in_use = fs::metadata(&older).is_ok_and(|metadata| metadata.len() > 0);
    Some(if in_use {
        older
    } else {
        beside.join(".claude.json")
    })
}

/// The document at `path`, which must belong to `owner`, the user the provider
/// runs as, where the platform has one.
pub(crate) fn read(path: &Path, owner: Option<u32>) -> Document {
    match read_owned_document(path, owner) {
        Some(document) => Document::Read(document),
        None if is_absent(path) => Document::Absent,
        None => Document::Unreadable,
    }
}

pub(crate) fn is_absent(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == ErrorKind::NotFound)
}

pub(crate) fn owned_by(metadata: &fs::Metadata, owner: Option<u32>) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        owner.is_none_or(|owner| metadata.uid() == owner)
    }
    #[cfg(not(unix))]
    {
        let _ = (metadata, owner);
        true
    }
}

/// The JSON document at `path`, when it is a regular file of at most
/// `MAX_CONFIG_BYTES` owned by `owner`. A link, another user's file, an
/// oversized or unparsable one reads as nothing.
fn read_owned_document(path: &Path, owner: Option<u32>) -> Option<Value> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.file_type().is_file() || metadata.len() > MAX_CONFIG_BYTES {
        return None;
    }
    if !owned_by(&metadata, owner) {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    // What was opened is the file checked above, not a link put in its place
    // since.
    let opened = file.metadata().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (opened.dev(), opened.ino()) != (metadata.dev(), metadata.ino()) {
            return None;
        }
    }
    if !opened.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if u64::try_from(bytes.len()).ok()? > MAX_CONFIG_BYTES {
        return None;
    }
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(Value::is_object)
}
