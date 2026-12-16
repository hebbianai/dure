//! A paired phone pastes a picture into one session's terminal on this box
//! (#1779).
//!
//! The phone's Terminal tab, for a session on this server with no computer in
//! the path. The desktop hub saves a paste for its own sessions
//! (`dure-phone-hub`'s `session_file`), and this saves one here by the same
//! sequence (`dure_hub_conversation::paste`):
//! - the picture is checked as a prompt's are, before and as it is read;
//! - it is saved privately in a new folder of this box's temporary folder,
//!   while the disk keeps its floor;
//! - it is given to the session's process for the terminal the phone is
//!   attached to (`hmux_client::session_files`), so an SSH hop in that
//!   terminal gets its own copy;
//! - the answer is the path the session's program reads it by, in
//!   `dure_hub_protocol::session_file`'s shape, and the phone types it as a
//!   paste.
//!
//! # Who decides what
//!
//! - **Which session** is the exact fence the phone is attached to. A Host
//!   replaced since is a changed identity, never a neighbour's terminal.
//! - **Who may paste** is the gateway's role. A paste writes a file, so only
//!   a controller pastes, the role a writable pairing grants and that types
//!   into the same terminal. The forced-command refusal that guards
//!   `write_session_input` would refuse every paired phone, so it is not
//!   applied.
//! - **No path or name** comes from the phone. This box names the file by
//!   the type its bytes show.

use super::{GatewayRefusal, GatewayRole, local_fence, validate_gateway_identifier};
use dure_hub_conversation::paste;
use dure_hub_protocol::prompt_image::PromptImageHeader;
use dure_hub_protocol::session_file::SessionFileResult;
use hmux_client::{LocalSessionCatalog, SessionSelector};
use hmux_host::local_protocol::{ErrorCode, RetryPosture, SessionFence};
use std::io::Read;

pub(super) type StageSessionFileRequest =
    hmux_ssh_transport::session_paste::StageSessionFileRequest<PromptImageHeader>;

/// The gateway's own typed refusal: an unusable or out-of-scope request.
type RequestRefusal = (GatewayRefusal, RetryPosture);

/// Why a paste was not taken: the gateway's own refusal, or an answer about
/// the session.
enum NotTaken {
    Request(RequestRefusal),
    Answer(SessionFileResult),
}

/// Serve one pasted picture, reading it from `input`, which follows the
/// request document.
///
/// `Err` is the gateway's own typed refusal (an unusable or out-of-scope
/// request, or a role that may not paste); everything about the session and
/// the picture is the answer.
pub(super) fn stage_session_file(
    catalog: &LocalSessionCatalog,
    request: &StageSessionFileRequest,
    role: GatewayRole,
    pinned_session: Option<&str>,
    pinned_workspace: Option<&str>,
    input: &mut impl Read,
) -> Result<SessionFileResult, RequestRefusal> {
    let expected = &request.expected_fence;
    let answered = paste::receive(
        input,
        &request.image,
        || admit(catalog, expected, role, pinned_session, pinned_workspace),
        |(), kind, bytes| {
            paste::save_and_route(kind, bytes, |paths| route(catalog, expected, paths))
        },
    );
    match answered {
        Ok(answer) | Err(NotTaken::Answer(answer)) => Ok(answer),
        Err(NotTaken::Request(refusal)) => Err(refusal),
    }
}

/// Whether `role` may paste into the session `expected` names, which must
/// still run the process the phone is attached to.
fn admit(
    catalog: &LocalSessionCatalog,
    expected: &SessionFence,
    role: GatewayRole,
    pinned_session: Option<&str>,
    pinned_workspace: Option<&str>,
) -> Result<(), NotTaken> {
    let refused = |code, message: &str| {
        NotTaken::Request((GatewayRefusal::new(code, message), RetryPosture::Never))
    };
    for (label, value) in [
        ("session id", expected.session_id.as_str()),
        ("workspace id", expected.workspace_id.as_str()),
        ("runner principal", expected.runner_principal.as_str()),
        ("runner instance", expected.runner_instance.as_str()),
        ("host instance id", expected.host_instance_id.as_str()),
        ("terminal epoch", expected.terminal_epoch.as_str()),
    ] {
        if validate_gateway_identifier(label, value, 256).is_err() {
            return Err(refused(
                ErrorCode::IdentityMismatch,
                &format!("the paste's {label} is invalid"),
            ));
        }
    }
    if pinned_session.is_some_and(|pinned| pinned != expected.session_id)
        || pinned_workspace.is_some_and(|pinned| pinned != expected.workspace_id)
    {
        return Err(refused(
            ErrorCode::AuthorizationDenied,
            "the paste is outside this gateway's pinned scope",
        ));
    }
    if role != GatewayRole::Controller {
        return Err(refused(
            ErrorCode::AuthorizationDenied,
            "this pairing may watch this server's sessions but not paste into them",
        ));
    }
    let descriptor = match catalog.find(&SessionSelector::new(
        &expected.session_id,
        Some(expected.workspace_id.clone()),
    )) {
        Ok(descriptor) => descriptor,
        Err(error) if error.is_session_absent() => {
            return Err(NotTaken::Answer(SessionFileResult::refused(
                "This server serves no such session",
            )));
        }
        Err(error) => {
            return Err(NotTaken::Answer(SessionFileResult::refused(format!(
                "Could not find the session ({})",
                error.code()
            ))));
        }
    };
    match local_fence(&descriptor) {
        Ok(local) if expected.ensure_matches(&local).is_ok() => Ok(()),
        _ => Err(NotTaken::Answer(SessionFileResult::refused(
            "The session's process changed since this terminal was opened. Open it again",
        ))),
    }
}

/// Where the session's program reads `paths`, for the process the phone is
/// attached to: the route a paste on this box's own terminal takes.
#[cfg(unix)]
fn route(
    catalog: &LocalSessionCatalog,
    expected: &SessionFence,
    paths: Vec<String>,
) -> Result<Vec<String>, String> {
    hmux_client::session_files::route_files(
        catalog,
        &SessionSelector::new(&expected.session_id, Some(expected.workspace_id.clone())),
        &expected.terminal_epoch,
        paths,
    )
}

/// Off Unix no route is known: a path could name another machine's file once
/// the terminal runs SSH, so none is given.
#[cfg(not(unix))]
fn route(
    _catalog: &LocalSessionCatalog,
    _expected: &SessionFence,
    _paths: Vec<String>,
) -> Result<Vec<String>, String> {
    Err("session_file_route_unsupported".into())
}
