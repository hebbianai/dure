//! The session a fenced gateway request names: the step every request that
//! acts on one exact session takes first, a conversation read
//! ([`super::conversation`]) or a paste ([`super::session_paste`]).
//!
//! The request's identifiers must be usable and within this gateway's pinned
//! `--session` and `--workspace`; that is the gateway's own refusal. Then the
//! session must be listed and still run the exact process the client listed;
//! otherwise each request answers in its own shape why not ([`Miss`]).

use super::{GatewayRefusal, local_fence, validate_gateway_identifier};
use hmux_client::{LocalSessionCatalog, SessionDescriptor, SessionSelector};
use hmux_host::local_protocol::{ErrorCode, RetryPosture, SessionFence};

/// The gateway's own typed refusal: an unusable or out-of-scope request.
pub(super) type RequestRefusal = (GatewayRefusal, RetryPosture);

/// Why the session a request names is not the one it can act on.
pub(super) enum Miss {
    /// This box lists no such session.
    Absent,
    /// The session list could not be read: its error's code.
    Unlisted(String),
    /// The session's generation could not be read.
    Unreadable,
    /// The session runs another process than the one the client listed.
    Changed,
}

/// The session `expected` names, as this box lists it now. `what` names the
/// request in a refusal, and `identifiers` are its own besides the fence's.
pub(super) fn exact_session(
    catalog: &LocalSessionCatalog,
    what: &str,
    expected: &SessionFence,
    identifiers: &[(&str, &str)],
    pinned_session: Option<&str>,
    pinned_workspace: Option<&str>,
) -> Result<Result<SessionDescriptor, Miss>, RequestRefusal> {
    for (label, value) in [
        ("session id", expected.session_id.as_str()),
        ("workspace id", expected.workspace_id.as_str()),
        ("runner principal", expected.runner_principal.as_str()),
        ("runner instance", expected.runner_instance.as_str()),
        ("host instance id", expected.host_instance_id.as_str()),
        ("terminal epoch", expected.terminal_epoch.as_str()),
    ]
    .iter()
    .chain(identifiers)
    {
        if validate_gateway_identifier(label, value, 256).is_err() {
            return Err((
                GatewayRefusal::new(
                    ErrorCode::IdentityMismatch,
                    format!("the {what} {label} is invalid"),
                ),
                RetryPosture::Never,
            ));
        }
    }
    if pinned_session.is_some_and(|pinned| pinned != expected.session_id)
        || pinned_workspace.is_some_and(|pinned| pinned != expected.workspace_id)
    {
        return Err((
            GatewayRefusal::new(
                ErrorCode::AuthorizationDenied,
                format!("the {what} request is outside this gateway's pinned scope"),
            ),
            RetryPosture::Never,
        ));
    }
    let descriptor = match catalog.find(&SessionSelector::new(
        &expected.session_id,
        Some(expected.workspace_id.clone()),
    )) {
        Ok(descriptor) => descriptor,
        Err(error) if error.is_session_absent() => return Ok(Err(Miss::Absent)),
        Err(error) => return Ok(Err(Miss::Unlisted(error.code().to_string()))),
    };
    let Ok(local) = local_fence(&descriptor) else {
        return Ok(Err(Miss::Unreadable));
    };
    if expected.ensure_matches(&local).is_err() {
        return Ok(Err(Miss::Changed));
    }
    Ok(Ok(descriptor))
}
