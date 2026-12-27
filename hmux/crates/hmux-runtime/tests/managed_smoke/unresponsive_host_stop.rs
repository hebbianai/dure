//! Stop of a Host that cannot answer its protocol. The stop signals the exact
//! Host generation only when the kernel names that Host as the process
//! listening at its endpoint. A fenced stop does so only once its provider is
//! provably gone.
use super::*;
#[cfg(target_os = "linux")]
use crate::published_process::python3;
use crate::published_process::{PublishedProcess, detaching_provider};
use hmux_client::ManagedStopProviderNotGone;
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

/// The provider of a stop target that does nothing until it is stopped.
fn sleeping_provider() -> Vec<String> {
    vec!["/bin/sleep".into(), "30".into()]
}

fn create_stop_target(
    discovery_root: &std::path::Path,
    cwd: &std::path::Path,
    name: &str,
    provider: Vec<String>,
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
                provider,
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
        let descriptor = create_stop_target(
            &discovery_root,
            &cwd,
            "socket-replacement",
            sleeping_provider(),
        );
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
    assert_stop_retires_an_unanswering_host("unanswering-host", sleeping_provider(), |_| ());
}

/// Linux applies a SIGSTOP only when it next runs the process, which a loaded
/// machine can put off well past 100 ms. The stop's freeze of the provider
/// must wait that out rather than refuse (#1559).
#[cfg(target_os = "linux")]
#[test]
fn managed_stop_retires_an_unanswering_host_whose_provider_stops_late() {
    let provider = LateStoppingProvider::new();
    assert_stop_retires_an_unanswering_host("late-provider", provider.command(), |descriptor| {
        provider.release_late(&descriptor.provider_process)
    });
}

