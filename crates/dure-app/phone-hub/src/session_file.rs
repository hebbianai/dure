//! Authenticated file staging through the desktop's existing session location
//! and private-file transfer owners. No path or SSH destination comes from the phone.
use super::roundtrip::{Deliver, deliver_or};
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

/// The answer as it crosses the screen link, in the codec the phone reads.
/// The question holds the file.
impl super::screen_link::ScreenKind for SessionFileResult {
    const MAX_REQUEST_BYTES: usize = super::screen_link::wire::MAX_FILE_REQUEST_BYTES;

    fn encode_answer(&self) -> Result<Vec<u8>, dure_hub_protocol::frame::FrameError> {
        dure_hub_protocol::frame::encode(self, session_file::MAX_RESULT_BYTES)
    }

    fn read_answer(reader: &mut impl std::io::Read) -> Option<Self> {
        dure_hub_protocol::frame::read(reader, session_file::MAX_RESULT_BYTES).ok()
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
