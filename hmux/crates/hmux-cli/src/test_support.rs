//! Fixtures shared by the unit tests of several command modules.

use hmux_client::{
    EndpointDescriptor, EndpointKind, ProcessDescriptor, ProtocolVersion, SessionClass,
    SessionDescriptor, SessionLifecycle, VersionRange,
};

pub(crate) fn descriptor() -> SessionDescriptor {
    SessionDescriptor {
        launch_program: None,
        schema_version: 1,
        session_id: "standalone_99684cadcecb4353".into(),
        session_name: Some("dev".into()),
        workspace_id: "workspace-1".into(),
        session_class: SessionClass::Standalone,
        lifecycle: SessionLifecycle::Ready,
        provider_id: "shell".into(),
        runtime_host: Some("rts".into()),
        worktree_alias: None,
        branch: None,
        runner_principal: "local-user".into(),
        runner_instance: "runner-1".into(),
        channel_epoch: "1".into(),
        host_instance_id: "host-1".into(),
        terminal_epoch: "terminal-1".into(),
        output_seq: "8".into(),
        host_build_version: "build-1".into(),
        supported_protocol: VersionRange {
            minimum: ProtocolVersion { major: 1, minor: 0 },
            maximum: ProtocolVersion { major: 1, minor: 0 },
        },
        capabilities: vec!["screen_snapshot".into()],
        retirement_policy: None,
        host_process: ProcessDescriptor {
            process_id: 100,
            start_marker: "host-start".into(),
        },
        provider_process: ProcessDescriptor {
            process_id: 101,
            start_marker: "provider-start".into(),
        },
        endpoint: EndpointDescriptor {
            kind: EndpointKind::UnixSocket,
            address: "host.sock".into(),
        },
        created_unix_ms: "1".into(),
        lifecycle_changed_unix_ms: "2".into(),
        exit: None,
        failure: None,
    }
}
