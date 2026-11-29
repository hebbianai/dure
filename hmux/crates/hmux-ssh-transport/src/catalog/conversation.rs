//! One agent session's provider conversation, read from the box that runs it.
//!
//! A phone that reaches a server only over SSH has no desktop to read the
//! provider's transcript for it, and a paired key's forced command leaves it
//! no file access. So it asks the gateway with one request document; the
//! gateway resolves the session by this exact fence, takes the conversation
//! and runtime state from the Host, reads the transcript on that box, and
//! answers in the hub's conversation shape (`dure-hub-protocol`), cursor rule
//! included. This crate carries the question and returns the answer in the
//! caller's type; it knows neither shape's meaning.
//!
//! Two questions, each its own request version:
//!
//! - **The transcript** ([`ConversationTranscriptRequest`], request
//!   [`TRANSCRIPT_REQUEST_VERSION`]): the newest messages, answered within
//!   one ordinary gateway frame.
//! - **A message's images** a transcript answer named
//!   ([`ConversationImagesRequest`], request [`IMAGE_REQUEST_VERSION`]): one
//!   document per image of the message's record, in order, each as large as
//!   the caller says one image's answer can be. One request reads the record
//!   once for all of the message's thumbnails. The answer's first bytes come
//!   within a budget; after them it may take as long as it keeps moving
//!   ([`ImagesAnswerLimits`]), so a slow link finishes instead of starting
//!   over. Only a gateway that answers this names images in its transcript
//!   answers, so a client never asks one that cannot.
//!
//! A gateway that predates a request refuses it with a typed
//! `UnsupportedProtocolVersion` ([`CatalogError::is_unsupported_protocol_version`]),
//! which is how a client tells "update that server's Hmux" from a failure.

use super::response::{read_answers_moving, read_documents};
use super::{CatalogError, framed_document, read_answer};
use crate::{SshExecConfig, SshExecDialer, SshTransportHalves};
use hmux_session_protocol::transport::FrameWriter;
use hmux_session_protocol::{FrameBody, FrameLimits, SessionFence, WireFrame};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::Read;
use std::time::{Duration, Instant};

/// The request-document version that carries the transcript question. One
/// version admits exactly one request on the far side.
pub const TRANSCRIPT_REQUEST_VERSION: u16 = 12;

/// The request-document version that carries the images question.
pub const IMAGE_REQUEST_VERSION: u16 = 13;

/// Which session, as the exact fence the client already listed, plus the
/// hub's paging and cursor. `C` is the cursor type the answer handed out,
/// echoed unchanged; absent fields are omitted rather than written as null.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ConversationTranscriptRequest<C> {
    pub expected_fence: SessionFence,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    // No `default`: it would require `C: Default`, and a missing `Option`
    // field already reads as `None`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<C>,
}

/// The images of one message a transcript answer named: the session by its
/// exact fence, the conversation that answer was from, and the record that
/// holds the message (it starts at byte `record`).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ConversationImagesRequest {
    pub expected_fence: SessionFence,
    pub expected_conversation_id: String,
    pub record: u64,
}

/// How large a message's images answer may be, and how long it may take.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ImagesAnswerLimits {
    /// The most bytes of one image's document.
    pub document_bytes: usize,
    /// The most documents: the most images one message names.
    pub documents: usize,
    /// From dial to the answer's first bytes.
    pub first_bytes_within: Duration,
    /// After those, the longest the answer may go without moving.
    pub idle: Duration,
}

