//! Carrying the team contract between a member's device and the hub that hosts
//! the organization.
//!
//! The contract's documents (`dure.team/v1`) belong to `dure-team`. This crate
//! carries them as bytes with a bound and reads nothing in them, so what links
//! it for another reason gains no team rule. The bytes arrive exactly as they
//! were written, which a signature over a document needs.
//!
//! The hello names the kind and the organization
//! ([`crate::hello::HubRequest::TeamQueryV1`] and the three beside it). After
//! the acknowledgement every frame is a JSON object in the hub's envelope,
//! written with [`crate::frame::encode_bytes`] and read with
//! [`crate::frame::read_bytes`]. Which frame comes next is known by position,
//! and so is which of the three bounds it is read with. Where a refusal may
//! come instead, the larger of the two is used.
//!
//! The bounds and the clocks are here because both ends have to keep the same
//! ones.

use std::time::Duration;

/// The label both ends give the TLS exporter for a team hello, with no context.
pub const HELLO_EXPORTER_LABEL: &[u8] = b"EXPORTER-dure-team-hello-v1";

/// What the exporter gives for it: the same at both ends of one TLS 1.3 session
/// and at no other. A team token is signed over it, so a captured hello is worth
/// nothing on another connection.
pub type SessionValue = [u8; 32];

/// A frame with no document in it: `open`, `attestation`, `watch`, `ping`,
/// `quiet`, `commit`, `joined`.
pub const MAX_TEAM_SMALL_BYTES: usize = 4 * 1024;

/// A frame that asks, or answers with one thing: `query`, `command`, `reply`,
/// `refused`, `challenge`, `request`.
pub const MAX_TEAM_REQUEST_BYTES: usize = 64 * 1024;

/// A page: `answer`, `watched`.
pub const MAX_TEAM_PAGE_BYTES: usize = 4 * 1024 * 1024;

/// How long a query, a command or a join may take from the acknowledgement.
/// Either end closes after it, which bounds a peer that keeps a call alive a
/// byte at a time. The wait for one frame is
/// [`crate::hello::CLIENT_READ_TIMEOUT`]. A watch has no such end.
pub const TEAM_CALL_DEADLINE: Duration = Duration::from_secs(60);

/// How often a watching client writes `ping`.
///
/// The relay cuts a direction that says nothing for 15 minutes, and on a watch
/// the client has nothing else to say.
pub const TEAM_PING_INTERVAL: Duration = Duration::from_secs(60);

/// How long a host keeps a watch whose client has written nothing.
pub const TEAM_PING_TIMEOUT: Duration = Duration::from_secs(5 * 60);

const _: () = assert!(
    TEAM_PING_INTERVAL.as_secs() * 3 <= TEAM_PING_TIMEOUT.as_secs(),
    "a watch must survive a ping or two that came late"
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{self, FrameError, MAX_HELLO_BYTES};
    use crate::hello::{HubRequest, encode_hello_for, read_hello};
    use serde::Deserialize;
    use serde_json::json;

    /// Each kind with the document the contract writes for it.
    fn kinds(id: &str) -> [(HubRequest, serde_json::Value); 4] {
        let organization_id = id.to_string();
        [
            (
                HubRequest::TeamQueryV1 {
                    organization_id: organization_id.clone(),
                },
                json!({ "kind": "team_query_v1", "organization_id": id }),
            ),
            (
                HubRequest::TeamCommandV1 {
                    organization_id: organization_id.clone(),
                    client_id: id.to_string(),
                },
                json!({ "kind": "team_command_v1", "organization_id": id, "client_id": id }),
            ),
            (
                HubRequest::TeamWatchV1 {
                    organization_id: organization_id.clone(),
                },
                json!({ "kind": "team_watch_v1", "organization_id": id }),
            ),
            (
                HubRequest::TeamJoinV1 { organization_id },
                json!({ "kind": "team_join_v1", "organization_id": id }),
            ),
        ]
    }

    /// With ids at the core's 128-byte bound, beside a long credential.
    #[test]
    fn each_kind_is_written_as_the_contract_has_it_and_fits_the_greeting() {
        for (request, document) in kinds(&"o".repeat(128)) {
            assert_eq!(serde_json::to_value(&request).unwrap(), document);
            let framed = encode_hello_for(&"t".repeat(512), request.clone()).expect("fits");
            assert_eq!(read_hello(&mut framed.as_slice()).unwrap().request, request);
        }
    }

    /// A hub from before these kinds takes hello version 2 and no other, so
    /// the version stays, and it knows that it does not know the question.
    #[test]
    fn a_hub_that_predates_the_kinds_reads_them_as_unsupported() {
        #[derive(Debug, Deserialize, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum EarlierRequest {
            Catalog,
            #[serde(other)]
            Unsupported,
        }
        #[derive(Deserialize)]
        struct EarlierHello {
            hub_hello_version: u16,
            request: EarlierRequest,
        }
        for (request, document) in kinds("org-1") {
            let framed = encode_hello_for("token-1", request).unwrap();
            let hello: EarlierHello = frame::read(&mut framed.as_slice(), MAX_HELLO_BYTES).unwrap();
            assert_eq!(hello.hub_hello_version, 2);
            assert_eq!(hello.request, EarlierRequest::Unsupported, "{document}");
        }
    }

    /// Spacing, key order and bytes that are not JSON all survive: a signature
    /// over the document is checked against what was sent.
    #[test]
    fn a_document_crosses_byte_for_byte_and_bounded() {
        let document = b"{ \"b\":1,\n \"a\" : 2 } \xff";
        let framed = frame::encode_bytes(document, document.len()).unwrap();
        assert_eq!(
            frame::read_bytes(&mut framed.as_slice(), document.len()).unwrap(),
            document
        );
    }

    /// Both ends refuse one byte over, before it is sent and before it is read.
    #[test]
    fn each_bound_takes_its_size_and_refuses_one_byte_more() {
        for limit in [
            MAX_TEAM_SMALL_BYTES,
            MAX_TEAM_REQUEST_BYTES,
            MAX_TEAM_PAGE_BYTES,
        ] {
            let framed = frame::encode_bytes(&vec![b' '; limit], limit).expect("fits");
            assert!(frame::read_bytes(&mut framed.as_slice(), limit).is_ok());

            let over = vec![b' '; limit + 1];
            let refused = Err(FrameError::OutOfRange {
                length: limit + 1,
                limit,
            });
            assert_eq!(frame::encode_bytes(&over, limit), refused);
            let framed = frame::encode_bytes(&over, limit + 1).unwrap();
            assert_eq!(frame::read_bytes(&mut framed.as_slice(), limit), refused);
        }
        assert!(frame::encode_bytes(b"", MAX_TEAM_SMALL_BYTES).is_err());
    }
}
