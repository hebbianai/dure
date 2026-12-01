//! Authenticated file staging through the desktop's existing session location
//! and private-file transfer owners. No path or SSH destination comes from the phone.
use super::roundtrip::{deliver_or, Deliver};
use dure_hub_protocol::session_file::{self, SessionFile, SessionFileResult};
use serde::Serialize;
use std::io::Read;

#[derive(Clone, Serialize)]
pub struct SessionFileRequest {
    pub session_id: String,
    pub file: SessionFile,
}

pub type SessionFileSink = dyn Deliver<SessionFileRequest, SessionFileResult>;

impl super::roundtrip::RoundTrip for SessionFileResult {
    const PREFIX: &'static str = "session-file";
    const EVENT: &'static str = "hub://session-file";
    fn undeliverable() -> Self {
        Self::refused("The desktop could not receive the file")
    }
    fn timed_out() -> Self {
        Self::refused("The desktop did not return a file path")
    }
}

/// Read the file the phone sends after its greeting and stage it.
pub(super) fn receive(
    stream: &mut impl Read,
    session_id: String,
    sink: Option<&SessionFileSink>,
) -> SessionFileResult {
    match session_file::read_file(stream) {
        Ok(file) => deliver_or(sink, SessionFileRequest { session_id, file }, |_| {
            SessionFileResult::refused("This desktop cannot receive pasted files")
        }),
        Err(error) => SessionFileResult::refused(error.to_string()),
    }
}

#[tauri::command]
pub fn hub_session_file_result(
    state: tauri::State<'_, super::commands::HubState>,
    request_id: String,
    reply: SessionFileResult,
) -> bool {
    state.pending_file.settle(&request_id, reply)
}

#[cfg(test)]
#[path = "session_file_tests.rs"]
mod tests;
