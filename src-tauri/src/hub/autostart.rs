//! What the person turned on, so a restart does not quietly undo it.
//!
//! The hub listens on the network, so it starts only when somebody asks — and
//! that has always been true of *starting* it. What was missing is that the
//! asking did not survive the process: every app restart left a paired phone
//! talking to a computer that, from its side, had simply gone offline. Nothing
//! on either screen said why, because from the laptop's point of view nothing
//! had failed.
//!
//! So this records the choice, not whether the hub runs. It is written when
//! somebody turns the hub on, by pairing a phone, which is the whole reason it can
//! be replayed without asking again: replaying it opens nothing the person did not
//! already open. Removing the last phone is the choice to turn it off again.
//!
//! The relay endpoint rides along for the same reason. A hub that comes back
//! without its relay registration is reachable on the desk and nowhere else,
//! and "my phone works at home but not outside" is a worse failure than the one
//! this file exists to remove.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The record's own version. A file this build cannot read is treated as no
/// record at all — a hub that fails to come back is recoverable with one press;
/// one that comes back from a misread file is not explainable at all.
const AUTOSTART_VERSION: u16 = 1;

const FILE_NAME: &str = "hub-autostart.json";

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub(crate) struct Autostart {
    pub(crate) hub_autostart_version: u16,
    /// The address the person chose for the hub to advertise.
    pub(crate) address: String,
    /// Set only while the relay was also on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) relay_endpoint: Option<String>,
    /// The hub turned itself off, with the last phone (#2485). A device list
    /// that can't be read then keeps nothing on. A phone that pairs ends it, and
    /// so does a code that is drawn, since its phone is seen only when it ends.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) turned_off: bool,
}

#[must_use]
pub(crate) fn path(root: &Path) -> PathBuf {
    root.join(FILE_NAME)
}

/// What to bring back, if anything.
///
/// Every failure reads as "nothing to bring back". A hub that stays off is one
/// press away; a hub started from a file this build could not parse is a
/// listening socket nobody asked for.
#[must_use]
pub(crate) fn load(root: &Path) -> Option<Autostart> {
    let bytes = std::fs::read(path(root)).ok()?;
    let record: Autostart = serde_json::from_slice(&bytes).ok()?;
    if record.hub_autostart_version != AUTOSTART_VERSION || record.address.trim().is_empty() {
        return None;
    }
    Some(record)
}

/// Remember that the hub is on, at this address.
///
/// Keeps whatever relay endpoint was already recorded: turning the hub on again
/// is not a statement about the relay.
pub(crate) fn remember_hub(root: &Path, address: &str) -> std::io::Result<()> {
    let previous = load(root);
    write(
        root,
        &Autostart {
            hub_autostart_version: AUTOSTART_VERSION,
            address: address.to_string(),
            turned_off: previous.as_ref().is_some_and(|record| record.turned_off),
            relay_endpoint: previous.and_then(|record| record.relay_endpoint),
        },
    )
}

/// Remember whether the hub turned itself off with its last phone.
pub(crate) fn remember_turned_off(root: &Path, turned_off: bool) -> std::io::Result<()> {
    match load(root) {
        Some(record) if record.turned_off != turned_off => write(
            root,
            &Autostart {
                turned_off,
                ..record
            },
        ),
        _ => Ok(()),
    }
}

/// Remember that the relay is registered, at this endpoint.
///
/// Does nothing when the hub itself is not recorded: the relay cannot be the
/// only thing remembered, because it can only be started after the hub.
pub(crate) fn remember_relay(root: &Path, endpoint: &str) -> std::io::Result<()> {
    let Some(record) = load(root) else {
        return Ok(());
    };
    write(
        root,
        &Autostart {
            relay_endpoint: Some(endpoint.to_string()),
            ..record
        },
    )
}

fn write(root: &Path, record: &Autostart) -> std::io::Result<()> {
    // Whole or not at all: without it the hub does not come back for its phones.
    let mut temporary = tempfile::NamedTempFile::new_in(root)?;
    temporary.write_all(&serde_json::to_vec_pretty(record)?)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path(root)).map_err(|error| error.error)?;
    Ok(())
}

