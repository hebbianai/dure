//! Consent for a remote backend to reach this computer's agents
//! (`client_link.v1`, #1799).
//!
//! - `client_link.consent.challenge`: a challenge for the app's consent, held
//!   by this connection.
//! - `client_link.consent.put`: the person gives consent for one SSH backend
//!   profile. This backend reads where the profile points and which host key
//!   it pins itself, and keeps them with the consent.
//! - `client_link.consent.remove`: withdraws it, from anywhere.
//! - `client_link.consents`: every consent, and whether this backend honours
//!   it now.
//!
//! Who may give consent depends on how this backend's own code is signed,
//! which it reads once at startup:
//! - A signed release takes consent only from the signed app, which asks the
//!   person. The app takes a challenge and answers it on one connection, and
//!   the same process image must have sent both and meet the app's code
//!   requirement (`dure-caller-signature`). It never honours a terminal's
//!   consent, not even one already in its store.
//! - Any other build, and other platforms, also take a terminal's consent:
//!   from a person at an interactive terminal, outside any agent, who typed
//!   the profile's host. The CLI checks the terminal, and this backend only
//!   that the typed host is the profile's. That slows a hijacked local agent
//!   down; it doesn't stop one.
//! - A backend that can't tell how it is signed takes and honours none.
//!
//! Consent stops an agent from turning this on through Dure's API. It
//! doesn't stop code running as the same user that writes Dure's files, the
//! backend's store among them; nothing inside Dure can.

use std::fmt::Write as _;
use std::os::fd::RawFd;

use dure_app::{
    CLIENT_LINK_SCHEMA_VERSION_V1, ClientLinkConsentPutV1, ClientLinkConsentV1,
    ClientLinkDestinationV1, ClientLinkGrantedViaV1,
};
use dure_backend_client::{ProfileTransport, RuntimeConfig, read_catalog, selected_profile};
use dure_caller_signature::{APP_IDENTIFIER, OwnSigning, PeerHandshake, release_requirement};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::capability_wire::{CapabilityWire, clock, random_id};
use crate::{BackendDispatchError, BackendRequest, ServiceState};

pub(crate) const CONSENT_CHALLENGE: &str = "client_link.consent.challenge";
pub(crate) const CONSENT_PUT: &str = "client_link.consent.put";
pub(crate) const CONSENT_REMOVE: &str = "client_link.consent.remove";
pub(crate) const CONSENTS: &str = "client_link.consents";

const WIRE: CapabilityWire = CapabilityWire {
    schema_version: CLIENT_LINK_SCHEMA_VERSION_V1,
    request_invalid: "client_link_request_invalid",
    store_failed: "client_link_store_failed",
    receipt_invalid: "client_link_receipt_invalid",
};

/// What the connection found out about the process that sent a request.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) enum CallerCheck {
    /// Nothing, or nothing that passed.
    #[default]
    None,
    /// `consent.challenge`: the challenge this connection now holds.
    Challenge(String),
    /// `consent.put` answered this connection's challenge, the process image
    /// that took the challenge sent it, and that image meets the release
    /// app's code requirement.
    ReleaseApp,
}

