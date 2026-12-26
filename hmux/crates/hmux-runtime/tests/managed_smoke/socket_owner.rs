//! Real listener loss, exact-generation retirement and same-conversation replay.
use super::*;
use hmux_client::{HeldLocalProcess, local_host_socket_owner_absent};
use std::os::unix::net::UnixStream;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

/// Whether the process listens on a socket in `folder`.
fn listens_in(process: &HeldLocalProcess, folder: &std::path::Path) -> bool {
    fs::read_dir(folder).is_ok_and(|sockets| {
        sockets
            .flatten()
            .any(|socket| process.listens_at(&socket.path()).unwrap_or(false))
    })
}

#[test]
fn socket_owner_guard_preserves_live_listener_and_recovers_orphan_once() {
    // Retain failures for the test runner's exact-process guardian.
    let root = tempfile::tempdir().unwrap().keep();
    let discovery = root.join("discovery");
    let marker = root.join("replacement-conversation");
    let fault = root.join("exit-listener");
    let runtime = root.join("runtime");
    let home = root.join("home");
    let sockets = root.join("s");
    // The process sampler's folder is `hebbian` in here. Nothing else uses
    // this one, so the Host serves the sampler itself.
    let sampler = root.join("x");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&sockets).unwrap();
    fs::create_dir(&sampler).unwrap();
    let quote =
        |path: &std::path::Path| format!("'{}'", path.display().to_string().replace('\'', "'\\''"));
    write_fixture_executable(
        &runtime,
        format!(
            "#!/bin/sh\nexport HOME={home} DURE_HOME={home} ZDOTDIR={home} XDG_RUNTIME_DIR={sampler}\nexport HMUX_RUNTIME_ROOT={sockets} HMUX_RUNTIME_TEST_LISTENER_EXIT={fault}\nexec {runtime} \"$@\"\n",
            home = quote(&home),
            sockets = quote(&sockets),
            fault = quote(&fault),
            sampler = quote(&sampler),
            runtime = quote(std::path::Path::new(env!("CARGO_BIN_EXE_hmux-runtime"))),
        ),
    );
    let created = ManagedSessionCreator::new(&runtime)
        .with_discovery_root(&discovery)
        .create(rehostable_create_request(&home, &marker, "socket-owner"))
        .unwrap();
    let source = created.session().descriptor().clone();
    eprintln!("socket-owner fixture root={root:?} source={source:?}");
    let scenario = catch_unwind(AssertUnwindSafe(|| {
        let request = exact_managed_rehost_request("socket-owner-operation", &source, true)
            .with_expected_conversation_id("conversation-socket-owner")
            .unwrap()
            .requiring_socket_owner_absence()
            .unwrap();
        let rehoster = ManagedSessionRehoster::new(&runtime, &home).with_discovery_root(&discovery);
        // From here on the Host has a socket that is not its endpoint's.
        let host = HeldLocalProcess::hold(source.host_process.process_id).unwrap();
        let deadline = Instant::now() + STATE_WAIT;
        while !listens_in(&host, &sampler.join("hebbian")) {
            assert!(
                Instant::now() < deadline,
                "the Host never served the process sampler"
            );
            thread::sleep(Duration::from_millis(20));
        }
        assert!(!local_host_socket_owner_absent(&source));
        let refused = rehoster.rehost(request.clone()).unwrap_err();
        assert_eq!(
            refused.code(),
            "managed_rehost_socket_owner_absence_required"
        );
        assert_eq!(
            probe_local_process_generation(&source.host_process).unwrap(),
            LocalProcessGenerationStatus::Live
        );
        assert_eq!(
            probe_local_process_generation(&source.provider_process).unwrap(),
            LocalProcessGenerationStatus::Live
        );
        assert!(!marker.exists());

        let attached = ManagedSessionAttacher::new(&runtime, &home)
            .with_discovery_root(&discovery)
            .attach(ManagedAttachRequest::new(&source.session_id, &source.workspace_id).unwrap())
            .unwrap();
        fs::write(&fault, "exit only this listener").unwrap();
        drop(UnixStream::connect(&source.endpoint.address).unwrap());
        let deadline = Instant::now() + STATE_WAIT;
        while UnixStream::connect(&source.endpoint.address).is_ok() {
            assert!(Instant::now() < deadline, "the listener never exited");
            thread::sleep(Duration::from_millis(20));
        }
        // A client that attached before the listener exited still reaches
        // the Host, so the endpoint keeps its owner until it leaves.
        assert!(!local_host_socket_owner_absent(&source));
        attached.detach().unwrap();
        let deadline = Instant::now() + STATE_WAIT;
        while !local_host_socket_owner_absent(&source) {
            assert!(
                Instant::now() < deadline,
                "the exact live Host never let go of its endpoint"
            );
            thread::sleep(Duration::from_millis(20));
        }
        // Concurrent readers must use direct exact-generation evidence, not a
        // shared stale numeric-PID snapshot. No reader mutates either process.
        thread::scope(|scope| {
            let readers: Vec<_> = (0..16)
                .map(|_| scope.spawn(|| local_host_socket_owner_absent(&source)))
                .collect();
            for reader in readers {
                assert!(reader.join().unwrap());
            }
        });
        assert_eq!(
            probe_local_process_generation(&source.provider_process).unwrap(),
            LocalProcessGenerationStatus::Live
        );
        let receipt = rehoster.rehost(request.clone()).unwrap();
        assert_eq!(receipt.conversation_id(), Some("conversation-socket-owner"));
        wait_for_process_absent(&source.provider_process);
        wait_for_process_absent(&source.host_process);
        wait_for_file_content(&marker, b"conversation-socket-owner");
        let replay = rehoster.rehost(request).unwrap();
        assert!(replay.replayed());
        assert_eq!(replay.replacement_receipt(), receipt.replacement_receipt());
        assert_eq!(
            fs::read_to_string(&marker).unwrap(),
            "conversation-socket-owner"
        );
    }));
    stop_ready_managed_test_sessions(&discovery, &home);
    if let Err(error) = scenario {
        resume_unwind(error);
    }
}
