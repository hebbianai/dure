//! A Host stand-in that answers late, never, or with a refusal (#3588), and
//! the attach broker that leads a managed reporter to it. The Host decides by
//! what the reporter does next, a new connection or a closed one, and never by
//! how long it slept.
//!
//! The control plane's tests include this file by path, for the callers of the
//! reporter that live there.

use crate::fixture_executable::write_fixture_executable;
use hmux_host::local_discovery::{
    ClaimLinkage, DiscoveryManifest, HostLifetimeIdentity, LocalEndpoint, LocalEndpointKind,
    ManifestCommon, ReadyManifest, SessionClass,
};
use hmux_runtime_contract::{
    ManagedAttachBrokerResponse, ManagedAttachReceipt, write_managed_attach_response,
};
use hmux_session_protocol::{
    AGENT_PROGRESS_CAPABILITY, AGENT_STATE_REPORT_CAPABILITY,
    AGENT_STATE_REPORT_COMPLETION_ID_CAPABILITY, AgentStateReport, AgentStateReportOutcome,
    AgentStateReportReceipt, AuthorizationPosture, ErrorCode, ErrorFrame,
    FENCED_PROVIDER_CONVERSATION_IDENTITY_REPORT_CAPABILITY, FrameBody, FrameCodec, FrameLimits,
    HelloAck, LifecycleState, PROTOCOL_V1, PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
    PROVIDER_CONVERSATION_IDENTITY_ONLY_REPORT_CAPABILITY, ProcessProof,
    ProviderConversationIdentityProjection, ProviderConversationIdentitySource, RetryPosture,
    RuntimeContext, ScreenSnapshot, ScreenSnapshotEncoding, SessionFence, VersionRange, WireFrame,
};
use std::io::{ErrorKind, Read};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::Duration;

/// What the Host of a [`Fixture`] says it takes.
const CAPABILITIES: &[&str] = &[
    "screen_snapshot",
    "live_output",
    AGENT_STATE_REPORT_CAPABILITY,
    AGENT_STATE_REPORT_COMPLETION_ID_CAPABILITY,
    AGENT_PROGRESS_CAPABILITY,
    PROVIDER_CONVERSATION_IDENTITY_CAPABILITY,
    PROVIDER_CONVERSATION_IDENTITY_ONLY_REPORT_CAPABILITY,
    FENCED_PROVIDER_CONVERSATION_IDENTITY_REPORT_CAPABILITY,
];

/// What the Host stand-in does with one connection.
#[derive(Clone, Copy)]
pub(crate) enum Answer {
    /// Leaves the hello unanswered until the reporter gives up on it.
    LeavesHello,
    RefusesHello(ErrorCode),
    /// Closes the connection as an ending Host does.
    Closes,
    AppliesReport,
    /// Applies the report and holds the receipt back for this long.
    AppliesReportLate(Duration),
    /// Takes the report and never answers it.
    TakesReport,
}

/// What reached the Host over one connection.
pub(crate) struct Received {
    pub(crate) proof: Option<String>,
    pub(crate) reports: usize,
    /// The reports themselves, in the order they came.
    pub(crate) delivered: Vec<AgentStateReport>,
}

