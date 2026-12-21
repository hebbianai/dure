//! The person's environment and working folder, for what a program does for
//! the person.
//!
//! A package launcher can change a program's environment and working folder
//! for the program's own libraries: the Linux AppImage's puts the image's
//! folders first in the library, Python and GTK search paths and moves into
//! the image's `usr` folder. Every child inherits that, so without this module
//! a terminal, Host or backend would run against the image's files or stay in
//! a folder that disappears when the app quits. The program records once, at
//! startup, the values that give the person's environment and working folder
//! back. A launch that does the person's work gets them in the child alone;
//! the program keeps its own environment and working folder.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

/// A variable and the person's value for it; `None` removes the variable.
pub type PersonValue = (OsString, Option<OsString>);

static PERSON_VALUES: OnceLock<Vec<PersonValue>> = OnceLock::new();
static PERSON_WORKING_DIRECTORIES: OnceLock<Vec<PathBuf>> = OnceLock::new();

/// Records the values that give the person's environment back. Only the first
/// call counts.
pub fn record(person_values: Vec<PersonValue>) {
    let _ = PERSON_VALUES.set(person_values);
}

/// Records the person's working-folder candidates in preference order (for
/// example `OWD`, then `HOME`). Only the first call counts.
pub fn record_working_directories(directories: Vec<PathBuf>) {
    let _ = PERSON_WORKING_DIRECTORIES.set(directories);
}

/// Gives `command` the person's value of every recorded variable it does not
/// set or remove itself, and the first existing recorded working folder when
/// `command` did not choose one of its own. A program that recorded nothing
/// launches its programs unchanged. Launches take it through
/// [`crate::person_launch::restore`].
pub(crate) fn restore(command: &mut Command) {
    if let Some(person_values) = PERSON_VALUES.get() {
        for (key, value) in person_values {
            if command.get_envs().any(|(own, _)| own == key) {
                continue;
            }
            match value {
                Some(value) => command.env(key, value),
                None => command.env_remove(key),
            };
        }
    }
    if command.get_current_dir().is_none() {
        if let Some(directories) = PERSON_WORKING_DIRECTORIES.get() {
            if let Some(directory) = directories.iter().find(|directory| directory.is_dir()) {
                command.current_dir(directory);
            }
        }
    }
}
