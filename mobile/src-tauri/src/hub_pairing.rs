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
//!   before the session list is asked for. A list of computers that could not
//!   take it is found before the code is spent. From there the phone is paired. A
//!   list that fails is reported as that ([`HubProbe::list_error`]), not as a
//!   failed pairing: the person would be sent for a new code, and the computer
//!   would list this phone twice.

use crate::hub_client::{self, HubClientError};
use crate::hub_conversation::client_error;
use crate::hub_store::{self, HubEntry};
use crate::{connect_to, CommandError, HubProbe};
use base64::Engine as _;
use dure_hub_protocol::offer::{HubOffer, OfferGrant};
use dure_hub_protocol::redemption::KnownAs;
use dure_hub_protocol::redemption::RedemptionId;
use dure_hub_protocol::server_key::ServerKey;
use ring::hmac;
use ring::rand::SystemRandom;
use std::path::Path;
use std::sync::OnceLock;

/// Returns the session list and any invitation the phone still needs to use.
/// The computer is saved in this phone's list at `store`, under `guard`, which
/// refuses once the device was reset.
///
/// After an error the same code may be tried again: a redemption whose answer
/// was lost is repeated, not started over ([`redemption_id`]).
pub(crate) fn pair<G>(
    offer: &HubOffer,
    device_label: &str,
    store: &Path,
    guard: impl Fn() -> Result<G, CommandError>,
    key: impl FnOnce() -> Option<ServerKey>,
) -> Result<(HubProbe, Option<String>), CommandError> {
    let keep = |entry: HubEntry, read: Option<&mut HubProbe>| -> Result<(), CommandError> {
        let _guard = guard()?;
        let mut document = hub_store::load(store)?;
        hub_store::upsert(&mut document, entry)?;
        if let Some(probe) = read {
            probe.teach(&mut document);
        } else if hub_store::apply_box_labels(&mut document) {
            crate::bump_host_labels_revision();
        }
        hub_store::save(store, &document)?;
        crate::work_catalog::WORK.forget(&offer.fingerprint);
        Ok(())
    };
    let list = |entry: HubEntry| {
        let mut probe = connect_to(&entry)?;
        keep(entry, Some(&mut probe))?;
        Ok(probe)
    };
    let mut invitation = offer.direct_pairing_payload.clone();
    let probe = match &offer.grant {
        OfferGrant::Token(token) => list(entry_for(offer, token.clone()))?,
        OfferGrant::Secret(secret) => {
            // Asked first: a token that cannot be saved would leave a device on
            // the computer that no phone holds, again on every try.
            let (known_as, public_key) = {
                let _guard = guard()?;
                let document = hub_store::load(store)?;
                hub_store::can_keep(&document, &offer.fingerprint)?;
                // On a Host's own hub, who this phone is at the computer that
                // drew the code, so that computer can remove it there too.
                let known_as = offer
                    .host
                    .drawn_by
                    .as_deref()
                    .and_then(|computer| hub_store::known_at(&document, computer));
                let public_key = if offer.server_key_v1 && offer.host.machine.is_none() {
                    key()
                } else {
                    None
                };
                (known_as, public_key)
            };
            let sent_server_key = public_key.is_some();
            if sent_server_key {
                invitation = None;
            }
            let token = redeem(offer, secret, device_label, known_as, public_key)
                .map_err(|error| client_error(&error))?;
            let mut entry = entry_for(offer, token);
            // No invitation brings the servers up to date here, so every one
            // the computer lists is new, also one from an earlier pairing.
            entry.direct_hosts = sent_server_key.then(Vec::new);
            keep(entry.clone(), None)?;
            let mut probe = list(entry).or_else(|error| {
                // The device was reset meanwhile: the computer is not saved any
                // more, and nothing else of this pairing may go on.
                guard()?;
                Ok::<_, CommandError>(unlisted(offer, device_label, error))
            })?;
            probe.sent_server_key = sent_server_key;
            probe
        }
    };
    Ok((probe, invitation))
}

/// A computer that is paired and whose session list could not be read yet.
fn unlisted(offer: &HubOffer, device_label: &str, error: CommandError) -> HubProbe {
    HubProbe {
        now_unix_ms: None,
        id: offer.fingerprint.clone(),
        box_label: offer.box_label.clone(),
        device_label: device_label.to_string(),
        relay_offered: offer.relay_endpoint.is_some(),
        sessions: Vec::new(),
        layout: None,
        layout_note: None,
        direct_pairing: None,
        sent_server_key: false,
        failed_servers: Vec::new(),
        direct_pairing_error: None,
        list_error: Some(error),
        unreachable: Vec::new(),
        push_registration: None,
        device_id: String::new(),
        account: offer.host.machine.clone(),
        covered: Vec::new(),
        newer_phone_feature: None,
        ssh_key_asks: Vec::new(),
        ssh_key_answer: false,
        folder_questions: Vec::new(),
        folder_answer: false,
        personal: false,
        personal_answers: false,
        personal_search_v1: false,
        secret_v1: false,
        secret_until_v1: false,
        messages_replace_v1: false,
        agent_spawn: None,
        boxes: Vec::new(),
        held_hosts: false,
        host_labels_revision: crate::host_labels_revision(),
    }
}

fn redeem(
    offer: &HubOffer,
    secret: &str,
    device_label: &str,
    known_as: Option<KnownAs>,
    public_key: Option<ServerKey>,
) -> Result<String, HubClientError> {
    hub_client::redeem_offer(
        offer
            .relay_endpoint
            .as_deref()
            .zip(offer.server_id.as_deref()),
        &offer.fingerprint,
        secret,
        redemption_id(&offer.fingerprint, secret)?,
        device_label.to_string(),
        known_as,
        public_key,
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
        // Learned from the first catalog (`HubProbe::teach`).
        push_registration: None,
        // What tells a full Host's own hub's rows apart, from its code.
        account: offer.host.machine.clone(),
        device_id: None,
        boxes: Vec::new(),
        held_hosts: false,
        told_hosts: Vec::new(),
        direct_hosts: None,
        offline_since_unix_ms: None,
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