pub(crate) struct Fixture {
    root: tempfile::TempDir,
    manifest: DiscoveryManifest,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let manifest = managed_manifest(&root.path().join("host.sock"), CAPABILITIES);
        // Each run of the attach broker answers with the next response and a
        // grant of its own, as a grant authorizes one hello.
        write_fixture_executable(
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

    /// The program a reporter runs as its runtime.
    pub(crate) fn runtime(&self) -> PathBuf {
        self.path().join("runtime")
    }

    /// The generation the Host runs.
    pub(crate) fn fence(&self) -> SessionFence {
        fence(&self.manifest)
    }

    pub(crate) fn path(&self) -> &Path {
        self.root.path()
    }

    pub(crate) fn broker_answers(&self, run: usize, response: &ManagedAttachBrokerResponse) {
        let mut bytes = Vec::new();
        write_managed_attach_response(&mut bytes, response).unwrap();
        std::fs::write(self.path().join(format!("response-{run}")), bytes).unwrap();
    }

    pub(crate) fn broker_runs(&self) -> usize {
        std::fs::read_to_string(self.path().join("runs"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    /// Serves one connection per answer, then stops listening.
    pub(crate) fn host(&self, answers: Vec<Answer>) -> JoinHandle<Vec<Received>> {
        let listener = UnixListener::bind(self.path().join("host.sock")).unwrap();
        let fence = self.fence();
        std::thread::spawn(move || {
            answers
                .into_iter()
                .map(|answer| serve(&listener, answer, &fence))
                .collect()
        })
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
        delivered: Vec::new(),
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
        Answer::AppliesReport | Answer::AppliesReportLate(_) | Answer::TakesReport => {
            send(
                &mut stream,
                FrameBody::HelloAck(hello_ack(fence, hello.requested_capabilities)),
            );
            send(&mut stream, FrameBody::ScreenSnapshot(snapshot(fence)));
        }
    }
    // Reads on until the reporter leaves.
    while let Ok(frame) = codec.read_from(&mut stream) {
        let FrameBody::AgentStateReport(report) = frame.body else {
            continue;
        };
        received.reports += 1;
        received.delivered.push(report.clone());
        if matches!(answer, Answer::TakesReport) {
            continue;
        }
        if let Answer::AppliesReportLate(held) = answer
            && left_before_late_receipt(&stream, held)
        {
            break;
        }
        send(
            &mut stream,
            FrameBody::AgentStateReportReceipt(AgentStateReportReceipt {
                request_id: report.request_id,
                outcome: AgentStateReportOutcome::Applied,
                provider_conversation_identity: report.conversation_identity.map(|identity| {
                    Box::new(ProviderConversationIdentityProjection {
                        fence: fence.clone(),
                        revision: 1,
                        observed_through_output_seq: 1,
                        provider_id: identity.provider_id,
                        conversation_id: identity.conversation_id,
                        source: ProviderConversationIdentitySource::ProviderEvent,
                    })
                }),
            }),
        );
    }
    received
}

/// Holds a receipt back. True when the reporter hangs up first.
fn left_before_late_receipt(stream: &UnixStream, held: Duration) -> bool {
    stream.set_read_timeout(Some(held)).unwrap();
    let waited = (&*stream).read(&mut [0]);
    stream.set_read_timeout(None).unwrap();
    match waited {
        Err(error) if error.kind() == ErrorKind::WouldBlock => false,
        Ok(0) | Err(_) => true,
        Ok(_) => panic!("a reporter sends nothing while it waits for its receipt"),
    }
}

fn hello_ack(fence: &SessionFence, requested: Vec<String>) -> HelloAck {
    HelloAck {
        selected_version: PROTOCOL_V1,
        selected_capabilities: requested,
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

pub(crate) fn managed_manifest(socket_path: &Path, capabilities: &[&str]) -> DiscoveryManifest {
    DiscoveryManifest::Ready(ReadyManifest {
        common: ManifestCommon {
            launch_program: None,
            schema_version: 1,
            host_build_version: "host-build".into(),
            supported_protocol: VersionRange {
                minimum: PROTOCOL_V1,
                maximum: PROTOCOL_V1,
            },
            capabilities: capabilities.iter().map(ToString::to_string).collect(),
            lifetime: HostLifetimeIdentity {
                workspace_id: "workspace-1".into(),
                session_id: "session-1".into(),
                runner_principal: "runner-1".into(),
                runner_instance: "instance-1".into(),
                channel_epoch: 1,
            },
            host_instance_id: "host-1".into(),
            provider_id: "codex".into(),
            runtime_context: RuntimeContext::default(),
            claim_linkage: ClaimLinkage {
                claim_id: Some("claim-1".into()),
                kickoff_action_id: None,
            },
            host_process: ProcessProof {
                process_id: 100,
                start_marker: "host-start".into(),
            },
            created_unix_ms: 1,
            session_class: SessionClass::Managed,
            session_name: None,
            retirement_policy: None,
        },
        provider_process: ProcessProof {
            process_id: 101,
            start_marker: "provider-start".into(),
        },
        terminal_epoch: "terminal-1".into(),
        ready_output_seq: 1,
        endpoint: LocalEndpoint {
            kind: LocalEndpointKind::UnixSocket,
            address: socket_path.to_string_lossy().into_owned(),
        },
        capability_token: "capability-secret".into(),
        ready_unix_ms: 2,
    })
}

pub(crate) fn fence(manifest: &DiscoveryManifest) -> SessionFence {
    let common = manifest.common();
    SessionFence {
        workspace_id: common.lifetime.workspace_id.clone(),
        session_id: common.lifetime.session_id.clone(),
        runner_principal: common.lifetime.runner_principal.clone(),
        runner_instance: common.lifetime.runner_instance.clone(),
        channel_epoch: common.lifetime.channel_epoch,
        host_instance_id: common.host_instance_id.clone(),
        terminal_epoch: "terminal-1".into(),
    }
}
