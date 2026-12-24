use super::*;

// Many releases share one control-plane build, so a CLI of another release
// sees the recorded owner as the same build installed elsewhere. An owner that
// is only slow must keep its place (#1724). Hiding its socket gives the CLI the
// same unavailable endpoint while the owner keeps running.
#[test]
fn an_owner_that_does_not_answer_keeps_its_place_against_another_installation() {
    let _fixture = process_fixture_lock();
    let temporary = tempfile::Builder::new()
        .prefix("dure-unanswered-owner-")
        .tempdir_in("/tmp")
        .unwrap();
    fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let root = temporary.path();
    write_provider_runtime_integration_fixture(root);
    let hmux = root.join("hmux");
    write_fixture_executable(&hmux, b"#!/bin/sh\nexit 1\n");
    let boot = output_with_recovery(&mut cli_command(
        root,
        &hmux,
        &["backend", "reconcile", "--json"],
    ));
    assert!(
        boot.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&boot.stdout),
        String::from_utf8_lossy(&boot.stderr)
    );
    let owner = read_descriptor(root);
    let recorded = fs::read(root.join("backend/control-plane.json")).unwrap();
    let other_release = root.join("other-release");
    fs::create_dir(&other_release).unwrap();
    let other_control_plane = other_release.join("dure-control-plane");
    copy_fixture_executable(
        env!("CARGO_BIN_EXE_dure-control-plane"),
        &other_control_plane,
    );
    let hidden_socket = owner.socket_path.with_extension("hidden");
    fs::rename(&owner.socket_path, &hidden_socket).unwrap();

    shorten_cli_wait(
        root,
        "local-backend-service-wait.mjs",
        "const SERVICE_READY_MS = 15_000;",
        1500,
    );
    let refused = command_with_control_plane(
        root,
        &hmux,
        &other_control_plane,
        &["profiles", "list", "--json"],
    );
    assert_eq!(
        refused.status.code(),
        Some(2),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&refused.stdout),
        String::from_utf8_lossy(&refused.stderr)
    );
    let receipt: Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(receipt["error"]["code"], "recovering");
    assert_eq!(
        fs::read(root.join("backend/control-plane.json")).unwrap(),
        recorded
    );
    assert_eq!(
        locked_service_generations(root),
        vec![owner.generation.clone()]
    );
    assert!(unsafe { libc::kill(owner.process_id, 0) } == 0);
    assert!(
        !root
            .join("backend/replacement-intents")
            .join(format!("{}.json", owner.generation))
            .exists()
    );

    fs::rename(&hidden_socket, &owner.socket_path).unwrap();
    let joined = command_with_control_plane(
        root,
        &hmux,
        &other_control_plane,
        &["profiles", "list", "--json"],
    );
    assert!(
        joined.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&joined.stdout),
        String::from_utf8_lossy(&joined.stderr)
    );
    let catalog: Value =
        serde_json::from_slice(&fs::read(root.join("backend-profiles.json")).unwrap()).unwrap();
    assert_eq!(
        catalog["profiles"][0]["expected"]["generation"],
        owner.generation
    );
    assert_eq!(
        fs::read(root.join("backend/control-plane.json")).unwrap(),
        recorded
    );
    stop_owned_service(root, &owner);
}

