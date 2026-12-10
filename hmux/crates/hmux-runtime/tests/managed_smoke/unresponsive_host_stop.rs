//! Explicit stop of a Host that cannot answer its protocol. The stop signals
//! the exact Host generation only when the kernel names that Host as the
//! process listening at its endpoint.
use super::*;
use hmux_host::local_protocol::{FrameBody as HostFrameBody, FrameCodec, FrameLimits};
use std::io::ErrorKind;
use std::sync::atomic::{AtomicBool, Ordering};

/// What the same-user listener that replaced a Host's socket does after it
/// closes the stop's protocol handshake. Each variant fixes one ordering of
/// the stop's later dial against the listener's own close.
#[derive(Clone, Copy, Debug)]
enum Impostor {
    /// Keeps listening until the stop returns, so every later dial connects.
    KeepsListening,
    /// Closes its listener before the handshake, so every later dial is refused.
    StopsListening,
}

struct ImpostorEndpoint {
    stop: Arc<AtomicBool>,
    serving: thread::JoinHandle<usize>,
}

impl ImpostorEndpoint {
    fn replace(address: &str, impostor: Impostor) -> Self {
        fs::remove_file(address).unwrap();
        let listener = UnixListener::bind(address).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let serving = match impostor {
            Impostor::KeepsListening => {
                listener.set_nonblocking(true).unwrap();
                let stop = Arc::clone(&stop);
                thread::spawn(move || {
                    let mut hellos = 0;
                    while !stop.load(Ordering::Acquire) {
                        match listener.accept() {
                            Ok((mut transport, _)) => {
                                hellos += usize::from(read_hello(&mut transport));
                            }
                            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                                thread::sleep(Duration::from_millis(5));
                            }
                            Err(error) if error.kind() == ErrorKind::ConnectionAborted => {}
                            Err(error) => panic!("impostor accept failed: {error}"),
                        }
                    }
                    // Read every dial the stop left queued, its fallback's
                    // closed one included, so none goes unaccounted.
                    while let Ok((mut transport, _)) = listener.accept() {
                        hellos += usize::from(read_hello(&mut transport));
                    }
                    hellos
                })
            }
            Impostor::StopsListening => thread::spawn(move || {
                let (mut transport, _) = listener.accept().unwrap();
                drop(listener);
                usize::from(read_hello(&mut transport))
            }),
        };
        Self { stop, serving }
    }

    /// Ends the impostor and returns how many protocol handshakes it closed.
    /// The caller unwraps only after its own cleanup, so an impostor failure
    /// never leaves the exact Host and provider running.
    fn close(self) -> thread::Result<usize> {
        self.stop.store(true, Ordering::Release);
        self.serving.join()
    }
}

/// Reads one frame and reports whether it was a Hello. The stop's fallback
/// closes its dial at once, and macOS then refuses a read timeout with
/// `EINVAL`; with the peer gone no read can block, so read without one.
fn read_hello(transport: &mut std::os::unix::net::UnixStream) -> bool {
    transport.set_nonblocking(false).unwrap();
    match transport.set_read_timeout(Some(Duration::from_secs(5))) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::InvalidInput => {}
        Err(error) => panic!("impostor read timeout failed: {error}"),
    }
    FrameCodec::new(FrameLimits::default())
        .read_from(transport)
        .is_ok_and(|frame| matches!(frame.body, HostFrameBody::Hello(_)))
}

fn create_stop_target(
    discovery_root: &std::path::Path,
    cwd: &std::path::Path,
    name: &str,
) -> hmux_client::SessionDescriptor {
    ManagedSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime"))
        .with_discovery_root(discovery_root)
        .create(
            ManagedCreateRequest::new(
                format!("{name}-create"),
                format!("{name}-target"),
                format!("workspace-{name}"),
                "codex",
                PermissionMode::Default,
                cwd,
                vec!["/bin/sleep".into(), "30".into()],
                24,
                80,
            )
            .unwrap()
            .with_required_managed_stop_request_version(
                hmux_client::MANAGED_STOP_COMPLETE_FENCE_REQUEST_VERSION,
            )
            .unwrap(),
        )
        .unwrap()
        .session()
        .descriptor()
        .clone()
}

