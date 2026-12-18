//! How this hub reaches the sidebar's remote boxes once its screen is gone
//! (#1246): what the screen last told of them, in memory and in [`FILE`].
//!
//! It holds addresses, accounts and key paths, and never a secret
//! (`dure_phone_hub::box_access`). So it lives apart from the kept sidebar
//! (`kept_layout.rs`), which phones' catalogs are made of, and only while the
//! person keeps the phone hub on:
//!
//! - each sidebar the screen publishes replaces it whole, in memory at once, so
//!   a box that is gone or that moved is never reached by what was told before;
//! - turning the hub off clears it and deletes the file, and nothing is kept
//!   until it is on again;
//! - starting over deletes the file before the broken home is set aside, where
//!   nothing would.
//!
//! Every change is made under one lock, the file with it, so no write can bring
//! back what was deleted. The screen tells a change of it rarely: only then
//! does what publishes wait on the disk.

use crate::{ControlPlaneError, private_record};
use dure_phone_hub::box_access::{self, BoxAccess};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The file's name in the hub's home.
pub(crate) const FILE: &str = "box-access.json";
/// How the temporary files it is replaced through begin (`private_record`).
const TEMPORARY_PREFIX: &str = "box-access.tmp-";
const VERSION: u16 = 1;
/// The largest file read: the screen tells it in one control message.
const MAX_FILE_BYTES: u64 = dure_phone_hub::screen_link::wire::MAX_CONTROL_BYTES as u64;

#[derive(Deserialize, Serialize)]
struct KeptFile {
    box_access_version: u16,
    #[serde(deserialize_with = "box_access::readable")]
    boxes: Vec<BoxAccess>,
}

/// Whether the hub is on, as its home says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Switch {
    /// The person keeps it on.
    On,
    /// It is off, or there is no home to keep anything in.
    Off,
    /// The home can't be read, so neither is known. Nothing is taken, and the
    /// file stays as it is until the home can be read again.
    Unknown,
}

pub(super) struct KeptBoxes {
    directory: PathBuf,
    state: Mutex<State>,
}

struct State {
    switch: Switch,
    boxes: Vec<BoxAccess>,
    /// Whether the file says what `boxes` does.
    written: bool,
    /// Whether the file could not be deleted, and that was said.
    stuck: bool,
}

impl KeptBoxes {
    /// For the hub's home at `directory`. It reads nothing until it hears
    /// whether the hub is on.
    pub(super) fn new(directory: &Path) -> Self {
        Self {
            directory: directory.to_path_buf(),
            state: Mutex::new(State {
                switch: Switch::Unknown,
                boxes: Vec::new(),
                written: false,
                stuck: false,
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn path(&self) -> PathBuf {
        self.directory.join(FILE)
    }

    /// The hub's home says `switch` now. Off fails while the file can't be
    /// deleted, and tries again each time it is said.
    pub(super) fn follow(&self, switch: Switch) -> Result<(), ControlPlaneError> {
        let mut state = self.state();
        let before = std::mem::replace(&mut state.switch, switch);
        match switch {
            Switch::On if before == Switch::On => Ok(()),
            Switch::On => {
                // What the host before this one kept. One that can't be read
                // is replaced by what the screen tells next.
                let kept = read(&self.path()).inspect_err(|error| {
                    eprintln!("[phone-hub] Could not read how servers are reached: {error}");
                });
                state.written = kept.is_ok();
                state.boxes = kept.unwrap_or_default();
                Ok(())
            }
            Switch::Unknown => {
                state.boxes.clear();
                state.written = false;
                Ok(())
            }
            Switch::Off => self.forget(&mut state),
        }
    }

    /// [`Self::follow`], for a caller that has nobody to tell of a failure.
    pub(super) fn follow_or_say(&self, switch: Switch) {
        if let Err(error) = self.follow(switch) {
            let mut state = self.state();
            if !std::mem::replace(&mut state.stuck, true) {
                eprintln!("[phone-hub] Could not delete how servers are reached: {error}");
            }
        }
    }

    /// The screen published a sidebar whose remote boxes are reached by
    /// `boxes`: they are all there is from now on.
    pub(super) fn publish(&self, boxes: Vec<BoxAccess>) {
        let mut state = self.state();
        if state.switch != Switch::On || (state.written && state.boxes == boxes) {
            return;
        }
        state.boxes = boxes;
        let kept = if state.boxes.is_empty() {
            self.delete()
        } else {
            write(&self.path(), &state.boxes)
        };
        state.written = kept.is_ok();
        if let Err(error) = kept {
            eprintln!("[phone-hub] Could not keep how servers are reached: {error}");
            // The file says what was true before. The next host must not go by
            // that, so it finds none.
            let _ = self.delete();
        }
    }

    fn forget(&self, state: &mut State) -> Result<(), ControlPlaneError> {
        state.boxes.clear();
        state.written = false;
        self.delete()?;
        state.stuck = false;
        Ok(())
    }

    /// Deletes the file, and what a crash left of one being written. A home
    /// that is a link is another hub's, and so is what is in it.
    fn delete(&self) -> Result<(), ControlPlaneError> {
        if fs::symlink_metadata(&self.directory).is_ok_and(|home| home.is_symlink()) {
            return Ok(());
        }
        let entries = match fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let mut deleted = false;
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == FILE || name.starts_with(TEMPORARY_PREFIX) {
                fs::remove_file(entry.path())?;
                deleted = true;
            }
        }
        if deleted {
            fs::File::open(&self.directory)?.sync_all()?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn boxes(&self) -> Vec<BoxAccess> {
        self.state().boxes.clone()
    }
}

/// What the file keeps: nothing without one. An error never carries what the
/// file holds.
fn read(path: &Path) -> Result<Vec<BoxAccess>, ControlPlaneError> {
    let Some(bytes) = private_record::read_bounded(path, MAX_FILE_BYTES)? else {
        return Ok(Vec::new());
    };
    let file: KeptFile = serde_json::from_slice(&bytes)
        .map_err(|_| ControlPlaneError::Invalid("the record is not readable"))?;
    if file.box_access_version != VERSION {
        return Err(ControlPlaneError::Invalid("the record has another version"));
    }
    Ok(file.boxes)
}

fn write(path: &Path, boxes: &[BoxAccess]) -> Result<(), ControlPlaneError> {
    private_record::write(
        path,
        &KeptFile {
            box_access_version: VERSION,
            boxes: boxes.to_vec(),
        },
    )
}

#[cfg(test)]
#[path = "kept_boxes_tests.rs"]
mod tests;
