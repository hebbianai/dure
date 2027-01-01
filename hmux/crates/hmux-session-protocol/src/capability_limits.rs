//! Older readers count only the original manifest field. A hello has just
//! one list, so it must still fit the oldest Host.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::ops::Deref;

use crate::Hello;
use crate::discovery::{ManifestCommon, ManifestValidationError};
use crate::validation::FrameValidationError;

/// How many capabilities a reader accepts in a discovery manifest, a hello or
/// a hello_ack. Readers before this limit accepted 64.
pub const MAX_ACCEPTED_CAPABILITIES_V1: usize = 256;

/// The original manifest field and a client's hello each fit older readers.
pub const MAX_ADVERTISED_CAPABILITIES_V1: usize = 64;

/// One ordered set for all callers. Only the manifest writer needs the split:
/// rewriting a session must never move a new name into an older reader's list.
#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize)]
#[serde(from = "CapabilityFields<Vec<String>>")]
pub struct ManifestCapabilities {
    names: Vec<String>,
    original_len: usize,
}

#[derive(Serialize, Deserialize)]
struct CapabilityFields<T> {
    capabilities: T,
    #[serde(skip_serializing_if = "Option::is_none")]
    additional_capabilities: Option<T>,
}

impl ManifestCapabilities {
    #[must_use]
    pub fn new(mut original: Vec<String>, additional: Vec<String>) -> Self {
        let mut seen = HashSet::new();
        original.retain(|name| seen.insert(name.clone()));
        let original_len = original.len();
        original.extend(
            additional
                .into_iter()
                .filter(|name| seen.insert(name.clone())),
        );
        Self {
            names: original,
            original_len,
        }
    }
}

impl From<Vec<String>> for ManifestCapabilities {
    fn from(original: Vec<String>) -> Self {
        Self::new(original, Vec::new())
    }
}

impl FromIterator<String> for ManifestCapabilities {
    fn from_iter<I: IntoIterator<Item = String>>(iter: I) -> Self {
        Self::from(iter.into_iter().collect::<Vec<_>>())
    }
}

impl From<CapabilityFields<Vec<String>>> for ManifestCapabilities {
    fn from(fields: CapabilityFields<Vec<String>>) -> Self {
        Self::new(
            fields.capabilities,
            fields.additional_capabilities.unwrap_or_default(),
        )
    }
}

impl Serialize for ManifestCapabilities {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let (capabilities, additional) = self.names.split_at(self.original_len);
        CapabilityFields {
            capabilities,
            additional_capabilities: (!additional.is_empty()).then_some(additional),
        }
        .serialize(serializer)
    }
}

impl Deref for ManifestCapabilities {
    type Target = [String];

    fn deref(&self) -> &Self::Target {
        &self.names
    }
}

/// Capabilities no Host lists any more, and one that released clients ask for
/// and no Host ever listed. A client that predates a retirement may still ask
/// for the name, so a retired name never comes back with another meaning.
pub const RETIRED_CAPABILITIES_V1: &[&str] = &[
    "terminal_control",
    "provider_exit_inspection",
    "recovered_presentation_v1",
    "provider_runtime_environment_v1",
    "ordered_snapshot_refresh_v1",
    crate::LEGACY_INITIAL_AGENT_PROMPT_CAPABILITY,
    // A launcher's tagged first-run prompt report (#2171), which the Host's
    // own `first_run_prompt` wait replaced before any release relied on it.
    "agent_state_report_first_run_prompt_v1",
    // Live updates of the colors a Host answers OSC 10/11 with (#2127). No
    // Host ever listed it; sessions take these colors from their create
    // request.
    "terminal_default_colors_v1",
];

const _: () = assert!(
    MAX_ADVERTISED_CAPABILITIES_V1 <= MAX_ACCEPTED_CAPABILITIES_V1,
    "a build must accept every capability list it may advertise",
);