// An activation from another installation puts its own backend in place of
// the recorded owner. An owner that does not answer can't be handed over, so
// the activation waits until its process is gone (#1995): its generation lock
// is the proof. Before, it published the successor and left the owner running
// beside it.
#[test]
fn an_activation_waits_until_an_owner_that_does_not_answer_is_gone() {
    let _fixture = process_fixture_lock();
    let temporary = tempfile::Builder::new()
        .prefix("dure-unanswered-activation-")
        .tempdir_in("/tmp")
        .unwrap();
    fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let root = temporary.path();
    let hmux = root.join("hmux");
    write_fixture_executable(&hmux, b"#!/bin/sh\nexit 1\n");
    let boot = output_with_recovery(&mut cli_command(
        root,
        &hmux,
        &["backend", "reconcile", "--json"],
    ));
    assert!(
        boot.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&boot.stdout),
        String::from_utf8_lossy(&boot.stderr)
    );
    let owner = read_descriptor(root);
    let recorded = fs::read(root.join("backend/control-plane.json")).unwrap();
    let other_release = root.join("other-release");
    fs::create_dir(&other_release).unwrap();
    let other_control_plane = other_release.join("dure-control-plane");
    copy_fixture_executable(
        env!("CARGO_BIN_EXE_dure-control-plane"),
        &other_control_plane,
    );
    let hidden_socket = owner.socket_path.with_extension("hidden");
    fs::rename(&owner.socket_path, &hidden_socket).unwrap();

    let refused = output_past_slow_start(
        cli_command(root, &hmux, &["backend", "activate", "--json"])
            .env("DURE_CONTROL_PLANE_BIN", &other_control_plane),
        || false,
    );
    assert!(
        waits_for_an_older_backend(&refused),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&refused.stdout),
        String::from_utf8_lossy(&refused.stderr)
    );
    assert_eq!(
        fs::read(root.join("backend/control-plane.json")).unwrap(),
        recorded
    );
    assert!(unsafe { libc::kill(owner.process_id, 0) } == 0);
    assert!(locked_service_generations(root).contains(&owner.generation));

    // Once the owner answers, the activation hands it over, and the staged
    // backend the refused attempt left takes its place.
    fs::rename(&hidden_socket, &owner.socket_path).unwrap();
    let activated = command_with_control_plane(
        root,
        &hmux,
        &other_control_plane,
        &["backend", "activate", "--json"],
    );
    assert!(
        activated.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&activated.stdout),
        String::from_utf8_lossy(&activated.stderr)
    );
    let successor = read_descriptor(root);
    assert_ne!(successor.generation, owner.generation);
    wait_owned_service_exit(&owner);
    assert_eq!(
        locked_service_generations(root),
        vec![successor.generation.clone()]
    );
    stop_owned_service(root, &successor);
    assert_service_locks_stably_released(root);
}