/// Stops a Host that cannot answer and checks that the stop retired it and its
/// provider. `during_stop` sets up a condition that holds until the stop
/// returns, when the guard it gives back is dropped.
fn assert_stop_retires_an_unanswering_host<Guard>(
    name: &str,
    provider: Vec<String>,
    during_stop: impl FnOnce(&hmux_client::SessionDescriptor) -> Guard,
) {
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    let descriptor = create_stop_target(&discovery_root, &cwd, name, provider);
    let paused = pause_exact_managed_test_host(&descriptor.host_process);

    let condition = during_stop(&descriptor);
    let result = ManagedSessionStopper::new(env!("CARGO_BIN_EXE_hmux-runtime"), &cwd)
        .with_discovery_root(&discovery_root)
        .stop(exact_managed_stop_request(
            format!("{name}-stop"),
            &descriptor,
        ));
    drop(condition);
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

/// A fenced stop leaves a Host that cannot answer alone while its provider may
/// still run: nothing shows that provider idle or on its conversation.
#[test]
fn fenced_stop_keeps_an_unanswering_host_whose_provider_runs() {
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    let descriptor = create_stop_target(&discovery_root, &cwd, "fenced-live", sleeping_provider());
    let paused = pause_exact_managed_test_host(&descriptor.host_process);

    let request = fenced_stop_request("fenced-live-stop", &descriptor, true);
    let provider_gone =
        LocalSessionCatalog::new(&discovery_root).require_managed_stop_provider_gone(&request);
    let result = ManagedSessionStopper::new(env!("CARGO_BIN_EXE_hmux-runtime"), &cwd)
        .with_discovery_root(&discovery_root)
        .stop(request);
    let host_status = probe_local_process_generation(&descriptor.host_process).unwrap();
    let provider_status = probe_local_process_generation(&descriptor.provider_process).unwrap();

    drop(paused);
    terminate_owned_test_process_if_live(&descriptor.provider_process);
    terminate_owned_test_process_if_live(&descriptor.host_process);
    wait_for_process_absent(&descriptor.provider_process);
    wait_for_process_absent(&descriptor.host_process);

    assert_eq!(provider_gone, Err(ManagedStopProviderNotGone::ProviderLive));
    let error = result.expect_err("a fenced stop must not end a provider it cannot see");
    assert_eq!(error.code(), "hmux_managed_stop_outcome_unknown");
    assert_eq!(host_status, LocalProcessGenerationStatus::Live);
    assert_eq!(provider_status, LocalProcessGenerationStatus::Live);
    assert!(matches!(
        read_manifest(
            &discovery_root,
            &descriptor.workspace_id,
            &descriptor.session_id,
        ),
        DiscoveryManifest::Ready(_)
    ));
}

/// A Host that never noticed its provider exit cannot answer a stop. Once
/// that provider and its session are gone, a fenced stop retires the Host
/// like an explicit one, whether it carries an idle fence (a switch's first
/// stop) or only its conversation (a later stop that sees no Host).
#[test]
fn fenced_stop_retires_an_unanswering_host_whose_provider_is_gone() {
    for (name, quiescent) in [("gone-quiescent", true), ("gone-conversation", false)] {
        let state = tempfile::tempdir().unwrap();
        let stopped =
            fenced_stop_after_provider_exit(&state, name, sleeping_provider(), None, quiescent);

        assert_eq!(stopped.provider_gone, Ok(()), "{name}");
        stopped.assert_retired(name);
    }
}

/// A process the provider started in a session of its own, such as a watch
/// loop a background shell detached, is outside the provider's POSIX session:
/// nothing the stop's fences protect runs there, and no stop ends it. The
/// check before the stop and the broker that retires the Host read the
/// provider gone alike, so the stop goes on and leaves that process alone
/// (#2462).
#[test]
fn fenced_stop_retires_an_unanswering_host_whose_provider_left_a_detached_process() {
    let state = tempfile::tempdir().unwrap();
    let published = state.path().join("detached.pid");
    let stopped = fenced_stop_after_provider_exit(
        &state,
        "gone-detached",
        detaching_provider(&published, state.path()),
        Some(&published),
        true,
    );
    let detached = stopped
        .published
        .as_ref()
        .expect("the provider published its detached child");
    let detached_status = probe_local_process_generation(&detached.0).unwrap();

    assert_eq!(stopped.provider_gone, Ok(()));
    stopped.assert_retired("gone-detached");
    assert_eq!(
        detached_status,
        LocalProcessGenerationStatus::Live,
        "the stop must leave a process outside the provider's session alone"
    );
}

/// A process still running in the provider's own session keeps the stop from
/// going on, and the check names it, so a switch that waits says what for.
#[test]
fn fenced_stop_names_the_provider_session_member_it_waits_for() {
    let state = tempfile::tempdir().unwrap();
    let published = state.path().join("member.pid");
    let stopped = fenced_stop_after_provider_exit(
        &state,
        "live-member",
        provider_with_session_member(&published),
        Some(&published),
        true,
    );
    let member = stopped
        .published
        .as_ref()
        .expect("the provider published its member");

    assert_eq!(
        stopped.provider_gone,
        Err(ManagedStopProviderNotGone::SessionMemberLive(
            member.0.process_id
        ))
    );
    let error = stopped
        .result
        .expect_err("a fenced stop must not retire a Host whose provider session runs");
    assert_eq!(error.code(), "hmux_managed_stop_outcome_unknown");
    assert_eq!(stopped.host_status, LocalProcessGenerationStatus::Live);
    assert!(matches!(stopped.manifest, DiscoveryManifest::Ready(_)));
}

/// A provider that outlives its Host: it ignores the hang-up that the Host's
/// death sends to its terminal.
fn hang_up_proof_provider() -> Vec<String> {
    vec![
        "/bin/sh".into(),
        "-c".into(),
        "trap '' HUP; exec /bin/sleep 600".into(),
    ]
}

/// The stop a desktop sends before it starts an agent again whose Host died.
fn conversation_stop_request(
    stop_id: &str,
    descriptor: &hmux_client::SessionDescriptor,
    conversation: Option<&str>,
) -> ManagedStopRequest {
    exact_managed_stop_request(stop_id, descriptor)
        .with_expected_conversation(
            ManagedStopConversationFence::new("codex", conversation.map(str::to_owned)).unwrap(),
        )
        .unwrap()
}

/// A Host that died, unlike one that can't answer, leaves nothing to ask. The
/// fenced stop still leaves its provider alone while that runs, and records
/// the end once it is gone, with a conversation or without one (#4047).
#[test]
fn fenced_stop_of_a_dead_host_waits_for_its_provider_to_end() {
    for (name, conversation) in [
        ("dead-host-conversation", Some("conversation-fenced")),
        ("dead-host-fresh", None),
    ] {
        let state = tempfile::tempdir().unwrap();
        let discovery_root = state.path().join("discovery");
        let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
        let descriptor = create_stop_target(&discovery_root, &cwd, name, hang_up_proof_provider());
        let stopper = ManagedSessionStopper::new(env!("CARGO_BIN_EXE_hmux-runtime"), &cwd)
            .with_discovery_root(&discovery_root);
        let request = conversation_stop_request("dead-host-stop", &descriptor, conversation);
        terminate_owned_test_process(&descriptor.host_process);
        wait_for_process_absent(&descriptor.host_process);

        let while_running = stopper.stop(request.clone());
        let provider_status = probe_local_process_generation(&descriptor.provider_process).unwrap();
        terminate_owned_test_process_if_live(&descriptor.provider_process);
        wait_for_process_absent(&descriptor.provider_process);
        let once_gone = stopper.stop(request);

        let error = while_running.expect_err("a provider that runs must keep its session");
        assert_eq!(error.code(), "hmux_managed_stop_outcome_unknown", "{name}");
        assert_eq!(
            provider_status,
            LocalProcessGenerationStatus::Live,
            "{name}"
        );
        let receipt = once_gone.expect("the end is recorded once the provider is gone");
        assert_eq!(
            receipt.outcome(),
            ManagedStopOutcome::AlreadyExited,
            "{name}"
        );
        assert!(
            matches!(
                read_manifest(
                    &discovery_root,
                    &descriptor.workspace_id,
                    &descriptor.session_id
                ),
                DiscoveryManifest::Exited(_)
            ),
            "{name}"
        );
    }
}

/// An ordinary stop that never finished stays in the journal under its own ID.
/// The fenced stop doesn't take it up, and changes nothing for it: without a
/// Host to attest its processes it ends no provider either, and it finishes
/// once that is gone.
#[test]
fn fenced_stop_of_a_dead_host_leaves_an_unfinished_ordinary_stop_alone() {
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    let descriptor = create_stop_target(
        &discovery_root,
        &cwd,
        "dead-host-unfinished",
        hang_up_proof_provider(),
    );
    let stopper = ManagedSessionStopper::new(env!("CARGO_BIN_EXE_hmux-runtime"), &cwd)
        .with_discovery_root(&discovery_root);
    let ordinary = exact_managed_stop_request("ordinary-stop", &descriptor);
    run_faulted_managed_stop(&discovery_root, &cwd, &ordinary, "after_reserve");
    terminate_owned_test_process(&descriptor.host_process);
    wait_for_process_absent(&descriptor.host_process);

    let fenced = stopper.stop(conversation_stop_request(
        "fenced-stop",
        &descriptor,
        Some("conversation-fenced"),
    ));
    let after_fenced = probe_local_process_generation(&descriptor.provider_process).unwrap();
    let ordinary_while_running = stopper.stop(ordinary.clone());
    let after_ordinary = probe_local_process_generation(&descriptor.provider_process).unwrap();
    terminate_owned_test_process_if_live(&descriptor.provider_process);
    wait_for_process_absent(&descriptor.provider_process);
    let ordinary_once_gone = stopper.stop(ordinary);

    let error = fenced.expect_err("a provider that runs must keep its session");
    assert_eq!(error.code(), "hmux_managed_stop_outcome_unknown");
    assert_eq!(after_fenced, LocalProcessGenerationStatus::Live);
    let error = ordinary_while_running.expect_err("no Host attests the provider");
    assert_eq!(error.code(), "hmux_managed_stop_outcome_unknown");
    assert_eq!(after_ordinary, LocalProcessGenerationStatus::Live);
    ordinary_once_gone.expect("the ordinary stop still finishes after the refused one");
}

/// What a fenced stop found and did for a paused Host, as one that never
/// noticed its provider exit, after its provider was killed.
struct StopAfterProviderExit {
    descriptor: hmux_client::SessionDescriptor,
    /// The process the provider published before it was killed, if any.
    published: Option<PublishedProcess>,
    provider_gone: Result<(), ManagedStopProviderNotGone>,
    result: Result<hmux_client::ManagedStopReceipt, hmux_client::ClientError>,
    host_status: LocalProcessGenerationStatus,
    manifest: DiscoveryManifest,
}

impl StopAfterProviderExit {
    fn assert_retired(&self, name: &str) {
        let receipt = self.result.as_ref().unwrap_or_else(|error| {
            panic!("{name}: a fenced stop must retire a Host whose provider is gone: {error}")
        });
        assert_eq!(
            receipt.outcome(),
            ManagedStopOutcome::AlreadyExited,
            "{name}"
        );
        assert_eq!(
            receipt.exit_reason(),
            "abandoned_ready_generation",
            "{name}"
        );
        assert_eq!(
            receipt.host_instance_id(),
            self.descriptor.host_instance_id,
            "{name}"
        );
        assert_eq!(
            self.host_status,
            LocalProcessGenerationStatus::Absent,
            "{name}"
        );
        assert!(
            matches!(self.manifest, DiscoveryManifest::Exited(_)),
            "{name}"
        );
    }
}

/// Starts `provider` under its own Host and waits for the process id it
/// publishes at `published`, if any. Pauses the Host and kills the provider,
/// which the paused Host cannot reap, then asks whether the provider is gone
/// and sends the switch's fenced stop. The Host is ended afterwards; the
/// published process is left running until the result is dropped.
fn fenced_stop_after_provider_exit(
    state: &tempfile::TempDir,
    name: &str,
    provider: Vec<String>,
    published: Option<&std::path::Path>,
    quiescent: bool,
) -> StopAfterProviderExit {
    let discovery_root = state.path().join("discovery");
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    let descriptor = create_stop_target(&discovery_root, &cwd, name, provider);
    let published = published.map(|path| PublishedProcess::wait_for(path, STATE_WAIT));
    let paused = pause_exact_managed_test_host(&descriptor.host_process);
    terminate_owned_test_process(&descriptor.provider_process);
    wait_for_process_absent(&descriptor.provider_process);

    let request = fenced_stop_request(format!("{name}-stop"), &descriptor, quiescent);
    let provider_gone =
        LocalSessionCatalog::new(&discovery_root).require_managed_stop_provider_gone(&request);
    let result = ManagedSessionStopper::new(env!("CARGO_BIN_EXE_hmux-runtime"), &cwd)
        .with_discovery_root(&discovery_root)
        .stop(request);
    let host_status = probe_local_process_generation(&descriptor.host_process).unwrap();
    let manifest = read_manifest(
        &discovery_root,
        &descriptor.workspace_id,
        &descriptor.session_id,
    );

    drop(paused);
    terminate_owned_test_process_if_live(&descriptor.host_process);
    wait_for_process_absent(&descriptor.host_process);
    StopAfterProviderExit {
        descriptor,
        published,
        provider_gone,
        result,
        host_status,
        manifest,
    }
}

/// A provider that leaves a child in its own POSIX session and publishes the
/// child's pid. Both ignore the hang-up the provider's exit sends, so the
/// child outlives the provider; like the detached child, it sleeps for ten
/// minutes.
fn provider_with_session_member(published: &std::path::Path) -> Vec<String> {
    vec![
        "/bin/sh".into(),
        "-c".into(),
        "trap '' HUP; /bin/sleep 600 & echo $! > \"$1\"; exec /bin/sleep 120".into(),
        "provider".into(),
        published.to_string_lossy().into_owned(),
    ]
}

/// The stop a switch sends: its conversation, and with `quiescent` the idle
/// observation it was admitted on.
fn fenced_stop_request(
    stop_id: impl Into<String>,
    descriptor: &hmux_client::SessionDescriptor,
    quiescent: bool,
) -> ManagedStopRequest {
    let request = exact_managed_stop_request(stop_id, descriptor)
        .with_expected_conversation(
            ManagedStopConversationFence::new("codex", Some("conversation-fenced".into())).unwrap(),
        )
        .unwrap();
    if !quiescent {
        return request;
    }
    request
        .with_expected_quiescence(
            ManagedStopQuiescenceFence::new(&descriptor.terminal_epoch, 1, 0).unwrap(),
        )
        .unwrap()
}

/// A provider that cannot stop until `HOLD` after a SIGSTOP reaches it, as on
/// a machine too loaded to run it. Its only thread spawns a child into another
/// session and waits, uninterruptibly, for the child to exec; the child first
/// opens a FIFO, which blocks until this test opens the other end. Once let go
/// it sleeps for 30 s, like the sleeping provider.
#[cfg(target_os = "linux")]
struct LateStoppingProvider {
    directory: tempfile::TempDir,
}

#[cfg(target_os = "linux")]
impl LateStoppingProvider {
    /// Longer than the 100 ms the stop once gave a SIGSTOP to take effect,
    /// and well inside the 1 s it gives now.
    const HOLD: Duration = Duration::from_millis(300);
    const SCRIPT: &str = "import os, sys, time\n\
        os.posix_spawn('/bin/true', ['true'], {}, setsid=True,\n    \
        file_actions=[(os.POSIX_SPAWN_OPEN, 3, sys.argv[1], os.O_RDONLY, 0)])\n\
        time.sleep(30)\n";

    fn new() -> Self {
        use std::os::unix::ffi::OsStrExt;

        let provider = Self {
            directory: tempfile::tempdir().unwrap(),
        };
        let fifo = std::ffi::CString::new(provider.fifo().as_os_str().as_bytes()).unwrap();
        // SAFETY: `fifo` is a NUL-terminated path inside this test's own
        // temporary directory.
        let created = unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) };
        assert_eq!(created, 0, "{}", std::io::Error::last_os_error());
        provider
    }

    fn fifo(&self) -> std::path::PathBuf {
        self.directory.path().join("release")
    }

    fn command(&self) -> Vec<String> {
        vec![
            python3(),
            "-I".into(),
            "-c".into(),
            Self::SCRIPT.into(),
            self.fifo().to_string_lossy().into_owned(),
        ]
    }

    /// Waits until the provider is held, then lets it go `HOLD` after the
    /// stop's SIGSTOP is pending, or when the guard is dropped.
    fn release_late(&self, provider: &ProcessDescriptor) -> LateRelease {
        let process_id = provider.process_id;
        let deadline = Instant::now() + STATE_WAIT;
        // Held means waiting on its spawned child, not a passing
        // uninterruptible read while python starts.
        while linux_process_stat(process_id).map(|stat| stat.state) != Some('D')
            || !has_child(process_id)
        {
            assert!(
                Instant::now() < deadline,
                "the provider never reached its uninterruptible wait"
            );
            thread::sleep(Duration::from_millis(5));
        }
        let dropped = Arc::new(AtomicBool::new(false));
        let fifo = self.fifo();
        let releasing = thread::spawn({
            let dropped = Arc::clone(&dropped);
            move || {
                while !dropped.load(Ordering::Acquire) && !stop_is_pending(process_id) {
                    thread::sleep(Duration::from_millis(2));
                }
                if !dropped.load(Ordering::Acquire) {
                    thread::sleep(Self::HOLD);
                }
                open_release_end(&fifo).unwrap()
            }
        });
        LateRelease {
            dropped,
            releasing: Some(releasing),
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for LateStoppingProvider {
    /// A test that fails before it releases the provider must not leave it
    /// held for good, so the FIFO opens before its directory is removed.
    fn drop(&mut self) {
        let _ = open_release_end(&self.fifo());
    }
}

/// Opened for reading and writing, a FIFO never blocks, and the child's
/// waiting open completes.
#[cfg(target_os = "linux")]
fn open_release_end(fifo: &std::path::Path) -> std::io::Result<fs::File> {
    OpenOptions::new().read(true).write(true).open(fifo)
}

#[cfg(target_os = "linux")]
struct LateRelease {
    dropped: Arc<AtomicBool>,
    releasing: Option<thread::JoinHandle<fs::File>>,
}

#[cfg(target_os = "linux")]
impl Drop for LateRelease {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::Release);
        if let Some(releasing) = self.releasing.take() {
            let _ = releasing.join();
        }
    }
}

