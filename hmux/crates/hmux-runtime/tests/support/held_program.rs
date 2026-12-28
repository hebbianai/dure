//! Programs that run until the test lets them go, never for a fixed time.

#[path = "held_shell.rs"]
mod held_shell;

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

/// Keeps the programs of one state folder running, however slow the machine,
/// until the test lets them go. They also end when this is dropped, so a test
/// that panics leaves none behind, even when it keeps its state folder.
pub struct HeldPrograms {
    state: PathBuf,
}

impl HeldPrograms {
    pub fn new(state: &Path) -> Self {
        let programs = Self {
            state: state.to_path_buf(),
        };
        programs.hold();
        programs
    }

    /// Holds the programs that start from now on, after a `let_go`.
    pub fn hold(&self) {
        fs::write(self.hold_file(), b"1").unwrap();
    }

    /// Ends the running programs. One started before the next `hold` ends at
    /// once.
    pub fn let_go(&self) {
        fs::remove_file(self.hold_file()).unwrap();
    }

    /// The state folder these programs are started with.
    pub fn state(&self) -> &Path {
        &self.state
    }

    /// The file whose removal ends the programs.
    pub fn hold_file(&self) -> PathBuf {
        hold_file(&self.state)
    }

    /// A shell program that runs `first` and is then held like the others.
    pub fn shell(&self, first: &str, arguments: &[&Path]) -> Vec<String> {
        held_shell::held_shell(&self.hold_file(), first, arguments)
    }
}

impl Drop for HeldPrograms {
    /// Never asserts: it may run while a failing test unwinds.
    fn drop(&mut self) {
        let _ = fs::remove_file(self.hold_file());
    }
}

fn hold_file(state: &Path) -> PathBuf {
    state.join("hold-open")
}

/// What a program held by the `HeldPrograms` of `state` does: it returns once
/// it is let go, and at once when nothing holds it.
pub fn run_until_let_go(state: &Path) {
    let hold = hold_file(state);
    while hold.try_exists().unwrap() {
        thread::sleep(Duration::from_millis(10));
    }
}