/// Checks who sent `request`, which was just read from `socket`, against
/// the connection's `handshake`.
pub(crate) fn check_caller(
    handshake: &mut PeerHandshake,
    request: &BackendRequest,
    socket: RawFd,
) -> CallerCheck {
    match request.operation.as_str() {
        CONSENT_CHALLENGE => handshake
            .challenge(socket)
            .map_or(CallerCheck::None, CallerCheck::Challenge),
        CONSENT_PUT => {
            let answer = request.body.get("challenge").and_then(Value::as_str);
            if handshake.answered_by(socket, answer, &release_requirement(APP_IDENTIFIER)) {
                CallerCheck::ReleaseApp
            } else {
                CallerCheck::None
            }
        }
        _ => CallerCheck::None,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BareBodyV1 {
    schema_version: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RemoveBodyV1 {
    schema_version: u16,
    profile_id: String,
}

pub(crate) async fn invoke(
    state: &ServiceState,
    operation: &str,
    body: &Value,
    caller: &CallerCheck,
) -> Result<Value, BackendDispatchError> {
    match operation {
        CONSENT_CHALLENGE => {
            let request: BareBodyV1 = WIRE.parse(body)?;
            WIRE.schema(request.schema_version)?;
            let CallerCheck::Challenge(challenge) = caller else {
                return Err("backend_entropy_unavailable".into());
            };
            Ok(json!({ "schemaVersion": CLIENT_LINK_SCHEMA_VERSION_V1, "challenge": challenge }))
        }
        CONSENT_PUT => put(state, WIRE.parse(body)?, caller).await,
        CONSENT_REMOVE => {
            let request: RemoveBodyV1 = WIRE.parse(body)?;
            WIRE.schema(request.schema_version)?;
            let removed = state
                .store
                .remove_client_link_consent(&request.profile_id)
                .await
                .map_err(|error| WIRE.store_error(error))?;
            Ok(json!({ "schemaVersion": CLIENT_LINK_SCHEMA_VERSION_V1, "removed": removed }))
        }
        CONSENTS => {
            let request: BareBodyV1 = WIRE.parse(body)?;
            WIRE.schema(request.schema_version)?;
            let consents = state
                .store
                .client_link_consents()
                .await
                .map_err(|error| WIRE.store_error(error))?
                .into_iter()
                .map(|consent| {
                    let holds = honours(state, &consent);
                    json!({ "consent": consent, "holds": holds })
                })
                .collect::<Vec<_>>();
            Ok(json!({ "schemaVersion": CLIENT_LINK_SCHEMA_VERSION_V1, "consents": consents }))
        }
        _ => Err("backend_operation_unsupported".into()),
    }
}

/// Whether this backend honours `consent` now: it takes consent given that
/// way, and the profile still points where it did and pins what it did.
/// Remote outboxes are read only under consent this backend honours.
pub(crate) fn honours(state: &ServiceState, consent: &ClientLinkConsentV1) -> bool {
    let taken = match state.signing {
        OwnSigning::Release => consent.granted_via == ClientLinkGrantedViaV1::App,
        OwnSigning::NotRelease => true,
        OwnSigning::Unknown => false,
    };
    taken
        && profile_now(state, &consent.profile_id)
            .is_ok_and(|(destination, pin)| consent.holds_for(&destination, &pin))
}

async fn put(
    state: &ServiceState,
    request: ClientLinkConsentPutV1,
    caller: &CallerCheck,
) -> Result<Value, BackendDispatchError> {
    request
        .validate()
        .map_err(|error| WIRE.store_error(error))?;
    match (state.signing, request.granted_via) {
        (OwnSigning::Unknown, _) => {
            return Err(
                BackendDispatchError::terminal("client_link_consent_unavailable").with_message(
                    "this backend can't tell how its own code is signed, so it takes no consent",
                ),
            );
        }
        (_, ClientLinkGrantedViaV1::App) if *caller != CallerCheck::ReleaseApp => {
            return Err(
                BackendDispatchError::terminal("client_link_consent_not_the_app")
                    .with_message("only the signed Dure app may give consent as the app"),
            );
        }
        (OwnSigning::Release, ClientLinkGrantedViaV1::Terminal) => {
            return Err(
                BackendDispatchError::terminal("client_link_consent_needs_the_app").with_message(
                    "on this computer, the Dure app asks the person for this consent",
                ),
            );
        }
        _ => {}
    }
    let (destination, host_key_pin) = profile_now(state, &request.profile_id)?;
    if request.granted_via == ClientLinkGrantedViaV1::Terminal
        && request.typed_host.as_deref() != Some(destination.host.as_str())
    {
        return Err(
            BackendDispatchError::terminal("client_link_consent_host_mismatch")
                .with_message("the host typed is not the one the profile points at"),
        );
    }
    let consent = ClientLinkConsentV1 {
        schema_version: CLIENT_LINK_SCHEMA_VERSION_V1,
        consent_id: random_id()?,
        profile_id: request.profile_id,
        destination,
        host_key_pin,
        scope: request.scope,
        granted_via: request.granted_via,
        granted_at_ms: clock()?,
    };
    forget_removed_profiles(state).await?;
    state
        .store
        .put_client_link_consent(&consent)
        .await
        .map_err(|error| WIRE.store_error(error))?;
    WIRE.encode(&consent)
}

/// Forgets the consents of profiles the catalog no longer has, which can
/// never hold again. Done whenever consent is given, it keeps the consents
/// within the catalog's bound on profiles.
async fn forget_removed_profiles(state: &ServiceState) -> Result<(), BackendDispatchError> {
    let Ok(catalog) = read_catalog(&state.home) else {
        return Ok(());
    };
    let consents = state
        .store
        .client_link_consents()
        .await
        .map_err(|error| WIRE.store_error(error))?;
    for consent in consents {
        if !catalog
            .profiles
            .iter()
            .any(|profile| profile.id == consent.profile_id)
        {
            state
                .store
                .remove_client_link_consent(&consent.profile_id)
                .await
                .map_err(|error| WIRE.store_error(error))?;
        }
    }
    Ok(())
}

/// Where an SSH profile points now and the digest of the host-key material
/// it pins, as this backend reads them from its own profile catalog.
fn profile_now(
    state: &ServiceState,
    profile_id: &str,
) -> Result<(ClientLinkDestinationV1, String), BackendDispatchError> {
    let unavailable = |_| {
        BackendDispatchError::terminal("client_link_profile_unavailable")
            .with_message("this computer has no usable backend profile with that ID")
    };
    let selected = selected_profile(&state.home, &RuntimeConfig::default(), Some(profile_id))
        .map_err(unavailable)?;
    let (
        ProfileTransport::Ssh {
            host, port, user, ..
        },
        Some(references),
    ) = (&selected.profile.transport, &selected.ssh_references)
    else {
        return Err(
            BackendDispatchError::terminal("client_link_profile_not_remote")
                .with_message("consent is for a remote backend reached over SSH"),
        );
    };
    let mut pin = String::with_capacity(64);
    for byte in references.known_hosts_file.digest {
        let _ = write!(pin, "{byte:02x}");
    }
    Ok((
        ClientLinkDestinationV1 {
            host: host.clone(),
            port: *port,
            user: user.clone(),
        },
        pin,
    ))
}