#[test]
fn managed_stop_keeps_a_live_generation_on_socket_replacement() {
    for impostor in [Impostor::KeepsListening, Impostor::StopsListening] {
        let state = tempfile::tempdir().unwrap();
        let discovery_root = state.path().join("discovery");
        let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
        let descriptor = create_stop_target(&discovery_root, &cwd, "socket-replacement");
        let endpoint = ImpostorEndpoint::replace(&descriptor.endpoint.address, impostor);

        let result = ManagedSessionStopper::new(env!("CARGO_BIN_EXE_hmux-runtime"), &cwd)
            .with_discovery_root(&discovery_root)
            .stop(exact_managed_stop_request(
                "socket-replacement-stop",
                &descriptor,
            ));
        let handshakes = endpoint.close();

        let manifest_ready = matches!(
            read_manifest(
                &discovery_root,
                &descriptor.workspace_id,
                &descriptor.session_id,
            ),
            DiscoveryManifest::Ready(_)
        );
        let host_status = probe_local_process_generation(&descriptor.host_process).unwrap();
        let provider_status = probe_local_process_generation(&descriptor.provider_process).unwrap();

        terminate_owned_test_process_if_live(&descriptor.provider_process);
        terminate_owned_test_process_if_live(&descriptor.host_process);
        wait_for_process_absent(&descriptor.provider_process);
        wait_for_process_absent(&descriptor.host_process);

        let handshakes = handshakes.expect("the impostor failed");
        assert!(
            handshakes >= 1,
            "{impostor:?}: the stop never met the impostor"
        );
        let error = result.expect_err(&format!(
            "{impostor:?}: a listener that is not the Host must not authorize a stop"
        ));
        assert_eq!(
            error.code(),
            "hmux_managed_stop_outcome_unknown",
            "{impostor:?}"
        );
        assert!(manifest_ready, "{impostor:?}");
        assert_eq!(
            host_status,
            LocalProcessGenerationStatus::Live,
            "{impostor:?}"
        );
        assert_eq!(
            provider_status,
            LocalProcessGenerationStatus::Live,
            "{impostor:?}"
        );
    }
}

#[test]
fn managed_stop_retires_an_exact_host_that_cannot_answer() {
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    let descriptor = create_stop_target(&discovery_root, &cwd, "unanswering-host");
    let paused = pause_exact_managed_test_host(&descriptor.host_process);

    let result = ManagedSessionStopper::new(env!("CARGO_BIN_EXE_hmux-runtime"), &cwd)
        .with_discovery_root(&discovery_root)
        .stop(exact_managed_stop_request(
            "unanswering-host-stop",
            &descriptor,
        ));
    let host_status = probe_local_process_generation(&descriptor.host_process).unwrap();
    let provider_status = probe_local_process_generation(&descriptor.provider_process).unwrap();

    drop(paused);
    terminate_owned_test_process_if_live(&descriptor.provider_process);
    terminate_owned_test_process_if_live(&descriptor.host_process);
    wait_for_process_absent(&descriptor.provider_process);
    wait_for_process_absent(&descriptor.host_process);

    let receipt =
        result.expect("an explicit stop must retire the exact Host listening at its endpoint");
    assert_eq!(receipt.outcome(), ManagedStopOutcome::AlreadyExited);
    assert_eq!(receipt.exit_reason(), "abandoned_ready_generation");
    assert_eq!(receipt.host_instance_id(), descriptor.host_instance_id);
    assert_eq!(host_status, LocalProcessGenerationStatus::Absent);
    assert_eq!(provider_status, LocalProcessGenerationStatus::Absent);
    assert!(matches!(
        read_manifest(
            &discovery_root,
            &descriptor.workspace_id,
            &descriptor.session_id,
        ),
        DiscoveryManifest::Exited(_)
    ));
}
