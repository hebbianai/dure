//! Consent for a remote backend to reach this computer's agents
//! (`client_link.v1`, #1799).
//!
//! - `client_link.consent.put`: the person gives consent for one SSH backend
//!   profile. This backend reads where the profile points and which host key
//!   it pins itself, and keeps them with the consent.
//! - `client_link.consent.remove`: withdraws it, from anywhere.
//! - `client_link.consents`: every consent, and whether it still holds for
//!   where its profile points now.
//!
//! Who may give consent: the signed app, which asks the person, as this
//! backend checks by the caller's code signature (`caller_signature`). Where
//! no signed app can ask (an unsigned build, or another platform), a person
//! at a terminal outside any agent who typed the host; the CLI checks the
//! terminal, and this backend only that the typed host is the profile's.
//! That slows a hijacked local agent; it doesn't stop one.

use std::fmt::Write as _;

use dure_app::{
    CLIENT_LINK_SCHEMA_VERSION_V1, ClientLinkConsentPutV1, ClientLinkConsentV1,
    ClientLinkDestinationV1, ClientLinkGrantedViaV1, DomainStoreErrorV1,
};
use dure_backend_client::{ProfileTransport, RuntimeConfig, selected_profile};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::caller_signature::{self, CallerSignature};
use crate::client_outbox::random_hex;
use crate::{BackendDispatchError, ServiceState, now_ms};

pub(crate) const CONSENT_PUT: &str = "client_link.consent.put";
pub(crate) const CONSENT_REMOVE: &str = "client_link.consent.remove";
pub(crate) const CONSENTS: &str = "client_link.consents";

/// Whether the connection's caller is checked for this operation: only
/// giving consent asks who the caller is.
pub(crate) fn checks_caller(operation: &str) -> bool {
    operation == CONSENT_PUT
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RemoveBodyV1 {
    schema_version: u16,
    profile_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListBodyV1 {
    schema_version: u16,
}

pub(crate) async fn invoke(
    state: &ServiceState,
    operation: &str,
    body: &Value,
    caller: CallerSignature,
) -> Result<Value, BackendDispatchError> {
    match operation {
        CONSENT_PUT => put(state, parse(body)?, caller).await,
        CONSENT_REMOVE => {
            let request: RemoveBodyV1 = parse(body)?;
            schema(request.schema_version)?;
            let removed = state
                .store
                .remove_client_link_consent(&request.profile_id)
                .await
                .map_err(store_error)?;
            Ok(json!({ "schemaVersion": CLIENT_LINK_SCHEMA_VERSION_V1, "removed": removed }))
        }
        CONSENTS => {
            let request: ListBodyV1 = parse(body)?;
            schema(request.schema_version)?;
            let consents = state
                .store
                .client_link_consents()
                .await
                .map_err(store_error)?
                .into_iter()
                .map(|consent| {
                    let holds = profile_now(state, &consent.profile_id)
                        .is_ok_and(|(destination, pin)| consent.holds_for(&destination, &pin));
                    json!({ "consent": consent, "holds": holds })
                })
                .collect::<Vec<_>>();
            Ok(json!({ "schemaVersion": CLIENT_LINK_SCHEMA_VERSION_V1, "consents": consents }))
        }
        _ => Err("backend_operation_unsupported".into()),
    }
}

async fn put(
    state: &ServiceState,
    request: ClientLinkConsentPutV1,
    caller: CallerSignature,
) -> Result<Value, BackendDispatchError> {
    request.validate().map_err(store_error)?;
    match request.granted_via {
        ClientLinkGrantedViaV1::App if caller != CallerSignature::ReleaseApp => {
            return Err(
                BackendDispatchError::terminal("client_link_consent_not_the_app")
                    .with_message("only the signed Dure app may give consent as the app"),
            );
        }
        ClientLinkGrantedViaV1::Terminal if caller_signature::this_backend_is_release() => {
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
        consent_id: random_hex()?,
        profile_id: request.profile_id,
        destination,
        host_key_pin,
        scope: request.scope,
        granted_via: request.granted_via,
        granted_at_ms: now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?,
    };
    state
        .store
        .put_client_link_consent(&consent)
        .await
        .map_err(store_error)?;
    serde_json::to_value(&consent).map_err(|_| "client_link_receipt_invalid".into())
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

fn parse<T: for<'de> Deserialize<'de>>(body: &Value) -> Result<T, BackendDispatchError> {
    serde_json::from_value(body.clone()).map_err(|_| request_invalid())
}

fn schema(version: u16) -> Result<(), BackendDispatchError> {
    if version == CLIENT_LINK_SCHEMA_VERSION_V1 {
        Ok(())
    } else {
        Err(request_invalid())
    }
}

fn request_invalid() -> BackendDispatchError {
    BackendDispatchError::terminal("client_link_request_invalid")
}

fn store_error(error: DomainStoreErrorV1) -> BackendDispatchError {
    match error {
        DomainStoreErrorV1::InvalidRecord { .. } => request_invalid(),
        _ => "client_link_store_failed".into(),
    }
}
