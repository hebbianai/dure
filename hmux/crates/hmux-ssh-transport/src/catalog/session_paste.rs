//! A picture pasted into a session's terminal, sent to the box that runs the
//! session (#1779).
//!
//! A phone that reaches a server only over SSH has no computer to save the
//! picture for it, and a paired key's forced command leaves it no file
//! access. So it sends one request document naming the session by its exact
//! fence and announcing the picture by a header, followed by the picture as
//! one raw frame: a 4-byte big-endian length, then that many bytes. The
//! gateway saves it, gives it to the session's process and answers the path
//! the session's program reads it by, which the phone types into the terminal.
//!
//! This crate carries the question and returns the answer in the caller's
//! types: the header and the answer are `dure-hub-protocol`'s
//! (`prompt_image::PromptImageHeader`, `session_file::SessionFileResult`), and
//! it knows neither shape's meaning. A gateway that predates the request
//! refuses it with a typed `UnsupportedProtocolVersion`
//! ([`CatalogError::is_unsupported_protocol_version`]).

use super::exchange::{self, Limit};
use super::response::{FirstReading, decode_answer};
use super::{CatalogError, framed_document};
use crate::SshExecConfig;
use hmux_session_protocol::{FrameLimits, SessionFence};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::time::Duration;

/// The request-document version that carries a pasted picture. One version
/// admits exactly one request on the far side.
pub const STAGE_SESSION_FILE_REQUEST_VERSION: u16 = 15;

/// Which session, as the exact fence the client is attached to, and the
/// picture's header in the caller's type `H`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StageSessionFileRequest<H> {
    pub expected_fence: SessionFence,
    pub image: H,
}

#[derive(Serialize)]
struct RequestDocument<'a, H> {
    gateway_request_version: u16,
    request: Request<'a, H>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Request<'a, H> {
    StageSessionFile(&'a StageSessionFileRequest<H>),
}

/// The framed request document, then `picture`, the picture's own frame as
/// the caller framed it.
///
/// # Errors
/// When the document does not fit one gateway frame.
pub fn stage_session_file_request<H: Serialize>(
    request: &StageSessionFileRequest<H>,
    picture: &[u8],
) -> Result<Vec<u8>, CatalogError> {
    let mut sent = framed_document(&RequestDocument {
        gateway_request_version: STAGE_SESSION_FILE_REQUEST_VERSION,
        request: Request::StageSessionFile(request),
    })?;
    sent.extend_from_slice(picture);
    Ok(sent)
}

/// Send one pasted picture to the box over SSH, within `timeout` from dial
/// to answer, and read its one answer: the gateway's typed refusal, or the
/// document in `T`.
///
/// # Errors
/// When the box could not be reached, refused the request, or its answer
/// could not be read.
pub fn stage_session_file_over_ssh<H: Serialize, T: DeserializeOwned>(
    config: SshExecConfig,
    question: &StageSessionFileRequest<H>,
    picture: &[u8],
    timeout: Duration,
) -> Result<T, CatalogError> {
    let limit = Limit::total(timeout)?;
    let (payload, _) = exchange::ask::<CatalogError>(
        config,
        &stage_session_file_request(question, picture)?,
        limit,
        FrameLimits::default().max_frame_bytes,
    )?;
    decode_answer(
        payload.as_deref(),
        FirstReading::Refusal,
        "staged file answer",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fence() -> SessionFence {
        SessionFence {
            session_id: "session".into(),
            workspace_id: "workspace".into(),
            runner_principal: "account".into(),
            runner_instance: "runner".into(),
            channel_epoch: u64::MAX,
            host_instance_id: "host".into(),
            terminal_epoch: "epoch".into(),
        }
    }

    /// The document names the exact session and the header, and the
    /// picture's frame follows it unchanged.
    #[test]
    fn the_request_names_the_session_and_the_picture_follows_it() {
        let picture = [0, 0, 0, 3, b'p', b'n', b'g'];
        let sent = stage_session_file_request(
            &StageSessionFileRequest {
                expected_fence: fence(),
                image: serde_json::json!({ "media_type": "image/png", "bytes": 3 }),
            },
            &picture,
        )
        .unwrap();
        let length = u32::from_be_bytes(sent[..4].try_into().unwrap()) as usize;
        let document: serde_json::Value = serde_json::from_slice(&sent[4..4 + length]).unwrap();
        assert_eq!(document["gateway_request_version"], 15);
        let asked = &document["request"]["stage_session_file"];
        assert_eq!(asked["expected_fence"]["terminal_epoch"], "epoch");
        assert_eq!(
            asked["expected_fence"]["channel_epoch"],
            u64::MAX.to_string()
        );
        assert_eq!(asked["image"]["bytes"], 3);
        assert_eq!(&sent[4 + length..], picture);
    }
}
