#![cfg(windows)]

use hmux_client::{LocalAttachRole, LocalSession};
use hmux_host::local_discovery::{
    ClaimLinkage, DiscoveryManifest, HostLifetimeIdentity, LocalEndpoint, LocalEndpointKind,
    ManifestCommon, ReadyManifest, SessionClass,
};
use hmux_local_platform::local_peer_identity::current_user_identity;
use hmux_local_platform::peer_attestation::SessionScope;
use hmux_local_platform::transport::FrameWriter;
use hmux_local_platform::transport::windows_named_pipe::WindowsNamedPipeListener;
use hmux_session_protocol::{
    AuthorizationPosture, FrameBody, FrameCodec, FrameLimits, Hello, HelloAck, LifecycleState,
    PROTOCOL_V1, ProcessProof, RuntimeContext, SHARED_TERMINAL_INPUT_CAPABILITY, ScreenSnapshot,
    ScreenSnapshotEncoding, SessionFence, VersionRange, WireFrame,
};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static NEXT_PIPE: AtomicU64 = AtomicU64::new(1);
const CAPABILITY_TOKEN: &str = "windows-native-attach-secret";

fn fence() -> SessionFence {
    SessionFence {
        workspace_id: "workspace-1".into(),
        session_id: "session-1".into(),
        runner_principal: "runner".into(),
        runner_instance: "runner-1".into(),
        channel_epoch: 1,
        host_instance_id: "host-1".into(),
        terminal_epoch: "terminal-1".into(),
    }
}

fn process() -> ProcessProof {
    ProcessProof {
        process_id: std::process::id(),
        start_marker: "windows-native-fixture".into(),
    }
}

fn manifest(address: String) -> DiscoveryManifest {
    DiscoveryManifest::Ready(ReadyManifest {
        common: ManifestCommon {
            schema_version: 1,
            host_build_version: "test".into(),
            supported_protocol: VersionRange {
                minimum: PROTOCOL_V1,
                maximum: PROTOCOL_V1,
            },
            capabilities: vec![
                "screen_snapshot".into(),
                "live_output".into(),
                "terminal_input".into(),
                "terminal_resize".into(),
                SHARED_TERMINAL_INPUT_CAPABILITY.into(),
            ]
            .into(),
            lifetime: HostLifetimeIdentity {
                workspace_id: "workspace-1".into(),
                session_id: "session-1".into(),
                runner_principal: "runner".into(),
                runner_instance: "runner-1".into(),
                channel_epoch: 1,
            },
            host_instance_id: "host-1".into(),
            provider_id: "fixture".into(),
            runtime_context: RuntimeContext::default(),
            claim_linkage: ClaimLinkage {
                claim_id: None,
                kickoff_action_id: None,
            },
            host_process: process(),
            created_unix_ms: 1,
            session_class: SessionClass::Standalone,
            session_name: None,
            retirement_policy: None,
            launch_program: None,
        },
        provider_process: process(),
        terminal_epoch: "terminal-1".into(),
        ready_output_seq: 1,
        endpoint: LocalEndpoint {
            kind: LocalEndpointKind::WindowsNamedPipe,
            address,
        },
        capability_token: CAPABILITY_TOKEN.into(),
        ready_unix_ms: 1,
    })
}

fn ack() -> HelloAck {
    HelloAck {
        selected_version: PROTOCOL_V1,
        selected_capabilities: vec![
            "screen_snapshot".into(),
            "live_output".into(),
            "terminal_input".into(),
            "terminal_resize".into(),
            SHARED_TERMINAL_INPUT_CAPABILITY.into(),
        ],
        actual_fence: fence(),
        host_build_version: "test".into(),
        lifecycle: LifecycleState::Observing,
        host_process: process(),
        provider_process: Some(process()),
        earliest_retained_output_seq: 1,
        current_output_seq: 1,
        controller_generation: 1,
        authorization_posture: AuthorizationPosture::StandaloneLocalOwner,
    }
}

fn snapshot() -> ScreenSnapshot {
    ScreenSnapshot {
        fence: fence(),
        sequence_through: 1,
        rows: 24,
        columns: 80,
        encoding: ScreenSnapshotEncoding::AnsiRedrawV1,
        controller_input_pending: None,
        semantic_idle_ms: None,
        repaint_bytes: b"windows-native".to_vec(),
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
fn native_windows_attach_uses_named_pipe_and_session_bound_attestation() {
    let sequence = NEXT_PIPE.fetch_add(1, Ordering::Relaxed);
    let address = format!(
        r"\\.\pipe\hmux-client-attach-{}-{sequence}",
        std::process::id()
    );
    let mut listener = WindowsNamedPipeListener::bind(Path::new(&address)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);

    let host = std::thread::spawn(move || {
        let codec = FrameCodec::new(FrameLimits::default());
        let (frame, attestable) = listener
            .accept_before(Some(deadline))
            .unwrap()
            .read_first_frame_before(&codec, deadline, Duration::from_secs(5))
            .unwrap();
        let scope = SessionScope::new("workspace-1", "session-1", "host-1");
        let (reader, mut writer, _interrupt, peer) =
            attestable.verify_same_user(scope).unwrap().into_parts();
        assert_eq!(peer.identity(), &current_user_identity().unwrap());
        let FrameBody::Hello(Hello {
            expected_fence,
            capability_token,
            ..
        }) = &frame.frame().body
        else {
            panic!("first Windows named-pipe frame must be Hello");
        };
        assert_eq!(expected_fence, &fence());
        assert_eq!(capability_token, CAPABILITY_TOKEN);
        let bodies = [
            FrameBody::HelloAck(ack()),
            FrameBody::ScreenSnapshot(snapshot()),
        ];
        for (frame_id, body) in (1..).zip(bodies) {
            let frame = WireFrame {
                protocol_version: PROTOCOL_V1,
                frame_id,
                body,
            };
            writer.write_frame(&codec.encode(&frame).unwrap()).unwrap();
        }
        // The pipe stays open until the client has read both.
        (reader, writer)
    });

    let session = LocalSession::from_manifest(manifest(address)).unwrap();
    let connection = session.connect(LocalAttachRole::SharedWriter, None);
    let _pipe = host.join().unwrap();
    let connection = connection.expect("native Windows must attach through the manifest pipe");
    assert_eq!(
        connection.require_initial_snapshot().unwrap().repaint_bytes,
        b"windows-native"
    );
}