/// The address to bring the hub back on.
///
/// The recorded one when this machine still has it, and otherwise the best one
/// it has now. A remembered address can simply stop existing — a different
/// Wi-Fi, a VPN that was not up yet at login — and refusing to start there
/// would turn "always on" into "on until the network changes", which is the
/// failure this whole record exists to remove.
///
/// Substituting is safe because the address is only where the hub *listens*.
/// The phone finds it through the relay or through what the pairing QR gave it;
/// nothing about trust or identity is carried here — the certificate and the
/// device tokens are unchanged.
#[must_use]
pub(crate) fn address_to_resume(
    recorded: &str,
    available: &[crate::mobile_pairing::NetworkChoice],
) -> Option<String> {
    if available.iter().any(|choice| choice.address == recorded) {
        return Some(recorded.to_string());
    }
    // `network_choices` already puts tailnet addresses first, and those are the
    // ones that survive a move between networks — exactly what a hub that is
    // meant to stay on should prefer.
    available.first().map(|choice| choice.address.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hub_that_was_turned_on_is_remembered() {
        let root = tempfile::tempdir().unwrap();

        remember_hub(root.path(), "100.64.0.1").unwrap();

        assert_eq!(
            load(root.path()),
            Some(Autostart {
                hub_autostart_version: AUTOSTART_VERSION,
                address: "100.64.0.1".to_string(),
                relay_endpoint: None,
                turned_off: false,
            })
        );
    }

    /// Turning the hub on begins a pairing, which may fail, so only a phone or a
    /// code ends that it turned itself off.
    #[test]
    fn a_hub_that_turned_itself_off_is_remembered_until_a_phone_pairs() {
        let root = tempfile::tempdir().unwrap();
        remember_turned_off(root.path(), true).unwrap();
        assert_eq!(load(root.path()), None, "there was no hub to turn off");
        remember_hub(root.path(), "192.168.0.2").unwrap();
        let on = std::fs::read_to_string(path(root.path())).unwrap();
        assert!(!on.contains("turned_off"), "as an older app writes it");
        remember_turned_off(root.path(), true).unwrap();
        remember_hub(root.path(), "192.168.0.3").unwrap();
        remember_relay(root.path(), "relay:1").unwrap();
        assert!(load(root.path()).unwrap().turned_off);
        remember_turned_off(root.path(), false).unwrap();
        let record = load(root.path()).unwrap();
        assert!(!record.turned_off);
        assert_eq!(record.relay_endpoint.as_deref(), Some("relay:1"));
    }

    /// 허브 없이 릴레이만 기억되는 상태는 만들 수 없다.
    #[test]
    fn the_relay_alone_is_not_a_record() {
        let root = tempfile::tempdir().unwrap();

        remember_relay(root.path(), "relay.example:8787").unwrap();

        assert_eq!(load(root.path()), None);
    }

    fn choice(address: &str, tailnet: bool) -> crate::mobile_pairing::NetworkChoice {
        crate::mobile_pairing::NetworkChoice {
            address: address.to_string(),
            interface: if tailnet { "utun4" } else { "en0" }.to_string(),
            tailnet,
        }
    }

    #[test]
    fn the_recorded_address_wins_while_it_still_exists() {
        let available = [choice("100.64.0.1", true), choice("192.168.0.5", false)];

        assert_eq!(
            address_to_resume("192.168.0.5", &available),
            Some("192.168.0.5".to_string())
        );
    }

    /// 기억한 주소가 사라지는 일은 흔하다 — 다른 와이파이, 로그인 시점엔 아직
    /// 안 올라온 VPN. 거기서 포기하면 "항상 켜짐" 이 "네트워크가 바뀌기 전까지"
    /// 가 된다.
    #[test]
    fn a_vanished_address_falls_back_to_the_best_one_now() {
        let available = [choice("100.64.0.1", true), choice("192.168.0.5", false)];

        assert_eq!(
            address_to_resume("10.0.0.9", &available),
            Some("100.64.0.1".to_string())
        );
    }

    /// 주소가 하나도 없으면 켤 곳이 없다. 지어내지 않는다.
    #[test]
    fn no_address_means_no_hub() {
        assert_eq!(address_to_resume("10.0.0.9", &[]), None);
    }

    /// 읽을 수 없는 기록은 기록이 없는 것과 같다. 아무도 요청하지 않은 포트를
    /// 여느니 한 번 더 누르게 하는 편이 낫다.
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
