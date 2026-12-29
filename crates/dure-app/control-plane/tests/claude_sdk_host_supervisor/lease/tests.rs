use crate::backend_runtime_root::endpoint_in;
use crate::source::claude_sdk_host_supervisor::lease::*;
use hmux_client::exact_local_process_generation;
use std::fs;
use std::path::Path;

fn fixture(root: &Path) -> PublishedHost {
    let process = exact_local_process_generation(std::process::id()).unwrap();
    let runtime_directory = root.join("ch.0123456789abcdef");
    PublishedHost::new(
        ClaudeSdkHostLease {
            capability: "a".repeat(64),
            endpoint: endpoint_in(root, "ch.0123456789abcdef", "host.sock"),
            host_generation: "independent-host-generation".into(),
            process_id: process.process_id,
        },
        process,
        runtime_directory,
    )
}

const RECORD: &str = "host-0123456789abcdef.json";

#[test]
fn private_lease_round_trips_one_exact_native_generation() {
    let root = crate::fixture_files::private_root();
    let lock = HostLaunchLock::acquire(root.path()).unwrap();
    let original = fixture(root.path());
    lock.publish(RECORD, &original).unwrap();
    let adopted = lock.read(RECORD, root.path()).unwrap().unwrap();
    assert!(adopted.live().unwrap());
    assert_eq!(adopted.process, original.process);
    assert_eq!(adopted.lease().capability(), original.lease().capability());
    assert!(!format!("{:?}", adopted.lease()).contains(&"a".repeat(64)));
}

#[cfg(unix)]
#[test]
fn unsafe_or_retargeted_lease_never_becomes_an_adopted_handle() {
    let root = crate::fixture_files::private_root();
    let lock = HostLaunchLock::acquire(root.path()).unwrap();
    lock.publish(RECORD, &fixture(root.path())).unwrap();
    assert!(
        lock.read(RECORD, &root.path().join("another-backend"))
            .is_err()
    );
    let path = root.path().join(RECORD);
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(lock.read(RECORD, root.path()).is_err());
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(root.path().join("missing"), &path).unwrap();
    assert!(lock.read(RECORD, root.path()).is_err());
}

#[test]
fn records_name_each_builds_lease_and_the_legacy_one_only() {
    let root = crate::fixture_files::private_root();
    let lock = HostLaunchLock::acquire(root.path()).unwrap();
    lock.publish(RECORD, &fixture(root.path())).unwrap();
    lock.publish(LEGACY_RECORD, &fixture(root.path())).unwrap();
    for unrelated in ["host-stderr.log", "host-short.json", ".host-0123.json.tmp"] {
        fs::write(root.path().join(unrelated), b"").unwrap();
    }
    assert_eq!(
        lock.records().unwrap(),
        vec![LEGACY_RECORD.to_owned(), RECORD.to_owned()]
    );
    assert_eq!(record_name("0123456789abcdef"), RECORD);
    lock.remove(RECORD).unwrap();
    lock.remove(RECORD).unwrap();
    assert_eq!(lock.records().unwrap(), vec![LEGACY_RECORD.to_owned()]);
}