#[cfg(target_os = "linux")]
struct LinuxProcessStat {
    state: char,
    parent_process_id: u32,
}

#[cfg(target_os = "linux")]
fn linux_process_stat(process_id: u32) -> Option<LinuxProcessStat> {
    let stat = fs::read_to_string(format!("/proc/{process_id}/stat")).ok()?;
    let mut fields = stat[stat.rfind(')')? + 1..].split_whitespace();
    let state = fields.next()?.chars().next()?;
    let parent_process_id = fields.next()?.parse().ok()?;
    Some(LinuxProcessStat {
        state,
        parent_process_id,
    })
}

#[cfg(target_os = "linux")]
fn has_child(process_id: u32) -> bool {
    fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .filter_map(linux_process_stat)
        .any(|stat| stat.parent_process_id == process_id)
}

/// Whether a SIGSTOP is pending for the process: sent, and not yet taken.
#[cfg(target_os = "linux")]
fn stop_is_pending(process_id: u32) -> bool {
    let Ok(status) = fs::read_to_string(format!("/proc/{process_id}/status")) else {
        return false;
    };
    let stop = 1_u64 << (libc::SIGSTOP - 1);
    status
        .lines()
        .filter_map(|line| {
            line.strip_prefix("SigPnd:")
                .or_else(|| line.strip_prefix("ShdPnd:"))
        })
        .filter_map(|mask| u64::from_str_radix(mask.trim(), 16).ok())
        .any(|mask| mask & stop != 0)
}
