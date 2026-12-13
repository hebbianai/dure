//! The one-time codes whose SSH invite may have let someone in (#1407).
//!
//! A code's QR also holds an SSH invite, which works without the code. Whoever
//! uses only the invite has keys on the person's servers and is on no device
//! list. So a code is written down here before its invite starts, and stays
//! until a phone has redeemed it or its keys are gone from every server. What
//! is left when the app quits, the next start takes back.
//!
//! An id only names a device. Nothing here opens anything.

use serde::{Deserialize, Serialize};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

const FILE: &str = "hub-open-codes.json";

/// Each change reads the list and writes it again.
static CHANGES: Mutex<()> = Mutex::new(());

pub(super) struct OpenCodes(PathBuf);

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    device_ids: Vec<String>,
}

impl OpenCodes {
    pub(super) fn new(directory: &Path) -> Self {
        Self(directory.join(FILE))
    }

    /// The devices the codes were drawn for, the oldest first.
    pub(super) fn all(&self) -> Result<Vec<String>, String> {
        let bytes = match std::fs::read(&self.0) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(format!("Could not read the open pairing codes: {error}")),
        };
        // Pairing goes on without a list that is no longer one.
        Ok(serde_json::from_slice::<Listed>(&bytes)
            .inspect_err(|error| eprintln!("[hub] The open pairing codes are not a list: {error}"))
            .unwrap_or_default()
            .device_ids)
    }

    pub(super) fn add(&self, device_id: &str) -> Result<(), String> {
        self.change(|ids| {
            if !ids.iter().any(|id| id == device_id) {
                ids.push(device_id.to_string());
            }
        })
    }

    pub(super) fn remove(&self, device_id: &str) -> Result<(), String> {
        self.change(|ids| ids.retain(|id| id != device_id))
    }

    fn change(&self, change: impl FnOnce(&mut Vec<String>)) -> Result<(), String> {
        let _one_at_a_time = CHANGES.lock().unwrap_or_else(PoisonError::into_inner);
        let before = self.all()?;
        let mut device_ids = before.clone();
        change(&mut device_ids);
        if device_ids == before {
            return Ok(());
        }
        self.save(&Listed { device_ids })
            .map_err(|error| format!("Could not save the open pairing codes: {error}"))
    }

    fn save(&self, listed: &Listed) -> std::io::Result<()> {
        let directory = self.0.parent().unwrap_or(Path::new("."));
        let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
        temporary.write_all(&serde_json::to_vec_pretty(listed)?)?;
        temporary.as_file().sync_all()?;
        temporary.persist(&self.0).map_err(|error| error.error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_stays_until_it_is_settled_also_for_the_next_start() {
        let home = tempfile::tempdir().unwrap();
        let codes = OpenCodes::new(home.path());
        assert_eq!(codes.all().unwrap(), Vec::<String>::new());
        codes.remove("device_a").unwrap();
        assert!(!home.path().join(FILE).exists(), "nothing to write down");

        codes.add("device_a").unwrap();
        codes.add("device_b").unwrap();
        codes.add("device_a").unwrap();
        assert_eq!(
            OpenCodes::new(home.path()).all().unwrap(),
            ["device_a", "device_b"]
        );

        codes.remove("device_a").unwrap();
        assert_eq!(codes.all().unwrap(), ["device_b"]);
    }

    /// No invite starts for a code that could not be written down, so this has
    /// to say so.
    #[test]
    fn a_code_that_cannot_be_written_down_is_an_error() {
        let home = tempfile::tempdir().unwrap();
        assert!(OpenCodes::new(&home.path().join("gone")).add("device_a").is_err());
    }

    #[test]
    fn a_broken_list_does_not_end_pairing() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join(FILE), "{").unwrap();
        let codes = OpenCodes::new(home.path());
        codes.add("device_a").unwrap();
        assert_eq!(codes.all().unwrap(), ["device_a"]);
    }
}