// A CLI of a newer build replaces an older build's backend by itself. One
// that does not answer is replaced only while nothing holds its generation
// lock: a held lock means its process still runs (#1995).
#[test]
fn an_upgrade_replaces_a_source_that_does_not_answer_only_once_its_lock_is_free() {
    let _fixture = process_fixture_lock();
    let temporary = tempfile::Builder::new()
        .prefix("dure-unanswered-upgrade-")
        .tempdir_in("/tmp")
        .unwrap();
    fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let root = temporary.path();
    let generation = "local-v1-11111111111111111111111111111111";
    let hmux = root.join("hmux");
    write_fixture_executable(&hmux, b"#!/bin/sh\nexit 1\n");
    copy_fixture_executable(&hmux, root.join("hmux-runtime"));
    fs::create_dir(root.join("hmux-discovery")).unwrap();
    fs::set_permissions(
        root.join("hmux-discovery"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    let manifest = repository_build_identity_manifest();
    let source_build = manifest["previousBuildId"].as_str().unwrap();
    let capabilities = control_plane_identity().capabilities;
    let socket_path = write_schema_four_descriptor(root, generation, source_build);
    write_local_backend_profile_at(root, generation, &capabilities, &socket_path);
    let recorded = fs::read(root.join("backend/control-plane.json")).unwrap();
    // The source's process, which still holds its generation.
    let source_lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(root.join(format!("backend/service.{generation}.lock")))
        .unwrap();
    assert_eq!(
        unsafe { libc::flock(source_lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );

    let refused = output_past_slow_start(
        &mut cli_command(root, &hmux, &["profiles", "list", "--json"]),
        || false,
    );
    assert!(
        waits_for_an_older_backend(&refused),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&refused.stdout),
        String::from_utf8_lossy(&refused.stderr)
    );
    assert_eq!(
        fs::read(root.join("backend/control-plane.json")).unwrap(),
        recorded
    );

    drop(source_lock);
    let upgraded = output_with_recovery(&mut cli_command(
        root,
        &hmux,
        &["profiles", "list", "--json"],
    ));
    assert!(
        upgraded.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&upgraded.stdout),
        String::from_utf8_lossy(&upgraded.stderr)
    );
    let descriptor = read_descriptor(root);
    assert_ne!(descriptor.generation, generation);
    assert_eq!(
        descriptor.build_id.as_deref(),
        Some(control_plane_identity().build_id)
    );
    stop_owned_service(root, &descriptor);
    assert_service_locks_stably_released(root);
}

// A source that answers is handed over: its successor takes its place, then
// the source is told to stop. One that acknowledges the stop and then hangs
// still runs, so the successor takes authority only once the source's
// generation lock is free, never because the source stopped answering
// (#1995). The fixture source acknowledges the stop and closes its socket;
// the test keeps its generation lock, as the hung process would.
#[test]
fn a_successor_takes_authority_only_once_a_source_that_acknowledged_its_stop_is_gone() {
    let _fixture = process_fixture_lock();
    let temporary = tempfile::Builder::new()
        .prefix("dure-hung-source-")
        .tempdir_in("/tmp")
        .unwrap();
    fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let root = temporary.path();
    write_provider_runtime_integration_fixture(root);
    let generation = "local-v1-11111111111111111111111111111111";
    let capabilities = [
        "agent_checkpoint.binding.ensure",
        "agent_runtime.inspect",
        "agent_runtime.stop",
    ];
    let hmux = root.join("hmux");
    write_fixture_executable(&hmux, b"#!/bin/sh\nexit 1\n");
    fs::create_dir(root.join("hmux-discovery")).unwrap();
    let source = start_backend_fixture(
        root,
        generation,
        Some("dure-control-plane/v28-schedule-retention"),
        capabilities.to_vec(),
        Some(&hmux),
    );
    write_local_backend_profile(root, generation, &capabilities);
    let source_lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(root.join(format!("backend/service.{generation}.lock")))
        .unwrap();
    assert_eq!(
        unsafe { libc::flock(source_lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    let intent = root
        .join("backend/replacement-intents")
        .join(format!("{generation}.json"));
    let profile_generation = || {
        let catalog: Value =
            serde_json::from_slice(&fs::read(root.join("backend-profiles.json")).unwrap()).unwrap();
        catalog["profiles"][0]["expected"]["generation"]
            .as_str()
            .unwrap()
            .to_string()
    };

    shorten_takeover_wait(root);
    let refused = output_past_slow_start(
        &mut cli_command(root, &hmux, &["profiles", "list", "--json"]),
        || read_descriptor(root).generation != generation,
    );
    let successor = read_descriptor(root);
    if successor.generation == generation {
        // Never switched, so the source was never told to stop: stop it here
        // so the failure below is reported instead of a hang.
        backend_request(
            root,
            &successor,
            "backend.shutdown",
            &[],
            json!({ "schemaVersion": 1 }),
        );
    }
    // The source acknowledged the stop and closed its socket.
    source.join().unwrap();
    assert!(
        waits_for_an_older_backend(&refused),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&refused.stdout),
        String::from_utf8_lossy(&refused.stderr)
    );
    assert_ne!(successor.generation, generation);
    assert!(intent.exists());
    // What only reads asks the successor already, which says that it waits.
    assert_eq!(profile_generation(), successor.generation);

    // An older CLI takes silence for the end and drops the intent. The
    // successor still doesn't take over, and the source can still be found.
    fs::remove_file(&intent).unwrap();
    let refused = backend_request(
        root,
        &successor,
        "agent_checkpoint.binding.ensure",
        &[],
        json!({ "schemaVersion": 1 }),
    );
    assert_eq!(refused["error"]["code"], "recovering", "{refused}");
    let previous = cli_command(root, &hmux, &["backend", "previous", "--json"])
        .env("DURE_TEST_REPLACEMENT_WAIT_MS", "250")
        .output()
        .unwrap();
    let previous: Value = serde_json::from_slice(&previous.stdout).unwrap();
    assert_eq!(previous["generation"], generation, "{previous}");
    // Nor does an activation call it ready.
    let refused = cli_command(root, &hmux, &["backend", "activate", "--json"])
        .output()
        .unwrap();
    assert!(waits_for_an_older_backend(&refused), "{refused:?}");

    drop(source_lock);
    let upgraded = output_with_recovery(&mut cli_command(
        root,
        &hmux,
        &["profiles", "list", "--json"],
    ));
    assert!(
        upgraded.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&upgraded.stdout),
        String::from_utf8_lossy(&upgraded.stderr)
    );
    // The successor removes what is left of the replacement once it is in charge.
    let deadline = Instant::now() + Duration::from_secs(10);
    while intent.exists() {
        assert!(Instant::now() < deadline, "the intent is still there");
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(read_descriptor(root).generation, successor.generation);
    assert_eq!(profile_generation(), successor.generation);
    stop_owned_service(root, &successor);
    assert_service_locks_stably_released(root);
}