impl ManifestCommon {
    /// At creation, the original field must also fit the oldest reader.
    /// Manifest validation already bounds the union at every publication.
    pub fn validate_advertised_capabilities(&self) -> Result<(), ManifestValidationError> {
        let actual = self.capabilities.original_len;
        if actual > MAX_ADVERTISED_CAPABILITIES_V1 {
            return Err(ManifestValidationError::TooMany {
                field: "capabilities",
                actual,
                maximum: MAX_ADVERTISED_CAPABILITIES_V1,
            });
        }
        Ok(())
    }
}

impl Hello {
    /// Refuses a requested list longer than the oldest Host in use accepts.
    /// A client checks it where it builds its hello. A hello_ack needs no
    /// check: it selects from the list its client asked for.
    pub fn validate_advertised_capabilities(&self) -> Result<(), FrameValidationError> {
        let actual = self.requested_capabilities.len();
        if actual > MAX_ADVERTISED_CAPABILITIES_V1 {
            return Err(FrameValidationError::TooMany {
                field: "hello.capabilities",
                actual,
                maximum: MAX_ADVERTISED_CAPABILITIES_V1,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::{
        ClaimLinkage, DiscoveryManifest, HostLifetimeIdentity, MANIFEST_SCHEMA_V1, ManifestLimits,
        SessionClass, StartingManifest,
    };
    use crate::{
        AttachMode, AuthorizationPosture, FrameBody, FrameCodec, FrameCodecError, FrameLimits,
        HelloAck, LifecycleState, PROTOCOL_V1, ProcessProof, RuntimeContext, SessionFence,
        VersionRange, WireFrame,
    };

    /// What every reader enforced before this module: the hello, hello_ack
    /// and discovery manifest validators of releases that predate #2037.
    const OLDER_READER_MAX_CAPABILITIES: usize = 64;

    fn capabilities(count: usize) -> Vec<String> {
        (0..count)
            .map(|index| format!("capability_{index}_v1"))
            .collect()
    }

    fn older_frame_reader() -> FrameCodec {
        FrameCodec::new(FrameLimits {
            max_capabilities: OLDER_READER_MAX_CAPABILITIES,
            ..FrameLimits::default()
        })
    }

    fn older_manifest_reader() -> ManifestLimits {
        ManifestLimits {
            max_capabilities: OLDER_READER_MAX_CAPABILITIES,
            ..ManifestLimits::default()
        }
    }

    fn fence() -> SessionFence {
        SessionFence {
            workspace_id: "workspace".into(),
            session_id: "session".into(),
            runner_principal: "principal".into(),
            runner_instance: "runner".into(),
            channel_epoch: 1,
            host_instance_id: "host".into(),
            terminal_epoch: "terminal".into(),
        }
    }

    fn hello(count: usize) -> Hello {
        Hello {
            supported_versions: VersionRange {
                minimum: PROTOCOL_V1,
                maximum: PROTOCOL_V1,
            },
            requested_capabilities: capabilities(count),
            expected_fence: fence(),
            requested_mode: AttachMode::Observer,
            reconnect_cursor: None,
            capability_token: "token".into(),
            authorization_proof_reference: None,
            initial_snapshot_profile: None,
            input_actor: None,
        }
    }

    fn hello_ack(count: usize) -> HelloAck {
        HelloAck {
            selected_version: PROTOCOL_V1,
            selected_capabilities: capabilities(count),
            actual_fence: fence(),
            host_build_version: "host-build".into(),
            lifecycle: LifecycleState::Observing,
            host_process: ProcessProof {
                process_id: 10,
                start_marker: "host-start".into(),
            },
            provider_process: None,
            earliest_retained_output_seq: 0,
            current_output_seq: 0,
            controller_generation: 0,
            authorization_posture: AuthorizationPosture::DaemonAuthorized,
        }
    }

    fn starting_manifest(count: usize) -> DiscoveryManifest {
        DiscoveryManifest::Starting(StartingManifest {
            common: ManifestCommon {
                schema_version: MANIFEST_SCHEMA_V1,
                host_build_version: "build".into(),
                supported_protocol: VersionRange {
                    minimum: PROTOCOL_V1,
                    maximum: PROTOCOL_V1,
                },
                capabilities: capabilities(count).into(),
                lifetime: HostLifetimeIdentity {
                    workspace_id: "workspace".into(),
                    session_id: "session".into(),
                    runner_principal: "principal".into(),
                    runner_instance: "runner".into(),
                    channel_epoch: 1,
                },
                host_instance_id: "host".into(),
                provider_id: "codex".into(),
                runtime_context: RuntimeContext::default(),
                claim_linkage: ClaimLinkage {
                    claim_id: None,
                    kickoff_action_id: None,
                },
                host_process: ProcessProof {
                    process_id: 10,
                    start_marker: "host-start".into(),
                },
                created_unix_ms: 1,
                session_class: SessionClass::Managed,
                session_name: None,
                retirement_policy: None,
                launch_program: None,
            },
            starting_unix_ms: 1,
        })
    }

    fn round_trip(codec: &FrameCodec, body: FrameBody) -> Result<FrameBody, FrameCodecError> {
        let bytes = FrameCodec::new(FrameLimits::default()).encode(&WireFrame {
            protocol_version: PROTOCOL_V1,
            frame_id: 1,
            body,
        })?;
        codec.decode(&bytes).map(|frame| frame.body)
    }

    fn refused_as_too_many(result: Result<FrameBody, FrameCodecError>, field: &str, count: usize) {
        match result {
            Err(FrameCodecError::Validation(FrameValidationError::TooMany {
                field: refused,
                actual,
                maximum: OLDER_READER_MAX_CAPABILITIES,
            })) if refused == field && actual == count => {}
            other => panic!("expected the older reader to refuse {field}, got {other:?}"),
        }
    }

    #[test]
    fn runtime_state_only_is_an_exclusive_read_only_request() {
        let mut request = hello(0);
        assert!(!request.requests_runtime_state_only());
        request.requested_capabilities = vec![
            "agent_runtime_state_only_v1".into(),
            "agent_runtime_state_v1".into(),
            "provider_conversation_identity_v1".into(),
        ];
        assert!(request.requests_runtime_state_only());
        assert!(request.valid_runtime_state_request());
        request.requested_mode = AttachMode::Controller;
        assert!(!request.valid_runtime_state_request());
        request.requested_mode = AttachMode::Observer;
        request.reconnect_cursor = Some(crate::ReconnectCursor {
            terminal_epoch: fence().terminal_epoch,
            after_output_seq: 1,
        });
        assert!(!request.valid_runtime_state_request());
        request.reconnect_cursor = None;
        request.initial_snapshot_profile = Some(crate::ScreenSnapshotProfile::Full);
        assert!(!request.valid_runtime_state_request());
    }

    #[test]
    fn runtime_state_only_ignores_unserved_names_without_granting_them() {
        let mut request = hello(0);
        let facts = [
            crate::AGENT_RUNTIME_STATE_ONLY_CAPABILITY,
            crate::AGENT_RUNTIME_STATE_CAPABILITY,
            crate::PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
            crate::PROVIDER_CONVERSATION_CONTINUATION_CAPABILITY,
            crate::WORKING_DIRECTORY_FRAME_CAPABILITY,
            crate::AGENT_IDENTITY_PROJECTION_CAPABILITY,
        ];
        for capability in [
            "future_agent_fact_v1",
            "screen_snapshot",
            "screen_snapshot_profile_v1",
            "live_output",
            "reconnect_resume_v1",
            "terminal_control",
            "terminal_input",
            "terminal_resize",
            "shared_terminal_input",
            "terminal_state_binary_v1",
            "terminal_viewport_projection_v1",
            "terminal_viewport_wheel_v1",
            "terminal_viewport_multipart_v1",
            "terminal_input_intent_v1",
            "terminal_preferred_width_v1",
            "terminal_history_find_v1",
            "terminal_draft_guarded_input_v1",
            "terminal_draft_guarded_keys_input_v1",
            "terminal_queued_message_key_v1",
            "terminal_draft_guarded_over_draft_input_v1",
            "terminal_attention_response_input_v1",
            "terminal_draft_resolution_input_v1",
            "initial_agent_prompt_v1",
            "agent_prompt_v1",
            "process_observed_agent_prompt_v1",
            "agent_prompt_while_working_v1",
            crate::MANAGED_AUTHORIZATION_GRANT_CAPABILITY,
            crate::LIMIT_MENU_DISMISS_CAPABILITY,
            crate::AGENT_STATE_REPORT_CAPABILITY,
            crate::SESSION_RETIREMENT_ADMIN_CAPABILITY,
        ] {
            request.requested_capabilities = facts.iter().map(|c| c.to_string()).collect();
            request.requested_capabilities.push(capability.into());
            assert!(request.valid_runtime_state_request(), "{capability}");
            request.restrict_runtime_state_capabilities();
            assert_eq!(request.requested_capabilities, facts, "{capability}");
        }
    }

    #[test]
    fn a_hello_and_its_ack_past_the_old_limit_reach_this_reader() {
        let reader = FrameCodec::new(FrameLimits::default());
        for count in [
            OLDER_READER_MAX_CAPABILITIES + 1,
            MAX_ACCEPTED_CAPABILITIES_V1,
        ] {
            assert_eq!(
                round_trip(&reader, FrameBody::Hello(hello(count))).unwrap(),
                FrameBody::Hello(hello(count)),
            );
            assert_eq!(
                round_trip(&reader, FrameBody::HelloAck(hello_ack(count))).unwrap(),
                FrameBody::HelloAck(hello_ack(count)),
            );
        }
    }

    #[test]
    fn an_older_reader_refuses_a_hello_or_ack_past_its_limit() {
        let count = OLDER_READER_MAX_CAPABILITIES + 1;
        let reader = older_frame_reader();
        refused_as_too_many(
            round_trip(&reader, FrameBody::Hello(hello(count))),
            "hello.capabilities",
            count,
        );
        refused_as_too_many(
            round_trip(&reader, FrameBody::HelloAck(hello_ack(count))),
            "hello_ack.capabilities",
            count,
        );
        round_trip(
            &reader,
            FrameBody::Hello(hello(OLDER_READER_MAX_CAPABILITIES)),
        )
        .unwrap();
    }

    #[test]
    fn no_reader_accepts_more_than_its_limit() {
        let count = MAX_ACCEPTED_CAPABILITIES_V1 + 1;
        let frame = |body| WireFrame {
            protocol_version: PROTOCOL_V1,
            frame_id: 1,
            body,
        };
        assert_eq!(
            frame(FrameBody::Hello(hello(count))).validate(&FrameLimits::default()),
            Err(FrameValidationError::TooMany {
                field: "hello.capabilities",
                actual: count,
                maximum: MAX_ACCEPTED_CAPABILITIES_V1,
            })
        );
        assert_eq!(
            frame(FrameBody::HelloAck(hello_ack(count))).validate(&FrameLimits::default()),
            Err(FrameValidationError::TooMany {
                field: "hello_ack.capabilities",
                actual: count,
                maximum: MAX_ACCEPTED_CAPABILITIES_V1,
            })
        );
        assert_eq!(
            starting_manifest(count).validate(&ManifestLimits::default()),
            Err(ManifestValidationError::TooMany {
                field: "capabilities",
                actual: count,
                maximum: MAX_ACCEPTED_CAPABILITIES_V1,
            })
        );
    }

    #[test]
    fn a_manifest_past_the_old_limit_reaches_this_reader_and_not_an_older_one() {
        let count = OLDER_READER_MAX_CAPABILITIES + 1;
        let manifest = starting_manifest(count);
        let written = serde_json::to_vec(&manifest).unwrap();
        let read = serde_json::from_slice::<DiscoveryManifest>(&written).unwrap();

        read.validate(&ManifestLimits::default()).unwrap();
        starting_manifest(MAX_ACCEPTED_CAPABILITIES_V1)
            .validate(&ManifestLimits::default())
            .unwrap();
        assert_eq!(
            read.validate(&older_manifest_reader()),
            Err(ManifestValidationError::TooMany {
                field: "capabilities",
                actual: count,
                maximum: OLDER_READER_MAX_CAPABILITIES,
            })
        );
    }

    #[test]
    fn a_manifest_counts_the_union_once_and_preserves_the_original_field() {
        let original = starting_manifest(64);
        let mut wire = serde_json::to_value(&original).unwrap();
        let first = wire["manifest"]["common"]["capabilities"].clone();
        // Include all 64 original names again, and repeat one new name.
        let mut extra = capabilities(256);
        extra.push("capability_255_v1".into());
        wire["manifest"]["common"]["additional_capabilities"] = serde_json::json!(extra);
        let read: DiscoveryManifest = serde_json::from_value(wire.clone()).unwrap();
        read.validate(&ManifestLimits::default()).unwrap();
        read.common().validate_advertised_capabilities().unwrap();
        assert!(read.common().lists_capability("capability_255_v1"));
        assert_eq!(&*read.common().capabilities, capabilities(256));
        let saved = serde_json::to_value(&read).unwrap();
        let common = &saved["manifest"]["common"];
        assert_eq!(common["capabilities"], first);
        assert_eq!(
            common["additional_capabilities"],
            serde_json::json!(&capabilities(256)[64..])
        );

        wire["manifest"]["common"]["additional_capabilities"] =
            serde_json::json!(capabilities(257));
        let past: DiscoveryManifest = serde_json::from_value(wire).unwrap();
        assert_eq!(
            past.validate(&ManifestLimits::default()),
            Err(ManifestValidationError::TooMany {
                field: "capabilities",
                actual: 257,
                maximum: 256,
            })
        );
    }

    #[test]
    fn the_second_field_does_not_fill_spare_slots_in_the_first() {
        let mut wire = serde_json::to_value(starting_manifest(1)).unwrap();
        wire["manifest"]["common"]["additional_capabilities"] = serde_json::json!(["new_v1"]);
        let read: DiscoveryManifest = serde_json::from_value(wire.clone()).unwrap();
        assert!(read.common().lists_capability("new_v1"));
        assert_eq!(serde_json::to_value(read).unwrap(), wire);
        wire["manifest"]["common"]["additional_capabilities"] = serde_json::json!([""]);
        let invalid: DiscoveryManifest = serde_json::from_value(wire).unwrap();
        assert!(invalid.validate(&ManifestLimits::default()).is_err());
    }

    #[test]
    fn a_build_lists_no_more_than_the_oldest_reader_accepts() {
        let fits = MAX_ADVERTISED_CAPABILITIES_V1;
        let past = MAX_ADVERTISED_CAPABILITIES_V1 + 1;

        hello(fits).validate_advertised_capabilities().unwrap();
        starting_manifest(fits)
            .common()
            .validate_advertised_capabilities()
            .unwrap();
        assert_eq!(
            hello(past).validate_advertised_capabilities(),
            Err(FrameValidationError::TooMany {
                field: "hello.capabilities",
                actual: past,
                maximum: MAX_ADVERTISED_CAPABILITIES_V1,
            })
        );
        assert_eq!(
            starting_manifest(past)
                .common()
                .validate_advertised_capabilities(),
            Err(ManifestValidationError::TooMany {
                field: "capabilities",
                actual: past,
                maximum: MAX_ADVERTISED_CAPABILITIES_V1,
            })
        );
    }

    #[test]
    fn what_a_build_lists_today_is_what_older_readers_accept() {
        assert_eq!(
            MAX_ADVERTISED_CAPABILITIES_V1,
            OLDER_READER_MAX_CAPABILITIES
        );
    }
}
