//! A small record this app keeps of its phone connection: one JSON file,
//! readable by its owner alone, which each change replaces whole.

use serde::{de::DeserializeOwned, Serialize};
use std::io::{Read as _, Write as _};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// The most a record may hold.
pub(super) const MOST_BYTES: u64 = 256 * 1024;

/// Each change reads the file and writes it again.
static CHANGES: Mutex<()> = Mutex::new(());

pub(super) struct Kept<T> {
    path: PathBuf,
    /// What it holds, as an error names it.
    what: &'static str,
    /// What the file stands for once it can't be read as a record.
    damaged: fn() -> T,
    holds: PhantomData<fn() -> T>,
}

impl<T: Clone + Default + DeserializeOwned + PartialEq + Serialize> Kept<T> {
    pub(super) fn new(directory: &Path, file: &str, what: &'static str) -> Self {
        Self {
            path: directory.join(file),
            what,
            damaged: T::default,
            holds: PhantomData,
        }
    }

    /// A record whose loss counts: `damaged` says so in its place.
    pub(super) fn or_damaged(self, damaged: fn() -> T) -> Self {
        Self { damaged, ..self }
    }

    pub(super) fn read(&self) -> Result<T, String> {
        let mut bytes = Vec::new();
        match std::fs::File::open(&self.path) {
            Ok(file) => file.take(MOST_BYTES + 1).read_to_end(&mut bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
            Err(error) => Err(error),
        }
        .map_err(|error| format!("Could not read {}: {error}", self.what))?;
        if bytes.len() as u64 > MOST_BYTES {
            return Err(format!("Could not read {}: too large", self.what));
        }
        // The phone connection goes on without a record that is no longer one.
        Ok(serde_json::from_slice(&bytes)
            .inspect_err(|error| eprintln!("[hub] Unreadable: {}: {error}", self.what))
            .unwrap_or_else(|_| (self.damaged)()))
    }

    pub(super) fn change(&self, change: impl FnOnce(&mut T)) -> Result<(), String> {
        let _one_at_a_time = CHANGES.lock().unwrap_or_else(PoisonError::into_inner);
        let before = self.read()?;
        let mut after = before.clone();
        change(&mut after);
        if after == before {
            return Ok(());
        }
        self.save(&after)
            .map_err(|error| format!("Could not save {}: {error}", self.what))
    }

    fn save(&self, kept: &T) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(kept)?;
        if bytes.len() as u64 > MOST_BYTES {
            return Err(std::io::Error::other("too large"));
        }
        let directory = self.path.parent().unwrap_or(Path::new("."));
        // Its mode is 0600, which the file keeps.
        let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
        temporary.write_all(&bytes)?;
        temporary.as_file().sync_all()?;
        temporary.persist(&self.path).map_err(|error| error.error)?;
        Ok(())
    }
}
