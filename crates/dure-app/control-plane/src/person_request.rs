//! What the backend keeps for the person
//! ([`kept_for_the_person`](dure_backend_client::kept_for_the_person)) is
//! served once the app that sent the request has answered on the connection it
//! came over, and while it still is the one there.

use dure_backend_client::local_stream::{LocalStream, nothing_waits};
use dure_backend_client::peer::Program;
use dure_backend_client::{APP_ANSWERS_CAPABILITY, AppCheckV1, MAX_APP_CHECK_BYTES};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::time::timeout;

use crate::agent_process::{self, Peer};
use crate::{BackendDispatchError, BackendRequest, ServiceState};

const UNAVAILABLE: &str = "backend_operation_unavailable";

/// Who opened the connection, as noted when it was accepted.
pub(crate) struct Caller<'a> {
    pub(crate) opened: Option<&'a Program>,
    pub(crate) peer: Option<&'a Peer>,
}

/// Whether nothing more was sent on this connection, and its other end is open.
pub(crate) fn nothing_more(reader: &BufReader<LocalStream>) -> bool {
    reader.buffer().is_empty() && nothing_waits(reader.get_ref())
}

/// The app is at the other end now, and has sent nothing after its answer.
/// Says whether its signature proves it. In this order: a line that another
/// program sent before the first look is seen by the second.
pub(crate) fn still_the_app(
    state: &ServiceState,
    reader: &BufReader<LocalStream>,
    caller: &Caller<'_>,
    capability: &str,
) -> Result<bool, BackendDispatchError> {
    let stream = reader.get_ref();
    let peer = caller
        .peer
        .filter(|peer| agent_process::peer_of(stream).as_ref() == Some(*peer));
    let signed = agent_process::check_local_desktop_peer(state, stream, caller.opened, peer)
        .map_err(BackendDispatchError::terminal)?;
    // Only a signature proves that Dure's own app speaks for the person (#4940).
    if (capability == crate::pull_requests::review::PERSON_ANSWER && !signed)
        || !nothing_more(reader)
    {
        return Err(BackendDispatchError::terminal(UNAVAILABLE));
    }
    Ok(signed)
}

/// Has the app answer for `request`, and then checks that it is the app.
/// `alone`: the connection serves this request only.
pub(crate) async fn confirm(
    state: &ServiceState,
    reader: &mut BufReader<LocalStream>,
    caller: &Caller<'_>,
    request: &BackendRequest,
    capability: &str,
    alone: bool,
) -> Result<(), BackendDispatchError> {
    let unavailable = || BackendDispatchError::terminal(UNAVAILABLE);
    let required = &request.expected.required_capabilities;
    let names = |wanted: &str| required.iter().any(|name| name == wanted);
    if !state.is_mutation_authority()
        || !names(capability)
        || names("backend.transport.ssh_gateway")
    {
        return Err(unavailable());
    }
    if !names(APP_ANSWERS_CAPABILITY) {
        let asks = crate::control_plane_capabilities()
            .iter()
            .any(|name| name == APP_ANSWERS_CAPABILITY);
        return Err(if asks {
            unavailable().with_message("Update Dure, then try again.")
        } else {
            unavailable()
        });
    }
    if !alone
        || !timeout(
            crate::REQUEST_IO_TIMEOUT,
            answered(reader, &request.request_id),
        )
        .await
        .unwrap_or(false)
    {
        return Err(unavailable());
    }
    let signed = still_the_app(state, reader, caller, capability)?;
    timeout(
        crate::REQUEST_DEADLINE,
        agent_process::verify_desktop_caller(state, signed, caller.peer),
    )
    .await
    .map_err(|_| unavailable())?
    .map_err(BackendDispatchError::terminal)
}

/// Whether the other end answers a value made for `request_id` with that value.
/// Nothing may have been sent ahead of the question.
async fn answered(reader: &mut BufReader<LocalStream>, request_id: &str) -> bool {
    let Some((asked, line)) =
        AppCheckV1::ask(request_id).and_then(|asked| asked.line().map(|line| (asked, line)))
    else {
        return false;
    };
    if !nothing_more(reader) || reader.get_mut().write_all(&line).await.is_err() {
        return false;
    }
    let mut given = Vec::new();
    let mut bounded = reader.take(MAX_APP_CHECK_BYTES as u64);
    if bounded.read_until(b'\n', &mut given).await.is_err() || !given.ends_with(b"\n") {
        return false;
    }
    serde_json::from_slice::<AppCheckV1>(&given).is_ok_and(|given| given == asked.answer())
}
