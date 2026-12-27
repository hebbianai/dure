//! How long the programs these tests start run: until the test lets them go,
//! never for a fixed time, and never past the test. No Host is needed to see it.

use super::*;
use crate::archived_conversation_writer::manifest_common;
use crate::published_process::{PublishedProcess, detaching_provider};
use hmux_host::local_discovery::{LocalEndpoint, LocalEndpointKind, StartingManifest};
use hmux_runtime_contract::ManagedCreateGenerationFence;
use std::os::unix::process::ExitStatusExt;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;
use std::process::{Child, ExitStatus};

/// Longer than the fixture provider lived when nothing held it.
const LONGER_THAN_A_FIXED_LIFE: Duration = Duration::from_millis(1_500);

/// A program of the test, and the guard that ends it if the test fails.
struct Started {
    child: Child,
    process: PublishedProcess,
}

impl Started {
    fn new(command: &[String], state: &Path) -> Self {
        let child = Command::new(&command[0])
            .args(&command[1..])
            .env(FIXTURE_STATE_DIR_ENV, state)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let process = exact_local_process_generation(child.id()).unwrap();
        Self {
            child,
            process: PublishedProcess(process),
        }
    }

    fn process(&self) -> ProcessDescriptor {
        self.process.0.clone()
    }

    fn runs(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }

    fn wait_for_end(&mut self) -> ExitStatus {
        let deadline = Instant::now() + STATE_WAIT;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "the program was not let go");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn wait_for_file(path: &Path) {
    let deadline = Instant::now() + STATE_WAIT;
    while !path.exists() {
        assert!(Instant::now() < deadline, "{} is missing", path.display());
        thread::sleep(Duration::from_millis(10));
    }
}

/// The fixture provider and a held shell, once both are past their first step.
fn start_both(programs: &HeldPrograms) -> [Started; 2] {
    let state = programs.state();
    let shell_started = state.join("shell-started");
    let started = [
        Started::new(&fixture_provider_command(), state),
        Started::new(&programs.shell(": > \"$1\"", &[&shell_started]), state),
    ];
    wait_for_file(&state.join("provider-spawns"));
    wait_for_file(&shell_started);
    started
}

#[test]
fn a_held_program_runs_until_the_test_lets_it_go() {
    let state = tempfile::tempdir().unwrap();
    let programs = HeldPrograms::new(state.path());
    let mut started = start_both(&programs);

    thread::sleep(LONGER_THAN_A_FIXED_LIFE);
    assert!(started.iter_mut().all(Started::runs));

    programs.let_go();
    assert!(started.iter_mut().all(|one| one.wait_for_end().success()));
}

#[test]
fn a_panic_ends_the_programs_of_a_state_folder_that_is_kept() {
    let state = tempfile::tempdir().unwrap();
    let mut started = None;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let programs = HeldPrograms::new(state.path());
        started = Some(start_both(&programs));
        resume_unwind(Box::new("a failing test"));
    }));

    assert!(outcome.is_err());
    assert!(state.path().exists());
    for mut one in started.unwrap() {
        assert!(one.wait_for_end().success());
    }
}

#[test]
fn a_detached_process_ends_with_the_programs_it_was_started_with() {
    let state = tempfile::tempdir().unwrap();
    let published = state.path().join("detached.pid");
    let programs = HeldPrograms::new(state.path());
    let command = detaching_provider(&published, &programs.hold_file());
    let mut provider = Started::new(&command, state.path());
    let detached = PublishedProcess::wait_for(&published, STATE_WAIT);
    assert!(provider.runs());

    programs.let_go();
    assert!(provider.wait_for_end().success());
    wait_for_exact_process_absence(&detached.0, "detached process");
}

/// Records what a cut launch leaves on disk: the Starting manifest of its Host
/// and, in the create ledger, the provider that Host checkpointed.
fn record_checkpointed_launch(
    discovery_root: &Path,
    request: &ManagedCreateRequest,
    host: &ProcessDescriptor,
    provider: &ProcessDescriptor,
) {
    let ManagedCreateLedgerState::Prepared(mut reservation) = reserve(
        discovery_root,
        request.workspace_id(),
        request.session_id(),
        request.idempotency_key(),
        &"ab".repeat(32),
    )
    .unwrap() else {
        panic!("the launch must be reserved")
    };
    reservation.checkpoint_pre_spawn_absence().unwrap();
    reservation.mark_spawn_reserved(host.clone()).unwrap();
    reservation.release_with_barrier_proof().unwrap();
    drop(reservation);
    managed_create_ledger::checkpoint_starting_generation_exact(
        discovery_root,
        request.workspace_id(),
        request.session_id(),
        request.idempotency_key(),
        ManagedStartingGeneration::new(
            request.idempotency_key(),
            host.clone(),
            provider.clone(),
            ManagedCreateGenerationFence::new("principal", "runner", 1, "host", "terminal")
                .unwrap(),
            LocalEndpoint {
                kind: LocalEndpointKind::UnixSocket,
                address: "/tmp/fixture.sock".into(),
            },
            "fixture-capability",
            None,
        )
        .unwrap(),
    )
    .unwrap();

    let session = DiscoveryRoot::open(discovery_root)
        .unwrap()
        .session(
            DiscoveryKey::new(request.workspace_id(), request.session_id(), "runner", 1).unwrap(),
        )
        .unwrap();
    let lock = session.acquire_lifetime_lock().unwrap();
    let host = ProcessProof {
        process_id: host.process_id,
        start_marker: host.start_marker.clone(),
    };
    session
        .publish_starting(
            &lock,
            StartingManifest {
                common: manifest_common(request, host),
                starting_unix_ms: 2,
            },
        )
        .unwrap();
}

/// A Host stopped at its cut answers no hangup, and a provider at its gate
/// waits for a file nobody writes any more. The guard ends both, and the
/// broker, while the programs here are still held.
#[test]
fn a_panic_ends_every_process_of_a_paused_launch() {
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    DiscoveryRoot::create(&discovery_root).unwrap();
    let programs = HeldPrograms::new(state.path());
    let request = ManagedCreateRequest::new(
        "paused-create",
        "paused-session",
        "paused-workspace",
        "fixture",
        PermissionMode::Default,
        std::env::current_dir().unwrap().canonicalize().unwrap(),
        fixture_provider_command(),
        24,
        80,
    )
    .unwrap();
    let held = || Started::new(&programs.shell(":", &[]), state.path());
    let [broker, mut host, mut provider] = [held(), held(), held()];
    let broker_process = broker.process();
    // SAFETY: `host` is this test's own child, not yet waited for.
    let stopped = unsafe { libc::kill(host.child.id().try_into().unwrap(), libc::SIGSTOP) };
    assert_eq!(stopped, 0);
    record_checkpointed_launch(
        &discovery_root,
        &request,
        &host.process(),
        &provider.process(),
    );

    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let _launch = PausedLaunch::new(broker.child, &discovery_root, &request);
        resume_unwind(Box::new("a failing test"));
    }));

    assert!(outcome.is_err());
    wait_for_exact_process_absence(&broker_process, "broker");
    assert_eq!(host.wait_for_end().signal(), Some(libc::SIGKILL));
    assert_eq!(provider.wait_for_end().signal(), Some(libc::SIGKILL));
}
