//! A person's answers to an agent's question: what a surface asks for to send
//! them, and the connection on which the hook that waits for them gets them.
#[cfg(feature = "terminal-state-stream")]
use super::ConnectionOptions;
#[cfg(any(unix, windows))]
use super::{
    AttachContext, DEFAULT_HANDSHAKE_TIMEOUT, HandshakeReadBudget, frame_kind_name,
    manifest_attach_context, read_handshake_frame, session_scope, validate_hello_ack,
    validate_manifest_process_proofs,
};
#[cfg(any(unix, windows))]
use crate::{ClientError, error::host_refused, transport::AttachedTransport};
#[cfg(any(unix, windows))]
use hmux_host::local_discovery::DiscoveryManifest;
#[cfg(any(unix, windows))]
use hmux_session_protocol::{
    AGENT_QUESTION_WAIT_CAPABILITY, AgentQuestionWait, AgentQuestionWaitOutcome, AttachMode,
    FrameBody, FrameCodec, FrameLimits, Hello, MANAGED_AUTHORIZATION_GRANT_CAPABILITY, PROTOCOL_V1,
    VersionRange, WireFrame,
};
#[cfg(any(unix, windows))]
use std::time::Instant;

#[cfg(feature = "terminal-state-stream")]
impl ConnectionOptions {
    /// Requests attention responses on this writable surface. Older Hosts
    /// omit the optional selection; an answer then refuses before writing
    /// instead of degrading to unfenced keys.
    #[must_use]
    pub fn with_terminal_attention_response_input(self) -> Self {
        self.with_writable_surface_capability(
            hmux_runtime_contract::TERMINAL_ATTENTION_RESPONSE_INPUT_CAPABILITY,
        )
    }

    /// Requests attention responses that carry the person's answers for the
    /// hook that waits for them. Older Hosts omit the optional selection;
    /// answers then refuse before anything is sent.
    #[must_use]
    pub fn with_terminal_attention_answers_input(self) -> Self {
        self.with_writable_surface_capability(
            hmux_runtime_contract::TERMINAL_ATTENTION_ANSWERS_INPUT_CAPABILITY,
        )
    }
}

/// Waits on the Host of `manifest` for the answers to the question that event
/// `source_sequence` reported. The handshake is bounded; the wait after it
/// lasts until the Host says how it ended, or is gone.
#[cfg(any(unix, windows))]
pub(crate) fn wait_for_question_answers(
    manifest: &DiscoveryManifest,
    source_sequence: u64,
    authorization_proof_reference: Option<String>,
) -> Result<AgentQuestionWaitOutcome, ClientError> {
    let AttachContext {
        endpoint,
        capability_token,
        expected_fence,
        expected_processes,
        exited: _,
    } = manifest_attach_context(manifest)?;
    let budget = HandshakeReadBudget {
        completion_timeout: DEFAULT_HANDSHAKE_TIMEOUT,
        deadline: Instant::now().checked_add(DEFAULT_HANDSHAKE_TIMEOUT),
    };
    let AttachedTransport {
        mut reader,
        mut writer,
        interrupt: _,
        attestation,
    } = crate::transport::dial_local_endpoint(
        std::path::Path::new(&endpoint.address),
        session_scope(&expected_fence),
        budget.deadline,
    )?;
    let codec = FrameCodec::new(FrameLimits::default());
    let frame = |frame_id, body| {
        codec.encode(&WireFrame {
            protocol_version: PROTOCOL_V1,
            frame_id,
            body,
        })
    };
    let hello = frame(
        1,
        FrameBody::Hello(Hello {
            supported_versions: VersionRange {
                minimum: PROTOCOL_V1,
                maximum: PROTOCOL_V1,
            },
            requested_capabilities: vec![
                AGENT_QUESTION_WAIT_CAPABILITY.into(),
                MANAGED_AUTHORIZATION_GRANT_CAPABILITY.into(),
            ],
            expected_fence: expected_fence.clone(),
            requested_mode: AttachMode::Observer,
            reconnect_cursor: None,
            capability_token,
            authorization_proof_reference,
            initial_snapshot_profile: None,
            input_actor: None,
        }),
    )?;
    writer.write_frame_before(&hello, budget.deadline)?;
    let ack = match read_handshake_frame(reader.as_mut(), &codec, "hello_ack", budget)?.body {
        FrameBody::HelloAck(ack) => ack,
        FrameBody::Error(error) => return Err(host_refused(error)),
        other => {
            return Err(ClientError::UnexpectedFrame {
                expected: "hello_ack",
                actual: frame_kind_name(&other),
            });
        }
    };
    let required = [AGENT_QUESTION_WAIT_CAPABILITY];
    validate_hello_ack(&expected_fence, &required, &ack, &attestation)?;
    validate_manifest_process_proofs(&expected_processes, &ack)?;

    // One wait per connection, so its name needs to be unique only there.
    let request_id = "question-wait";
    let wait = AgentQuestionWait {
        request_id: request_id.into(),
        source_sequence,
    };
    let wait = frame(2, FrameBody::AgentQuestionWait(wait))?;
    writer.write_frame_before(&wait, budget.deadline)?;
    reader.wait_readable(None)?;
    reader.set_completion_timeout(Some(DEFAULT_HANDSHAKE_TIMEOUT));
    let Some(result) = reader.read_frame(&codec)? else {
        return Err(ClientError::transport(
            "hmux_question_wait_host_gone",
            "the Hmux Host was gone before it had an answer",
        ));
    };
    match result.into_valid()?.body {
        FrameBody::AgentQuestionWaitResult(result) if result.request_id == request_id => {
            Ok(result.outcome)
        }
        FrameBody::Error(error) => Err(host_refused(error)),
        other => Err(ClientError::UnexpectedFrame {
            expected: "agent_question_wait_result",
            actual: frame_kind_name(&other),
        }),
    }
}

