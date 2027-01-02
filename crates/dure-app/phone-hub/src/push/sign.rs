//! What a hub signs for the push service, with its own certificate's key.
//!
//! v1 is a phone's subscription and, to send, an event. v2 (#660 S3) adds
//! the phone's grant and the service the request is for, so a request
//! cannot be replayed to another service. Each version is signed under its
//! own context string, so one cannot pass for the other.

use super::PushEvent;
use super::identity::HubCertificate;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use dure_hub_protocol::push::{PushGrant, PushSubscription};
use serde::Serialize;
use std::borrow::Cow;

const V1_CONTEXT: &[u8] = b"dure-push-request-v1\0";
const V2_CONTEXT: &[u8] = b"dure-push-request-v2\0";

/// The longest event id the service takes, and on v2 only of these bytes.
const MAX_EVENT_ID_BYTES: usize = 512;

/// One request signed by this hub's certificate, as the service reads it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedRequest {
    pub(super) certificate: String,
    pub(super) message: String,
    pub(super) signature: String,
}

/// What makes a request v2: the service it is for, and the phone's grant.
#[derive(Clone, Copy)]
pub(super) struct V2<'a> {
    /// `Resolved::audience`, the base the service lists.
    pub audience: &'a str,
    pub grant: &'a PushGrant,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PushMessage<'a> {
    version: u8,
    operation: &'static str,
    issued_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    audience: Option<&'a str>,
    event: Option<Cow<'a, PushEvent>>,
    subscription: &'a PushSubscription,
    #[serde(skip_serializing_if = "Option::is_none")]
    grant: Option<&'a PushGrant>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReconcileEvent<'a> {
    kind: &'static str,
    event_id: Cow<'a, str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReconcileMessage<'a> {
    version: u8,
    operation: &'static str,
    issued_at: u64,
    audience: &'a str,
    event: ReconcileEvent<'a>,
    subscription: &'a PushSubscription,
    grant: &'a PushGrant,
}

/// Sign a registration (no `event`) or an alert, as v2 when `v2` is given.
pub(super) fn sign_request(
    certificate: &HubCertificate,
    subscription: &PushSubscription,
    event: Option<&PushEvent>,
    issued_at: u64,
    v2: Option<V2<'_>>,
) -> Result<SignedRequest, String> {
    let message = serde_json::to_vec(&PushMessage {
        version: if v2.is_some() { 2 } else { 1 },
        operation: if event.is_some() { "send" } else { "register" },
        issued_at,
        audience: v2.map(|v2| v2.audience),
        event: event.map(|event| match v2 {
            Some(_) => identifier_event(event),
            None => Cow::Borrowed(event),
        }),
        subscription,
        grant: v2.map(|v2| v2.grant),
    })
    .map_err(|_| "Could not encode push request")?;
    let context = if v2.is_some() { V2_CONTEXT } else { V1_CONTEXT };
    sign_bytes(certificate, context, message)
}

/// Sign a silent v2 background wake asking the phone to check which alerts
/// from this computer still stand (#5689). Separate from [`sign_request`] so a
/// wake can never carry alert fields or be sent over v1.
pub(super) fn sign_reconcile(
    certificate: &HubCertificate,
    subscription: &PushSubscription,
    event_id: &str,
    issued_at: u64,
    v2: V2<'_>,
) -> Result<SignedRequest, String> {
    let message = serde_json::to_vec(&ReconcileMessage {
        version: 2,
        operation: "send",
        issued_at,
        audience: v2.audience,
        event: ReconcileEvent {
            kind: "reconcile",
            event_id: identifier_id(event_id),
        },
        subscription,
        grant: v2.grant,
    })
    .map_err(|_| "Could not encode push request")?;
    sign_bytes(certificate, V2_CONTEXT, message)
}

fn sign_bytes(
    certificate: &HubCertificate,
    context: &[u8],
    message: Vec<u8>,
) -> Result<SignedRequest, String> {
    let rng = ring::rand::SystemRandom::new();
    let key = ring::signature::EcdsaKeyPair::from_pkcs8(
        &ring::signature::ECDSA_P256_SHA256_ASN1_SIGNING,
        &certificate.private_key_der,
        &rng,
    )
    .map_err(|_| "Could not load the Hub signing identity")?;
    let signed = [context, message.as_slice()].concat();
    let signature = key
        .sign(&rng, &signed)
        .map_err(|_| "Could not sign push request")?;
    Ok(SignedRequest {
        certificate: STANDARD.encode(&certificate.der),
        message: STANDARD.encode(message),
        signature: STANDARD.encode(signature.as_ref()),
    })
}

/// On v2 the event id is an identifier too. One outside that alphabet is
/// named by its digest, so the service still tells one event from another
/// and what the id says stays here.
fn identifier_id(id: &str) -> Cow<'_, str> {
    let identifier = !id.is_empty()
        && id.len() <= MAX_EVENT_ID_BYTES
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:+-".contains(&byte));
    if identifier {
        return Cow::Borrowed(id);
    }
    let digest = ring::digest::digest(&ring::digest::SHA256, id.as_bytes());
    let hex: String = digest.as_ref()[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Cow::Owned(format!("h.{hex}"))
}

fn identifier_event(event: &PushEvent) -> Cow<'_, PushEvent> {
    match identifier_id(event.event_id()) {
        Cow::Borrowed(_) => Cow::Borrowed(event),
        Cow::Owned(hashed) => Cow::Owned(event.with_event_id(hashed)),
    }
}

#[cfg(test)]
#[path = "sign_tests.rs"]
mod tests;
