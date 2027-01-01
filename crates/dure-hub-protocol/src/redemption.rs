//! What a phone gets for a one-time pairing code: its own device token.
//!
//! A `dure-hub:4` code holds a secret and no token (`offer.rs`). The phone
//! pins the computer's certificate from the code, then sends the secret inside
//! that TLS session with [`crate::hello::HubRequest::RedeemOfferV1`]. The hub
//! registers the phone at that moment, acknowledges it by its new device id,
//! and sends this document. So the long-lived credential crosses the pinned
//! session once and is never on a screen, and a code nobody redeems leaves no
//! device behind.
//!
//! # One use means one phone
//!
//! An answer can be lost after the hub registered the phone, and a code that
//! was simply used up would then leave the person with a device on the list
//! and a phone that is not paired. So the phone names its redemption
//! ([`RedemptionId`]). For a few minutes after it redeemed a code, however
//! little of the code's own time was left, the hub answers that name again
//! with the same device and the same token, also when two connections bring
//! the name at once. It refuses every other redemption of the code.
//!
//! Whoever holds both the secret and the name gets the token, so the name is
//! unguessable, crosses only the pinned session, and is never the same for two
//! computers. Reading the code off the screen gives the secret alone. Showing
//! the phone another computer's code with that same secret gives that
//! computer a name this one does not answer to.
//!
//! # A refusal is a clean close
//!
//! The hub sends no document for a secret it does not take, whatever the
//! reason: a reason would tell a stranger whether a code exists. It ends the
//! TLS session with `close_notify` before it closes the connection, and the
//! phone reads that as [`FrameError::Closed`]. The alert is part of the
//! pinned session, so neither a lost network nor the relay can produce it. A
//! connection that just ends was cut, and the phone may try the same code
//! again; a clean close means the person needs a new one. So the hub never
//! closes cleanly between registering the phone and acknowledging it.

use crate::frame::{self, FrameError, MAX_HELLO_BYTES};
use crate::hello::{self, HUB_HELLO_VERSION, HelloError};
use serde::{Deserialize, Serialize};
use std::io::Read;

/// The longest device id a phone may name itself by at another computer.
const LONGEST_DEVICE_ID: usize = 64;

/// Who a phone is at the computer that drew a full Host's code (#2247): that
/// computer's hub, by its certificate fingerprint, and the phone's device id
/// there. The Host's hub keeps it beside the device it registers, so that
/// computer can remove the same phone from the Host when the person removes
/// it there. It groups devices and opens nothing: it is the phone's own word.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct KnownAs {
    pub computer: String,
    pub device_id: String,
}

impl KnownAs {
    /// Whether it has the shape a hub keeps: a fingerprint, and a device id of
    /// letters, digits, `_` and `-`. A hub keeps none of another shape.
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        crate::fingerprint::is_fingerprint(&self.computer) && is_device_id(&self.device_id)
    }
}

/// Whether `id` has the shape of a device id, as a hub keeps one a phone
/// names itself by elsewhere.
pub(crate) fn is_device_id(id: &str) -> bool {
    (1..=LONGEST_DEVICE_ID).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// A phone's own name for its redemption of one computer's code.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct RedemptionId(String);

impl RedemptionId {
    /// For the hub to compare in constant time: with the code's secret the
    /// name is worth the phone's token.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

impl From<String> for RedemptionId {
    fn from(name: String) -> Self {
        Self(name)
    }
}

/// Withheld: with the code's secret it is worth the phone's token.
impl std::fmt::Debug for RedemptionId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RedemptionId(<withheld>)")
    }
}

/// The rest of the greeting it answers, so it carries the greeting's version.
/// It stays private and without `Debug`: the token in it is the phone's whole
/// credential, and only the two functions below handle it.
#[derive(Serialize, Deserialize)]
struct HubRedemption {
    hub_hello_version: u16,
    token: String,
}

/// Hub side: the token of the device just registered.
///
/// # Errors
/// When the token does not fit a greeting's frame.
pub fn encode(token: &str) -> Result<Vec<u8>, FrameError> {
    frame::encode(
        &HubRedemption {
            hub_hello_version: HUB_HELLO_VERSION,
            token: token.to_string(),
        },
        MAX_HELLO_BYTES,
    )
}

