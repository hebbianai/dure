//! A managed report whose Host answers late, never, or with a refusal
//! (#3588). The Host stand-in decides by what the reporter does next, a new
//! connection or a closed one, and never by how long it slept.
use super::*;
use crate::error::HostErrorCode;
use crate::managed_attach::tests::{fence, managed_manifest};
use hmux_host::local_discovery::DiscoveryManifest;
use hmux_runtime_contract::{
    ManagedAttachBrokerResponse, ManagedAttachReceipt, write_managed_attach_response,
};
use hmux_session_protocol::{
    AgentStateReportReceipt, AuthorizationPosture, ErrorCode, ErrorFrame, FrameCodec, FrameLimits,
    HelloAck, LifecycleState, PROTOCOL_V1, ProcessProof, RetryPosture, ScreenSnapshot,
    ScreenSnapshotEncoding, WireFrame,
};
use std::io::ErrorKind;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::thread::JoinHandle;

/// Long enough for a second try on any machine.
const AMPLE: Duration = Duration::from_secs(60);

/// What the Host stand-in does with one connection.
#[derive(Clone, Copy)]
enum Answer {
    /// Leaves the hello unanswered until the reporter gives up on it.
    LeavesHello,
    RefusesHello(ErrorCode),
    /// Closes the connection as an ending Host does.
    Closes,
    AppliesReport,
    /// Applies the report and answers only after a receipt's own deadline.
    AppliesReportLate,
    /// Takes the report and never answers it.
    TakesReport,
}

/// What reached the Host over one connection.
struct Received {
    proof: Option<String>,
    reports: usize,
}

struct Fixture {
    root: tempfile::TempDir,
    manifest: DiscoveryManifest,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut manifest = managed_manifest(&root.path().join("host.sock"));
        if let DiscoveryManifest::Ready(ready) = &mut manifest {
            ready
                .common
                .capabilities
                .push(AGENT_STATE_REPORT_CAPABILITY.into());
        }
        // Each run of the attach broker answers with the next response and a
        // grant of its own, as a grant authorizes one hello.
        crate::fixture_executable::write_fixture_executable(
            root.path().join("runtime"),
            "#!/bin/sh\nroot=${0%/*}\necho run >> \"$root/runs\"\nrun=$(($(wc -l < \"$root/runs\")))\ncat \"$root/response-$run\" || exit 1\ncat > /dev/null\n",
        );
        let fixture = Self { root, manifest };
        for run in 1..=9 {
            fixture.broker_answers(
                run,
                &ManagedAttachBrokerResponse::prepared(
                    ManagedAttachReceipt::new(
                        format!("transaction-{run}"),
                        "session-1",
                        "workspace-1",
                        fixture.manifest.clone(),
                        format!("grant-{run}"),
                    )
                    .unwrap(),
                ),
            );
        }
        fixture
    }

    fn path(&self) -> &Path {
        self.root.path()
    }

    fn broker_answers(&self, run: usize, response: &ManagedAttachBrokerResponse) {
        let mut bytes = Vec::new();
        write_managed_attach_response(&mut bytes, response).unwrap();
        std::fs::write(self.path().join(format!("response-{run}")), bytes).unwrap();
    }

    fn broker_runs(&self) -> usize {
        std::fs::read_to_string(self.path().join("runs"))
            .unwrap()
            .lines()
            .count()
    }

    /// Serves one connection per answer, then stops listening.
    fn host(&self, answers: Vec<Answer>) -> JoinHandle<Vec<Received>> {
        let listener = UnixListener::bind(self.path().join("host.sock")).unwrap();
        let fence = fence(&self.manifest);
        std::thread::spawn(move || {
            answers
                .into_iter()
                .map(|answer| serve(&listener, answer, &fence))
                .collect()
        })
    }

    fn report(&self, bound: Duration) -> Result<AgentStateReportOutcome, ClientError> {
        ManagedAgentStateReporter::new(self.path().join("runtime"), self.path())
            .report_agent_state_within(
                ManagedAttachRequest::new("session-1", "workspace-1").unwrap(),
                AgentStateReport {
                    identity_only: false,
                    conversation_identity: None,
                    ..AgentStateReport::identity_only(ProviderConversationIdentity {
                        provider_id: "codex".into(),
                        conversation_id: "conversation-1".into(),
                        previous_conversation_id: None,
                        expected_fence: None,
                    })
                },
                None,
                bound,
            )
    }
}