#[cfg(all(test, unix, feature = "local-runtime"))]
mod tests {
    use super::*;
    use crate::report_agent_state::tests::session_listening_at;
    use hmux_session_protocol::{
        AgentQuestionWaitResult, AuthorizationPosture, HelloAck, LifecycleState, NoAnswerReason,
        ProcessProof,
    };
    use std::io::Write;
    use std::os::unix::net::UnixListener;
    use std::thread::JoinHandle;

    /// A Host that takes one wait and answers it with `outcome`, or leaves
    /// without a word. Returns the hello and the wait it was sent.
    fn waited_on(
        outcome: Option<AgentQuestionWaitOutcome>,
    ) -> (
        Result<AgentQuestionWaitOutcome, ClientError>,
        Hello,
        AgentQuestionWait,
    ) {
        let directory = tempfile::TempDir::new().unwrap();
        let socket = directory.path().join("host.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let session = session_listening_at(
            vec![AGENT_QUESTION_WAIT_CAPABILITY.into()],
            socket.to_str().unwrap(),
        );
        let actual_fence = session.descriptor().fence().unwrap();
        let host: JoinHandle<(FrameBody, FrameBody)> = std::thread::spawn(move || {
            let codec = FrameCodec::new(FrameLimits::default());
            let (mut client, _) = listener.accept().unwrap();
            let mut reading = client.try_clone().unwrap();
            let hello = codec.read_for_dispatch(&mut reading).unwrap();
            let process = |process_id, start_marker: &str| ProcessProof {
                process_id,
                start_marker: start_marker.into(),
            };
            let mut send = |frame_id, body| {
                let frame = codec.encode(&WireFrame {
                    protocol_version: PROTOCOL_V1,
                    frame_id,
                    body,
                });
                client.write_all(&frame.unwrap()).unwrap();
            };
            send(
                1,
                FrameBody::HelloAck(HelloAck {
                    selected_version: PROTOCOL_V1,
                    selected_capabilities: vec![AGENT_QUESTION_WAIT_CAPABILITY.into()],
                    actual_fence,
                    host_build_version: "test".into(),
                    lifecycle: LifecycleState::Observing,
                    host_process: process(10, "host-start"),
                    provider_process: Some(process(11, "provider-start")),
                    earliest_retained_output_seq: 1,
                    current_output_seq: 1,
                    controller_generation: 1,
                    authorization_posture: AuthorizationPosture::StandaloneLocalOwner,
                }),
            );
            let wait = codec.read_for_dispatch(&mut reading).unwrap();
            if let (Some(outcome), FrameBody::AgentQuestionWait(wait)) =
                (outcome, &wait.frame().body)
            {
                let result = AgentQuestionWaitResult {
                    request_id: wait.request_id.clone(),
                    outcome,
                };
                send(2, FrameBody::AgentQuestionWaitResult(result));
            }
            (hello.frame().body.clone(), wait.frame().body.clone())
        });
        let waited = session.wait_for_question_answers(7, None);
        let (FrameBody::Hello(hello), FrameBody::AgentQuestionWait(wait)) = host.join().unwrap()
        else {
            panic!("a waiting hook sends its hello and its wait");
        };
        (waited, hello, wait)
    }

    #[test]
    fn a_hook_asks_for_its_wait_alone_and_gets_the_hosts_word() {
        let outcome = AgentQuestionWaitOutcome::NotAnswered {
            reason: NoAnswerReason::TerminalInput,
        };
        let (waited, hello, wait) = waited_on(Some(outcome.clone()));
        assert_eq!(waited.unwrap(), outcome);
        assert_eq!(wait.source_sequence, 7);
        assert_eq!(hello.requested_mode, AttachMode::Observer);
        assert_eq!(
            hello.requested_capabilities,
            [
                AGENT_QUESTION_WAIT_CAPABILITY,
                MANAGED_AUTHORIZATION_GRANT_CAPABILITY
            ]
        );
    }

    #[test]
    fn a_wait_ends_when_the_host_is_gone() {
        let (waited, _, _) = waited_on(None);
        assert_eq!(waited.unwrap_err().code(), "hmux_question_wait_host_gone");
    }

    #[test]
    fn an_older_host_is_not_asked_for_a_wait_it_does_not_know() {
        let session =
            session_listening_at(vec!["screen_snapshot".into()], "/nonexistent/host.sock");
        let waited = session.wait_for_question_answers(7, None);
        assert!(matches!(
            waited,
            Err(ClientError::MissingCapability {
                capability: AGENT_QUESTION_WAIT_CAPABILITY,
            })
        ));
    }
}
