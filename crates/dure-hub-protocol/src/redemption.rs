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
