//! The person's environment, for what a program does for the person.
//!
//! A package launcher can change a program's environment for the program's
//! own libraries: the Linux AppImage's puts the image's folders first in the
//! library, Python and GTK search paths. Every child inherits that, so without
//! this module a terminal or an agent would run the person's programs against
//! the image's files. The program records once, at startup, the values that
//! give the person's environment back. A launch that does the person's work
//! gets them in the child alone; the program keeps its own environment.

use std::ffi::OsString;
use std::process::Command;
use std::sync::OnceLock;

/// A variable and the person's value for it; `None` removes the variable.
pub type PersonValue = (OsString, Option<OsString>);

static PERSON_VALUES: OnceLock<Vec<PersonValue>> = OnceLock::new();

/// Records the values that give the person's environment back. Only the first
/// call counts.
pub fn record(person_values: Vec<PersonValue>) {
    let _ = PERSON_VALUES.set(person_values);
}

/// Gives `command` the person's value of every recorded variable it does not
/// set or remove itself. A program that recorded nothing launches its programs
/// unchanged. Call it only for a command that inherits this process's
/// environment.
pub fn restore(command: &mut Command) {
    let Some(person_values) = PERSON_VALUES.get() else {
        return;
    };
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
