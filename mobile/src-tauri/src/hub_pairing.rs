//! Pairing with a computer from its code (`dure_hub_protocol::offer`).
//!
//! # When the computer is saved
//!
//! Once it has taken this phone, never before: a computer that was saved and
//! never answered stays in the list, and fails the same way each time it is
//! opened. What "taken" means depends on the code.
//!
//! - A code from an older desktop holds this phone's device token. The first
//!   connection with that token shows whether the computer takes it.
//! - A one-time code holds a secret, and the computer registers this phone
//!   when it redeems it (`dure_hub_protocol::redemption`). The token in that
//!   answer is the only copy and the code is used up, so it is saved at once,
//!   before the session list is asked for. From there the phone is paired. A
//!   list that fails is reported as that ([`HubProbe::list_error`]), not as a
//!   failed pairing: the person would be sent for a new code, and the computer
//!   would list this phone twice.

use crate::hub_client::{self, HubClientError};
use crate::hub_conversation::client_error;
use crate::hub_store::HubEntry;
use crate::{connect_to, CommandError, HubProbe};
use base64::Engine as _;
use dure_hub_protocol::offer::{HubOffer, OfferGrant};
use dure_hub_protocol::redemption::RedemptionId;
use ring::hmac;
use ring::rand::SystemRandom;
use std::sync::OnceLock;

/// Pairs with the computer that drew `offer` and returns its session list.
/// `keep` saves the computer in this phone's list.
///
/// After an error the same code may be tried again: a redemption whose answer
/// was lost is repeated, not started over ([`redemption_id`]).
pub(crate) fn pair(
    offer: &HubOffer,
    device_label: &str,
    keep: impl Fn(HubEntry) -> Result<(), CommandError>,
) -> Result<HubProbe, CommandError> {
    let list = |entry: HubEntry| {
        let probe = connect_to(&entry)?;
        keep(HubEntry {
            push_registration: probe.push_registration,
            ..entry
        })?;
        Ok(probe)
    };
    match &offer.grant {
        OfferGrant::Token(token) => list(entry_for(offer, token.clone())),
        OfferGrant::Secret(secret) => {
            let token =
                redeem(offer, secret, device_label).map_err(|error| client_error(&error))?;
            let entry = entry_for(offer, token);
            keep(entry.clone())?;
            Ok(list(entry).unwrap_or_else(|error| unlisted(offer, device_label, error)))
        }
    }
}

/// A computer that is paired and whose session list could not be read yet.
fn unlisted(offer: &HubOffer, device_label: &str, error: CommandError) -> HubProbe {
    HubProbe {
        id: offer.fingerprint.clone(),
        box_label: offer.box_label.clone(),
        device_label: device_label.to_string(),
        relay_offered: offer.relay_endpoint.is_some(),
        sessions: Vec::new(),
        layout: None,
        layout_note: None,
        direct_pairing: None,
        direct_pairing_error: None,
        list_error: Some(error),
        unreachable: Vec::new(),
        push_registration: None,
    }
}

fn redeem(offer: &HubOffer, secret: &str, device_label: &str) -> Result<String, HubClientError> {
    hub_client::redeem_offer(
        &offer.endpoint,
        offer
            .relay_endpoint
            .as_deref()
            .zip(offer.server_id.as_deref()),
        &offer.fingerprint,
        secret,
        redemption_id(&offer.fingerprint, secret)?,
        device_label.to_string(),
    )
}

fn entry_for(offer: &HubOffer, token: String) -> HubEntry {
    HubEntry {
        // 지문이 항목의 신원이다. 주소는 네트워크마다 달라지므로 그것으로
        // 구별하면 같은 컴퓨터가 목록에 여러 줄로 쌓인다.
        id: offer.fingerprint.clone(),
        box_label: offer.box_label.clone(),
        endpoint: offer.endpoint.clone(),
        fingerprint: offer.fingerprint.clone(),
        token,
        relay_endpoint: offer.relay_endpoint.clone(),
        server_id: offer.server_id.clone(),
        // Learned from the first catalog.
        push_registration: None,
    }
}

/// This phone's name for its redemption of the code with `secret`, drawn by
/// the computer with `fingerprint`.
///
/// It stays the same for as long as the app runs, so pressing Connect again
/// and scanning the same code again both repeat the redemption whose answer
/// was lost. It is keyed with a random value that never leaves this process,
/// so reading the code is not enough to name the redemption. The fingerprint
/// is the one the TLS session is pinned to: a computer that shows this phone a
/// secret copied from another one's code learns a name that only it was given.
fn redemption_id(fingerprint: &str, secret: &str) -> Result<RedemptionId, HubClientError> {
    static KEY: OnceLock<hmac::Key> = OnceLock::new();
    let key = match KEY.get() {
        Some(key) => key,
        None => {
            let fresh = hmac::Key::generate(hmac::HMAC_SHA256, &SystemRandom::new())
                .map_err(|_| HubClientError::Protocol("This phone has no random source".into()))?;
            KEY.get_or_init(|| fresh)
        }
    };
    let mut named = hmac::Context::with_key(key);
    // A decoded offer's fingerprint has one length, so the two cannot be
    // divided another way.
    named.update(fingerprint.as_bytes());
    named.update(secret.as_bytes());
    let name = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(named.sign());
    Ok(name.into())
}

#[cfg(test)]
mod tests;
