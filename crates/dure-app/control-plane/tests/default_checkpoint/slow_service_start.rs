//! A control plane on a slower machine can take longer than 4 s to open or
//! migrate its store. The CLI waits for one it started while that process runs,
//! on a first start and for a staged successor alike (#1976).

use super::*;

/// The real control plane, whose `serve` starts five seconds late.
fn slow_control_plane(root: &Path) -> PathBuf {
    let path = root.join("slow-control-plane");
    write_fixture_executable(
        &path,
        format!(
            "#!/bin/sh\nif [ \"$1\" = serve ]; then sleep 5; fi\nexec '{}' \"$@\"\n",
            env!("CARGO_BIN_EXE_dure-control-plane")
        )
        .as_bytes(),
    );
    path
}

fn temporary_home(prefix: &str) -> tempfile::TempDir {
    let temporary = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in("/tmp")
        .unwrap();
    fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700)).unwrap();
    temporary
}

#[test]
fn a_first_start_waits_for_a_slow_backend_it_started() {
    let _fixture = process_fixture_lock();
    let temporary = temporary_home("dure-slow-first-start-");
    let root = temporary.path();
    let hmux = root.join("hmux");
    write_fixture_executable(&hmux, b"#!/bin/sh\nexit 1\n");
    let control_plane = slow_control_plane(root);

    let activated = command_with_control_plane(
        root,
        &hmux,
        &control_plane,
        &["backend", "activate", "--json"],
    );
    assert!(
        activated.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&activated.stdout),
        String::from_utf8_lossy(&activated.stderr)
    );
    let descriptor = read_descriptor(root);
    stop_owned_service(root, &descriptor);
    let receipt: Value = serde_json::from_slice(&activated.stdout).unwrap();
    assert_eq!(receipt["status"], "ready");
    assert_eq!(receipt["authority"]["generation"], descriptor.generation);
}

#[test]
fn a_staged_upgrade_waits_for_a_slow_successor_it_started() {
    let _fixture = process_fixture_lock();
    let temporary = temporary_home("dure-slow-staged-upgrade-");
    let root = temporary.path();
    let source_generation = "local-v1-11111111111111111111111111111111";
    let capabilities = [
        "agent_checkpoint.binding.ensure",
        "agent_runtime.inspect",
        "agent_runtime.stop",
    ];
    let hmux = root.join("hmux");
    write_fixture_executable(&hmux, b"#!/bin/sh\nexit 1\n");
    dure_private_files::create_private_directory(&root.join("hmux-discovery")).unwrap();
    let source = start_backend_fixture(
        root,
        source_generation,
        Some("dure-control-plane/v28-schedule-retention"),
        capabilities.to_vec(),
        Some(&hmux),
    );
    write_local_backend_profile(root, source_generation, &capabilities);
    let control_plane = slow_control_plane(root);

    let upgraded =
        command_with_control_plane(root, &hmux, &control_plane, &["profiles", "list", "--json"]);
    let target = read_descriptor(root);
    if target.generation == source_generation {
        let response = backend_request(
            root,
            &target,
            "backend.shutdown",
            &[],
            json!({ "schemaVersion": 1 }),
        );
        assert_eq!(response["result"]["status"], "stopping");
    }
    source.join().unwrap();
    if target.generation != source_generation {
        stop_owned_service(root, &target);
    }

    assert!(
        upgraded.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&upgraded.stdout),
        String::from_utf8_lossy(&upgraded.stderr)
    );
    assert_ne!(target.generation, source_generation);
    assert!(
        !root
            .join("backend/replacement-intents")
            .join(format!("{source_generation}.json"))
            .exists()
    );
}
