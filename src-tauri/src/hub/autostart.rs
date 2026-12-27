//! The record an earlier version's phone hub in this app left: that the person
//! turned it on, and the relay it dialed (#1246). The app hosts no hub of its
//! own any more, so nothing writes it. The host task reads it once more, to move
//! that hub's identity to the backend with the relay it used
//! (`dure_phone_hub::app_host`, `Decision::HandOver`). It goes with the
//! handover, once no app from before the move is supported (after 0.3.0).

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The record's own version. A file this build cannot read is treated as no
/// record at all.
const AUTOSTART_VERSION: u16 = 1;

const FILE_NAME: &str = "hub-autostart.json";

/// What the move reads of it. An earlier version also wrote whether the hub
/// turned itself off with its last phone (#2485): that hub's identity moves
/// all the same, so it is not read.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub(crate) struct Autostart {
    pub(crate) hub_autostart_version: u16,
    /// The address the person chose for the hub to advertise.
    pub(crate) address: String,
    /// Set only while the relay was also on.
    #[serde(default)]
    pub(crate) relay_endpoint: Option<String>,
}

#[must_use]
fn path(root: &Path) -> PathBuf {
    root.join(FILE_NAME)
}

/// The record, if there is one this build reads. Every failure reads as none:
/// an identity is moved only from a record that says the hub was on.
#[must_use]
pub(crate) fn load(root: &Path) -> Option<Autostart> {
    let bytes = std::fs::read(path(root)).ok()?;
    let record: Autostart = serde_json::from_slice(&bytes).ok()?;
    if record.hub_autostart_version != AUTOSTART_VERSION || record.address.trim().is_empty() {
        return None;
    }
    Some(record)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_an_earlier_version_wrote_is_read() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            path(root.path()),
            br#"{"hub_autostart_version":1,"address":"100.64.0.1","relay_endpoint":"relay:1","turned_off":true}"#,
        )
        .unwrap();
        assert_eq!(
            load(root.path()),
            Some(Autostart {
                hub_autostart_version: AUTOSTART_VERSION,
                address: "100.64.0.1".to_string(),
                relay_endpoint: Some("relay:1".to_string()),
            })
        );
    }

    /// A record that can't be read is no record: nothing is moved from it.
    #[test]
    fn an_unreadable_record_brings_nothing_back() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(path(root.path()), b"{ not json").unwrap();
        assert_eq!(load(root.path()), None);

        std::fs::write(
            path(root.path()),
            br#"{"hub_autostart_version":2,"address":"100.64.0.1"}"#,
        )
        .unwrap();
        assert_eq!(load(root.path()), None);

        std::fs::write(
            path(root.path()),
            br#"{"hub_autostart_version":1,"address":"   "}"#,
        )
        .unwrap();
        assert_eq!(load(root.path()), None);
    }
}
