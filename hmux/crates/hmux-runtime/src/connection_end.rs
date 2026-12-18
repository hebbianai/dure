//! How an admitted connection ended, and the one record it leaves behind.

use hmux_host::local_protocol::ErrorCode;

use crate::host_resource_budget::ConnectionRejection;
use crate::runtime_diagnostics::{
    FailureCode, RuntimeDiagnosticEvent as Event, RuntimeDiagnosticFields as Fields,
};
use crate::{Result, ServerState, runtime_log};

const TRANSPORT_ERROR: FailureCode = FailureCode::Host("transport_error");

pub(crate) enum ConnectionEnd {
    /// The Host had no room left for another active connection.
    Rejected(ConnectionRejection),
    /// The Host answered the attach with this typed error.
    Refused(ErrorCode),
    /// The client attached and has left, `read` being how its last read ended.
    Detached {
        attach_mode: &'static str,
        read: Result<()>,
    },
}

/// Writes the closing record of a connection. Nothing is recorded for it
/// afterwards, so everything it held must be released first: the counts here
/// stay the newest ones on a Host that goes quiet.
pub(crate) fn record_connection_end(state: &ServerState, served: Result<ConnectionEnd>) {
    let event = match &served {
        Ok(ConnectionEnd::Rejected(_)) => Event::ConnectionRejected,
        Ok(ConnectionEnd::Detached { .. }) => Event::AttachDetached,
        Ok(ConnectionEnd::Refused(_)) | Err(_) => Event::AttachFailed,
    };
    let fields = || match &served {
        Ok(ConnectionEnd::Rejected(rejection)) => {
            Fields::attach_failed(FailureCode::Host(rejection.diagnostic_code()))
        }
        Ok(ConnectionEnd::Refused(code)) => Fields::attach_failed(FailureCode::Refusal(*code)),
        Ok(ConnectionEnd::Detached { attach_mode, read }) => Fields::attach_detached(
            attach_mode,
            state.attachment_count(),
            read.is_err().then_some(TRANSPORT_ERROR),
        ),
        Err(_) => Fields::attach_failed(TRANSPORT_ERROR),
    };
    state
        .diagnostics
        .record_with_resources(event, fields, &state.resources);
    if let Err(error)
    | Ok(ConnectionEnd::Detached {
        read: Err(error), ..
    }) = &served
    {
        runtime_log(&format!("client connection failed: {error}"));
    }
}
