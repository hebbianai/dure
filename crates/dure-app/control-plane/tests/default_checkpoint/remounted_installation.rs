use super::*;

// A filesystem gets its device number when it is mounted, and btrfs, ZFS and
// overlay mounts can get another one at the next boot. These tests rewrite the
// recorded numbers the way such a reboot changes the observed ones.
const DEVICE_NUMBERS: [&str; 4] = [
    "/controlPlaneIdentity/executableDevice",
    "/hmuxExecutableDevice",
    "/hmuxRuntimeExecutableDevice",
    "/hmuxDiscoveryDevice",
];

fn descriptor_value(root: &Path) -> Value {
    serde_json::from_slice(&fs::read(root.join("backend/control-plane.json")).unwrap()).unwrap()
}

fn device_numbers(descriptor: &Value) -> Vec<Value> {
    DEVICE_NUMBERS
        .iter()
        .map(|pointer| descriptor.pointer(pointer).unwrap().clone())
        .collect()
}

pub(super) fn record_other_device_numbers(root: &Path) {
    let mut descriptor = descriptor_value(root);
    for pointer in DEVICE_NUMBERS {
        let device = descriptor.pointer_mut(pointer).unwrap();
        let other = device
            .as_str()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            .wrapping_add(1);
        *device = Value::String(other.to_string());
    }
    let staged = root.join("backend/control-plane.remounted.json");
    write_owner_file(&staged, format!("{descriptor}\n").as_bytes());
    fs::rename(staged, root.join("backend/control-plane.json")).unwrap();
}

#[test]
fn a_stopped_backend_restarts_its_generation_when_only_device_numbers_changed() {
    let _fixture = process_fixture_lock();
    let temporary = tempfile::Builder::new()
        .prefix("dure-remounted-installation-")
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
    let booted = read_descriptor(root);
    let observed_devices = device_numbers(&descriptor_value(root));

    for command in ["reconcile", "activate"] {
        let stopped = read_descriptor(root);
        stop_owned_service(root, &stopped);
        record_other_device_numbers(root);

        let restarted = output_with_recovery(&mut cli_command(
            root,
            &hmux,
            &["backend", command, "--json"],
        ));
        assert!(
            restarted.status.success(),
            "{command}: stdout={} stderr={}",
            String::from_utf8_lossy(&restarted.stdout),
            String::from_utf8_lossy(&restarted.stderr)
        );
        let descriptor = read_descriptor(root);
        assert_eq!(descriptor.generation, booted.generation, "{command}");
        assert_ne!(descriptor.process_id, stopped.process_id, "{command}");
        assert!(backend_ping_available(&descriptor), "{command}");
        assert_eq!(
            device_numbers(&descriptor_value(root)),
            observed_devices,
            "{command}: the restarted service records the numbers it observes"
        );
        assert!(
            !root
                .join("backend/replacement-intents")
                .join(format!("{}.json", booted.generation))
                .exists(),
            "{command}"
        );
    }
    let profiles: Value =
        serde_json::from_slice(&fs::read(root.join("backend-profiles.json")).unwrap()).unwrap();
    assert_eq!(
        profiles["profiles"][0]["expected"]["generation"],
        booted.generation
    );
    stop_owned_service(root, &read_descriptor(root));
}

#[test]
fn a_running_backend_keeps_its_exact_recorded_identity() {
    let _fixture = process_fixture_lock();
    let temporary = tempfile::Builder::new()
        .prefix("dure-running-device-identity-")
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
    let running = read_descriptor(root);
    let recorded = fs::read(root.join("backend/control-plane.json")).unwrap();
    record_other_device_numbers(root);
    let remounted = fs::read(root.join("backend/control-plane.json")).unwrap();

    let refused = command(root, &hmux, &["profiles", "list", "--json"]);
    assert_eq!(refused.status.code(), Some(2));
    let receipt: Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(receipt["error"]["code"], "local_backend_executable_changed");
    assert_eq!(
        fs::read(root.join("backend/control-plane.json")).unwrap(),
        remounted
    );
    assert!(backend_ping_available(&running));

    let staged = root.join("backend/control-plane.recorded.json");
    write_owner_file(&staged, &recorded);
    fs::rename(staged, root.join("backend/control-plane.json")).unwrap();
    stop_owned_service(root, &running);
}
