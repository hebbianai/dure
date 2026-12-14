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
