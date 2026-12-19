//! The one-time codes whose SSH invite may have let someone in (#1407).
//!
//! A code's QR also holds an SSH invite, which works without the code. Whoever
//! uses only the invite has keys on the person's servers and is on no device
//! list. So a code is written down here before its invite starts, and stays
//! until a phone has redeemed it or its keys are gone from every server. What
//! is left when the app quits, the next start takes back.
//!
//! An id only names a device. Nothing here opens anything.

use super::kept::Kept;
use serde::{Deserialize, Serialize};
use std::path::Path;

const FILE: &str = "hub-open-codes.json";

pub(super) struct OpenCodes(Kept<Listed>);

#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    device_ids: Vec<String>,
}

impl OpenCodes {
    pub(super) fn new(directory: &Path) -> Self {
        Self(Kept::new(directory, FILE, "the open pairing codes"))
    }

    /// The devices the codes were drawn for, the oldest first.
    pub(super) fn all(&self) -> Result<Vec<String>, String> {
        self.0.read().map(|listed| listed.device_ids)
    }

    pub(super) fn add(&self, device_id: &str) -> Result<(), String> {
        self.0.change(|Listed { device_ids }| {
            if !device_ids.iter().any(|id| id == device_id) {
                device_ids.push(device_id.to_string());
            }
        })
    }

    pub(super) fn remove(&self, device_id: &str) -> Result<(), String> {
        self.0
            .change(|Listed { device_ids }| device_ids.retain(|id| id != device_id))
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