/// Phone side: the token to greet this computer with from now on.
///
/// # Errors
/// When the frame is broken, the version differs or there is no token in it.
pub fn read<R: Read>(reader: &mut R) -> Result<String, HelloError> {
    let redemption: HubRedemption = hello::read_versioned(reader)?;
    if redemption.token.is_empty() {
        return Err(HelloError::Frame(FrameError::Malformed(
            "The computer issued an empty device token",
        )));
    }
    Ok(redemption.token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hello::HubRequest;

    #[test]
    fn server_key_fields_are_optional_across_phone_and_hub_versions() {
        #[derive(Deserialize)]
        struct OldHello {
            token: String,
            request: OldRedemption,
        }
        #[derive(Deserialize)]
        struct OldRedemption {
            kind: String,
            redemption_id: String,
            device_label: String,
        }
        let mut wire = serde_json::json!({
            "hub_hello_version": 2, "token":"secret", "request": {
                "kind":"redeem_offer_v1","redemption_id":"r","device_label":"Phone"
            }
        });
        let read = |wire: &serde_json::Value| {
            let bytes = frame::encode(wire, MAX_HELLO_BYTES).unwrap();
            hello::read_hello(&mut bytes.as_slice()).unwrap()
        };
        let older = read(&wire);
        assert_eq!(serde_json::json!(older), wire);
        let app = hello::encode_phone_hello_for("secret", older.request).unwrap();
        let app: serde_json::Value = frame::read(&mut app.as_slice(), MAX_HELLO_BYTES).unwrap();
        assert!(app.get("sends_server_key").is_none());

        let key =
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";
        wire["sends_server_key"] = true.into();
        wire["request"]["public_key"] = key.into();
        wire["request"]["future"] = true.into();
        wire["future"] = true.into();
        let heard = read(&wire);
        assert!(!format!("{heard:?}").contains(key));
        let sent = serde_json::json!(heard);
        assert_eq!(sent["sends_server_key"], true);
        assert!(sent["request"]["public_key"] == key);
        let old: OldHello = serde_json::from_value(sent).unwrap();
        assert_eq!(old.token, "secret");
        assert_eq!(old.request.kind, "redeem_offer_v1");
        assert_eq!(old.request.redemption_id, "r");
        assert_eq!(old.request.device_label, "Phone");
    }

    #[test]
    fn the_token_the_hub_issues_is_the_token_the_phone_keeps() {
        let framed = encode("device-token").expect("encodes");
        assert_eq!(
            read(&mut framed.as_slice()).expect("reads"),
            "device-token".to_string()
        );
    }

    /// The bytes on the wire. A phone release lives for months, so a change
    /// here is a change to every hub that answers it.
    #[test]
    fn the_exchange_keeps_its_wire_names() {
        let request = HubRequest::RedeemOfferV1 {
            redemption_id: "redemption-1".to_string().into(),
            device_label: "My phone".to_string(),
            public_key: None,
            known_as: None,
        };
        assert_eq!(
            serde_json::to_value(&request).expect("a value"),
            serde_json::json!({
                "kind": "redeem_offer_v1",
                "redemption_id": "redemption-1",
                "device_label": "My phone",
            })
        );
        let framed = hello::encode_hello_for("secret-1", request.clone()).expect("encodes");
        let hello = hello::read_hello(&mut framed.as_slice()).expect("reads");
        let rendered = format!("{hello:?}");
        assert!(!rendered.contains("secret-1"), "{rendered}");
        assert!(!rendered.contains("redemption-1"), "{rendered}");
        assert_eq!((hello.token.as_str(), hello.request), ("secret-1", request));

        let answer: serde_json::Value = frame::read(
            &mut encode("t").expect("encodes").as_slice(),
            MAX_HELLO_BYTES,
        )
        .expect("a document");
        assert_eq!(
            answer,
            serde_json::json!({ "hub_hello_version": 2, "token": "t" })
        );
    }

    /// A phone redeeming a server's code names its device at the computer
    /// that drew it. A redemption from a phone that names none still reads,
    /// and a later field inside the name is a later build's.
    #[test]
    fn a_redemption_may_name_the_phone_at_the_computer_that_drew_the_code() {
        let known_as = KnownAs {
            computer: crate::fingerprint::of_der(b"the laptop's certificate"),
            device_id: "device_0123456789abcdef".to_string(),
        };
        let request = HubRequest::RedeemOfferV1 {
            redemption_id: "redemption-1".to_string().into(),
            device_label: "My phone".to_string(),
            public_key: None,
            known_as: Some(known_as.clone()),
        };
        let mut wire = serde_json::json!({
            "kind": "redeem_offer_v1",
            "redemption_id": "redemption-1",
            "device_label": "My phone",
            "known_as": { "computer": known_as.computer, "device_id": known_as.device_id },
        });
        assert_eq!(serde_json::to_value(&request).expect("a value"), wire);
        wire["known_as"]["a_later_field"] = true.into();
        assert_eq!(
            serde_json::from_value::<HubRequest>(wire).expect("reads"),
            request
        );
        assert!(known_as.is_well_formed());
    }

    /// A hub keeps the name only in the shape it can compare: what a phone
    /// sends is a stranger's text until the redemption registers it.
    #[test]
    fn a_name_of_another_shape_is_not_kept() {
        let named = |computer: &str, device_id: &str| KnownAs {
            computer: computer.to_string(),
            device_id: device_id.to_string(),
        };
        let laptop = crate::fingerprint::of_der(b"the laptop's certificate");
        for broken in [
            named("my laptop", "device_1"),
            named(&laptop, ""),
            named(&laptop, "device 1"),
            named(&laptop, "device/1"),
            named(&laptop, &"d".repeat(LONGEST_DEVICE_ID + 1)),
        ] {
            assert!(!broken.is_well_formed(), "{broken:?}");
        }
    }

    /// A pairing without a token would be saved, and then refused by the
    /// computer on every connection.
    #[test]
    fn an_answer_without_a_token_is_not_a_pairing() {
        for body in [
            serde_json::json!({ "hub_hello_version": HUB_HELLO_VERSION, "token": "" }),
            serde_json::json!({ "hub_hello_version": HUB_HELLO_VERSION }),
        ] {
            let framed = frame::encode(&body, MAX_HELLO_BYTES).expect("encodes");
            assert!(
                matches!(
                    read(&mut framed.as_slice()),
                    Err(HelloError::Frame(FrameError::Malformed(_)))
                ),
                "{body}"
            );
        }
    }

    #[test]
    fn an_answer_in_another_version_is_named_rather_than_guessed() {
        let body = serde_json::json!({ "hub_hello_version": 999, "token": "t" });
        let framed = frame::encode(&body, MAX_HELLO_BYTES).expect("encodes");
        assert_eq!(
            read(&mut framed.as_slice()),
            Err(HelloError::UnsupportedVersion { found: 999 })
        );
    }
}