#[derive(Serialize)]
struct RequestDocument<R> {
    gateway_request_version: u16,
    request: R,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Request<'a, C> {
    ConversationTranscript(&'a ConversationTranscriptRequest<C>),
    ConversationImages(&'a ConversationImagesRequest),
}

impl<C: Serialize> Request<'_, C> {
    fn framed(&self) -> Result<Vec<u8>, CatalogError> {
        framed_document(&RequestDocument {
            gateway_request_version: match self {
                Self::ConversationTranscript(_) => TRANSCRIPT_REQUEST_VERSION,
                Self::ConversationImages(_) => IMAGE_REQUEST_VERSION,
            },
            request: self,
        })
    }
}

/// The framed transcript request document.
pub fn transcript_request<C: Serialize>(
    request: &ConversationTranscriptRequest<C>,
) -> Result<Vec<u8>, CatalogError> {
    Request::ConversationTranscript(request).framed()
}

/// The framed images request document.
pub fn images_request(request: &ConversationImagesRequest) -> Result<Vec<u8>, CatalogError> {
    Request::<()>::ConversationImages(request).framed()
}

/// Read one transcript answer: the gateway's typed refusal, or the document
/// in `T`.
pub fn read<T: DeserializeOwned>(reader: &mut impl Read) -> Result<T, CatalogError> {
    decode(super::response::read_document(
        reader,
        FrameLimits::default().max_frame_bytes,
    )?)
}

/// Read a message's images answer: the gateway's typed refusal, or one
/// document in `T` per image, within `limits`' sizes.
pub fn read_images<T: DeserializeOwned>(
    reader: &mut impl Read,
    limits: &ImagesAnswerLimits,
) -> Result<Vec<T>, CatalogError> {
    decode_all(read_documents(
        reader,
        limits.document_bytes,
        limits.documents,
    )?)
}

fn decode_all<T: DeserializeOwned>(payloads: Vec<Vec<u8>>) -> Result<Vec<T>, CatalogError> {
    if payloads.is_empty() {
        return Err(CatalogError::Response(
            "the gateway returned no conversation answer".into(),
        ));
    }
    payloads
        .into_iter()
        .map(|payload| decode(Some(payload)))
        .collect()
}

fn decode<T: DeserializeOwned>(payload: Option<Vec<u8>>) -> Result<T, CatalogError> {
    let payload = payload.ok_or_else(|| {
        CatalogError::Response("the gateway returned no conversation answer".into())
    })?;
    if let Ok(WireFrame {
        body: FrameBody::Error(error),
        ..
    }) = serde_json::from_slice(&payload)
    {
        return Err(CatalogError::Refused {
            code: error.code,
            message: error.message,
        });
    }
    serde_json::from_slice(&payload)
        .map_err(|error| CatalogError::Response(format!("unreadable conversation answer: {error}")))
}

/// Ask one box for a session's transcript over SSH, within `timeout` from
/// dial to answer. The answer is one ordinary gateway frame.
pub fn transcript_over_ssh<C: Serialize, T: DeserializeOwned>(
    config: SshExecConfig,
    question: &ConversationTranscriptRequest<C>,
    timeout: Duration,
) -> Result<T, CatalogError> {
    ask(
        config,
        transcript_request(question)?,
        FrameLimits::default().max_frame_bytes,
        timeout,
    )
}

/// Ask one box for a message's images over SSH, within `limits`: one
/// document in `T` per image of the record, in order.
pub fn images_over_ssh<T: DeserializeOwned>(
    config: SshExecConfig,
    question: &ConversationImagesRequest,
    limits: &ImagesAnswerLimits,
) -> Result<Vec<T>, CatalogError> {
    let mut transport = send(config, images_request(question)?, limits.first_bytes_within)?;
    decode_all(read_answers_moving(
        &mut transport.reader,
        limits.document_bytes,
        limits.documents,
        limits.idle,
    )?)
}

fn ask<T: DeserializeOwned>(
    config: SshExecConfig,
    encoded: Vec<u8>,
    maximum: usize,
    timeout: Duration,
) -> Result<T, CatalogError> {
    let mut transport = send(config, encoded, timeout)?;
    decode(read_answer(&mut transport.reader, maximum)?)
}

/// Dial and send one request document; the reader's deadline is `timeout`
/// from now.
fn send(
    mut config: SshExecConfig,
    encoded: Vec<u8>,
    timeout: Duration,
) -> Result<SshTransportHalves, CatalogError> {
    let deadline = Instant::now()
        .checked_add(timeout)
        .ok_or_else(|| CatalogError::Request("conversation request timeout overflowed".into()))?;
    config.connect_timeout = config.connect_timeout.min(timeout);
    let mut transport = SshExecDialer::open_halves(config).map_err(CatalogError::Ssh)?;
    transport
        .writer
        .write_frame_before(&encoded, Some(deadline))
        .map_err(|error| CatalogError::Request(error.to_string()))?;
    transport
        .writer
        .close_write()
        .map_err(|error| CatalogError::Request(error.to_string()))?;
    transport.reader.set_absolute_deadline(Some(deadline));
    Ok(transport)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hmux_session_protocol::{
        ErrorCode, ErrorFrame, FrameBody, PROTOCOL_V1, RetryPosture, WireFrame,
    };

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

    fn framed<T: Serialize>(value: &T) -> Vec<u8> {
        let payload = serde_json::to_vec(value).unwrap();
        let mut bytes = (payload.len() as u32).to_be_bytes().to_vec();
        bytes.extend(payload);
        bytes
    }

    /// One ordinary gateway frame.
    const FRAME: usize = 1024 * 1024;

    fn sent(bytes: &[u8]) -> serde_json::Value {
        let length = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        assert_eq!(length, bytes.len() - 4);
        serde_json::from_slice(&bytes[4..]).unwrap()
    }

    #[test]
    fn the_request_names_the_exact_session_and_echoes_the_cursor() {
        let cursor = serde_json::json!({ "terminal_epoch": "epoch", "turn_completed_count": 3 });
        let encoded = transcript_request(&ConversationTranscriptRequest {
            expected_fence: fence(),
            limit: Some(100),
            after: Some(cursor.clone()),
        })
        .unwrap();
        let document = sent(&encoded);
        assert_eq!(
            document["gateway_request_version"],
            TRANSCRIPT_REQUEST_VERSION
        );
        assert_eq!(TRANSCRIPT_REQUEST_VERSION, 12);
        let asked = &document["request"]["conversation_transcript"];
        assert_eq!(
            asked["expected_fence"]["channel_epoch"],
            u64::MAX.to_string()
        );
        assert_eq!(asked["expected_fence"]["terminal_epoch"], "epoch");
        assert_eq!(asked["limit"], 100);
        assert_eq!(asked["after"], cursor);

        // A first read carries neither, rather than nulls a strict reader
        // would have to know about.
        let first = sent(
            &transcript_request(&ConversationTranscriptRequest::<serde_json::Value> {
                expected_fence: fence(),
                limit: None,
                after: None,
            })
            .unwrap(),
        );
        let asked = first["request"]["conversation_transcript"]
            .as_object()
            .unwrap();
        assert_eq!(asked.keys().collect::<Vec<_>>(), ["expected_fence"]);
    }

    #[test]
    fn an_images_request_names_the_session_the_conversation_and_the_record() {
        let document = sent(
            &images_request(&ConversationImagesRequest {
                expected_fence: fence(),
                expected_conversation_id: "conversation".into(),
                record: 4_096,
            })
            .unwrap(),
        );
        assert_eq!(document["gateway_request_version"], IMAGE_REQUEST_VERSION);
        assert_eq!(IMAGE_REQUEST_VERSION, 13);
        assert_eq!(
            document["request"],
            serde_json::json!({ "conversation_images": {
                "expected_fence": fence(),
                "expected_conversation_id": "conversation",
                "record": 4_096,
            } })
        );
    }

    fn limits(document_bytes: usize, documents: usize) -> ImagesAnswerLimits {
        ImagesAnswerLimits {
            document_bytes,
            documents,
            first_bytes_within: Duration::from_secs(1),
            idle: Duration::from_secs(1),
        }
    }

    /// One document per image, each read within the bound its caller names,
    /// which can be many ordinary frames; a refusal is the gateway's, typed.
    #[test]
    fn a_messages_images_are_read_one_document_each_within_their_bound() {
        let large = serde_json::json!({ "data_b64": "A".repeat(2 * FRAME) });
        let small = serde_json::json!({ "outcome": "unavailable" });
        let bytes = [framed(&large), framed(&small)].concat();
        let read: Vec<serde_json::Value> =
            read_images(&mut bytes.as_slice(), &limits(3 * FRAME, 20)).unwrap();
        assert_eq!(read, [large, small]);
        assert!(matches!(
            read_images::<serde_json::Value>(&mut bytes.as_slice(), &limits(FRAME, 20)),
            Err(CatalogError::Response(_))
        ));
        assert!(matches!(
            read_images::<serde_json::Value>(&mut bytes.as_slice(), &limits(3 * FRAME, 1)),
            Err(CatalogError::Response(_))
        ));
        assert!(matches!(
            read_images::<serde_json::Value>(&mut [].as_slice(), &limits(FRAME, 20)),
            Err(CatalogError::Response(_))
        ));
    }

    #[test]
    fn the_answer_is_read_in_the_callers_shape() {
        let answer = serde_json::json!({ "hub_conversation_version": 1, "outcome": "unchanged" });
        let read: serde_json::Value = read(&mut framed(&answer).as_slice()).unwrap();
        assert_eq!(read, answer);
    }

    #[test]
    fn a_gateway_that_predates_the_request_is_a_typed_version_refusal() {
        let refused = WireFrame {
            protocol_version: PROTOCOL_V1,
            frame_id: 1,
            body: FrameBody::Error(ErrorFrame {
                origin_code: None,
                code: ErrorCode::UnsupportedProtocolVersion,
                message: "this gateway serves gateway_request_version 1..=11, not 12".into(),
                retry: RetryPosture::Never,
                required_capability: None,
                supported_versions: None,
                in_reply_to_request_id: None,
            }),
        };
        let error = read::<serde_json::Value>(&mut framed(&refused).as_slice()).unwrap_err();
        assert!(error.is_unsupported_protocol_version());
        assert_eq!(error.code(), "hmux_protocol_version_unsupported");
    }

    #[test]
    fn a_missing_partial_or_oversized_answer_is_not_an_answer() {
        for bytes in [
            vec![],
            vec![0, 0],
            vec![0, 0, 0, 8, b'{'],
            u32::MAX.to_be_bytes().to_vec(),
            framed(&"not an object"),
        ] {
            assert!(matches!(
                read::<std::collections::BTreeMap<String, String>>(&mut bytes.as_slice()),
                Err(CatalogError::Response(_))
            ));
        }
    }
}