fn serve(listener: &UnixListener, answer: Answer, fence: &SessionFence) -> Received {
    let (mut stream, _) = listener.accept().unwrap();
    let codec = FrameCodec::new(FrameLimits::default());
    let FrameBody::Hello(hello) = codec.read_from(&mut stream).unwrap().body else {
        panic!("a reporter begins with Hello");
    };
    let mut received = Received {
        proof: hello.authorization_proof_reference,
        reports: 0,
    };
    let mut frame_id = 0;
    let mut send = |stream: &mut UnixStream, body| {
        frame_id += 1;
        codec
            .write_to(
                stream,
                &WireFrame {
                    protocol_version: PROTOCOL_V1,
                    frame_id,
                    body,
                },
            )
            .unwrap();
    };
    match answer {
        Answer::Closes => return received,
        Answer::LeavesHello => {}
        Answer::RefusesHello(code) => send(
            &mut stream,
            FrameBody::Error(ErrorFrame {
                origin_code: None,
                code,
                message: "refused by the Host stand-in".into(),
                retry: RetryPosture::Reconnect,
                required_capability: None,
                supported_versions: None,
                in_reply_to_request_id: None,
            }),
        ),
        Answer::AppliesReport | Answer::AppliesReportLate | Answer::TakesReport => {
            send(&mut stream, FrameBody::HelloAck(hello_ack(fence)));
            send(&mut stream, FrameBody::ScreenSnapshot(snapshot(fence)));
        }
    }
    // Reads on until the reporter leaves.
    while let Ok(frame) = codec.read_from(&mut stream) {
        let FrameBody::AgentStateReport(report) = frame.body else {
            continue;
        };
        received.reports += 1;
        if matches!(answer, Answer::TakesReport) {
            continue;
        }
        if matches!(answer, Answer::AppliesReportLate) && left_before_late_receipt(&stream) {
            break;
        }
        send(
            &mut stream,
            FrameBody::AgentStateReportReceipt(AgentStateReportReceipt {
                request_id: report.request_id,
                outcome: HostAgentStateReportOutcome::Applied,
                provider_conversation_identity: None,
            }),
        );
    }
    received
}

/// Holds a receipt back past the deadline a receipt has of its own. True when
/// the reporter hangs up first.
fn left_before_late_receipt(stream: &UnixStream) -> bool {
    use std::io::Read;
    stream
        .set_read_timeout(Some(REPORT_RECEIPT_TIMEOUT + Duration::from_millis(200)))
        .unwrap();
    let waited = (&*stream).read(&mut [0]);
    stream.set_read_timeout(None).unwrap();
    match waited {
        Err(error) if error.kind() == ErrorKind::WouldBlock => false,
        Ok(0) | Err(_) => true,
        Ok(_) => panic!("a reporter sends nothing while it waits for its receipt"),
    }
}

fn hello_ack(fence: &SessionFence) -> HelloAck {
    HelloAck {
        selected_version: PROTOCOL_V1,
        selected_capabilities: vec![
            "screen_snapshot".into(),
            "live_output".into(),
            AGENT_STATE_REPORT_CAPABILITY.into(),
        ],
        actual_fence: fence.clone(),
        host_build_version: "host-build".into(),
        lifecycle: LifecycleState::Observing,
        host_process: ProcessProof {
            process_id: 100,
            start_marker: "host-start".into(),
        },
        provider_process: Some(ProcessProof {
            process_id: 101,
            start_marker: "provider-start".into(),
        }),
        earliest_retained_output_seq: 1,
        current_output_seq: 1,
        controller_generation: 0,
        authorization_posture: AuthorizationPosture::DaemonAuthorized,
    }
}

fn snapshot(fence: &SessionFence) -> ScreenSnapshot {
    ScreenSnapshot {
        fence: fence.clone(),
        sequence_through: 1,
        rows: 24,
        columns: 80,
        encoding: ScreenSnapshotEncoding::AnsiRedrawV1,
        controller_input_pending: None,
        semantic_idle_ms: None,
        repaint_bytes: b"managed-screen".to_vec(),
        alternate_screen: false,
        cursor_visible: true,
        truncated: false,
        working_directory: None,
        execution_location: None,
        agent_identity: None,
        agent_runtime_state: None,
        provider_conversation_identity: None,
        process_load: None,
        recovered_presentation: None,
        actual_profile: None,
        in_reply_to_request_id: None,
    }
}

