//! The Hosts a phone reaches by itself (#2247): it is paired with the phone
//! hub each of them runs, and may take its alerts there.
//!
//! A computer alerts the phone for the agents it lists on those Hosts too, so
//! each alert would come twice. The phone tells the computer which of its
//! boxes it holds, and the computer then leaves out an alert that the Host
//! says this phone already has from it. By the same list the computer knows
//! which of a Host's phones this one is.
//!
//! # It only ever leaves out a second copy
//!
//! The list is the phone's word about itself, and it silences nothing alone:
//! the computer still asks the Host about each alert, and sends its own when
//! the Host did not send one, or does not say in time. So a list that is out
//! of date costs a duplicate, never an alert. Nor does a Host the phone takes no
//! alerts from: it says that it sent none.

use crate::frame::{self, FrameError, MAX_HELLO_BYTES};
use serde::{Deserialize, Serialize};
use std::io::Read;

/// The version this build speaks.
pub const HUB_HELD_HOSTS_VERSION: u16 = 1;

/// One Host the phone reaches by itself.
///
/// Both names are the computer's to match, and neither opens anything. A
/// reader ignores a field it does not know.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HeldHost {
    /// The Host as this computer names it
    /// ([`crate::catalog::HubBox::box_id`]).
    pub box_id: String,
    /// The phone's device id at the Host's own hub.
    pub device_id: String,
}

impl HeldHost {
    /// Whether a computer keeps it: a box a catalog could name, and the shape
    /// of a device id.
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        crate::catalog::is_box_id(&self.box_id) && crate::redemption::is_device_id(&self.device_id)
    }
}

/// What became of the phone's list.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubHeldHostsResult {
    pub hub_held_hosts_version: u16,
    /// The computer keeps the list from now on. Asking again is always safe.
    pub saved: bool,
}

impl HubHeldHostsResult {
    #[must_use]
    pub fn of(saved: bool) -> Self {
        Self {
            hub_held_hosts_version: HUB_HELD_HOSTS_VERSION,
            saved,
        }
    }
}

/// Hub side: one answer as a frame.
///
/// # Errors
/// When serialization fails.
pub fn encode(result: &HubHeldHostsResult) -> Result<Vec<u8>, FrameError> {
    frame::encode(result, MAX_HELLO_BYTES)
}

/// Phone side: read the answer. One of another version is refused.
///
/// # Errors
/// When the frame is broken, or its document is not this version's.
pub fn read<R: Read>(reader: &mut R) -> Result<HubHeldHostsResult, FrameError> {
    let payload = frame::read_bytes(reader, MAX_HELLO_BYTES)?;
    serde_json::from_slice::<HubHeldHostsResult>(&payload)
        .ok()
        .filter(|result| result.hub_held_hosts_version == HUB_HELD_HOSTS_VERSION)
        .ok_or(FrameError::Malformed(
            "Could not read the held Hosts answer",
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(box_id: &str, device_id: &str) -> HeldHost {
        HeldHost {
            box_id: box_id.into(),
            device_id: device_id.into(),
        }
    }

    #[test]
    fn the_answer_round_trips_and_another_version_is_refused() {
        for saved in [true, false] {
            let framed = encode(&HubHeldHostsResult::of(saved)).unwrap();
            let read = read(&mut framed.as_slice()).unwrap();
            assert_eq!(read, HubHeldHostsResult::of(saved));
        }
        let answered = |version: u16| {
            let answer = serde_json::json!({
                "hub_held_hosts_version": version, "saved": true, "kept": 2,
            });
            let framed = frame::encode(&answer, MAX_HELLO_BYTES).unwrap();
            read(&mut framed.as_slice())
        };
        // A field a newer computer adds is ignored.
        assert_eq!(answered(1).unwrap(), HubHeldHostsResult::of(true));
        assert!(answered(2).is_err());
    }

    #[test]
    fn only_a_box_and_a_device_id_make_a_held_host() {
        assert!(held("ssh:build-box", "device_0123456789abcdef").is_well_formed());
        for (box_id, device_id) in [
            ("", "device_1"),
            ("ssh:build-box", ""),
            ("ssh:build-box", "device 1"),
            ("ssh:build-box", &"d".repeat(65)),
            (&"b".repeat(2049), "device_1"),
        ] {
            assert!(!held(box_id, device_id).is_well_formed(), "{device_id:?}");
        }
    }
}