#[test]
fn a_hello_answered_late_is_tried_again_with_a_grant_of_its_own() {
    let fixture = Fixture::new();
    let host = fixture.host(vec![Answer::LeavesHello, Answer::AppliesReport]);

    let outcome = fixture.report(AMPLE).unwrap();

    assert_eq!(outcome, AgentStateReportOutcome::Applied);
    let received = host.join().unwrap();
    assert_eq!(received[0].proof.as_deref(), Some("grant-1"));
    assert_eq!(received[1].proof.as_deref(), Some("grant-2"));
    assert_eq!((received[0].reports, received[1].reports), (0, 1));
}

#[test]
fn a_host_that_never_answers_ends_the_report_at_its_bound() {
    let fixture = Fixture::new();
    // Listens, so the hello is delivered, and accepts nobody.
    let _host = UnixListener::bind(fixture.path().join("host.sock")).unwrap();
    // More than one hello deadline, less than two.
    let bound = Duration::from_secs(4);
    let started = Instant::now();

    let error = fixture.report(bound).unwrap_err();

    assert!(error.missed_deadline(), "{error:?}");
    assert!(started.elapsed() >= bound, "gave up before its bound");
    assert!(fixture.broker_runs() >= 2, "one try only");
}

#[test]
fn a_refusal_is_not_repeated() {
    for (code, refused) in [
        (
            ErrorCode::AuthorizationDenied,
            HostErrorCode::AuthorizationDenied,
        ),
        // At its connection cap a Host answers, and says no.
        (ErrorCode::ResourceLimit, HostErrorCode::ResourceLimit),
    ] {
        let fixture = Fixture::new();
        let host = fixture.host(vec![Answer::RefusesHello(code)]);

        let error = fixture.report(AMPLE).unwrap_err();

        assert!(
            matches!(&error, ClientError::HostRefused { code, .. } if *code == refused),
            "{error:?}"
        );
        assert_eq!(fixture.broker_runs(), 1);
        assert_eq!(host.join().unwrap()[0].reports, 0);
    }
}

#[test]
fn a_host_that_is_gone_fails_the_first_try() {
    let fixture = Fixture::new();
    let error = fixture.report(AMPLE).unwrap_err();
    assert_eq!(error.code(), "hmux_endpoint_unavailable");
    assert_eq!(fixture.broker_runs(), 1);

    let fixture = Fixture::new();
    let host = fixture.host(vec![Answer::Closes]);
    fixture.report(AMPLE).unwrap_err();
    assert_eq!(fixture.broker_runs(), 1);
    host.join().unwrap();
}

#[test]
fn a_late_receipt_is_waited_for_and_the_report_sent_once() {
    let fixture = Fixture::new();
    let host = fixture.host(vec![Answer::AppliesReportLate]);

    let outcome = fixture.report(AMPLE);

    assert_eq!(host.join().unwrap()[0].reports, 1);
    assert_eq!(outcome.unwrap(), AgentStateReportOutcome::Applied);
    assert_eq!(fixture.broker_runs(), 1);
}

#[test]
fn a_report_without_a_receipt_is_not_sent_again() {
    let fixture = Fixture::new();
    let host = fixture.host(vec![Answer::TakesReport]);

    let error = fixture.report(Duration::from_secs(4)).unwrap_err();

    assert!(error.missed_deadline(), "{error:?}");
    assert_eq!(fixture.broker_runs(), 1);
    assert_eq!(host.join().unwrap()[0].reports, 1);
}

/// The broker asks the Host for the grant over a hello of its own, before the
/// report has one.
#[test]
fn a_grant_the_host_did_not_answer_in_time_is_asked_for_again() {
    let late = ClientError::Io {
        operation: "hello_ack",
        source: std::io::Error::new(ErrorKind::TimedOut, "no Hmux frame arrived"),
    };
    let gone = ClientError::EndpointUnavailable {
        source: std::io::Error::from(ErrorKind::ConnectionRefused),
    };
    let refused = |error: &ClientError| {
        ManagedAttachBrokerResponse::refused(
            crate::managed_attach_refusal_code(error),
            error.to_string(),
        )
    };

    let fixture = Fixture::new();
    fixture.broker_answers(1, &refused(&late));
    let host = fixture.host(vec![Answer::AppliesReport]);
    assert_eq!(
        fixture.report(AMPLE).unwrap(),
        AgentStateReportOutcome::Applied
    );
    assert_eq!(fixture.broker_runs(), 2);
    assert_eq!(host.join().unwrap()[0].reports, 1);

    let fixture = Fixture::new();
    fixture.broker_answers(1, &refused(&gone));
    let error = fixture.report(AMPLE).unwrap_err();
    assert_eq!(error.code(), "hmux_managed_attach_refused");
    assert_eq!(fixture.broker_runs(), 1);
}
