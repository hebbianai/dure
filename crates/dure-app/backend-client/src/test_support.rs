//! Fixture writers shared by this crate's tests and the desktop app's
//! transport tests.
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use crate::{
    BACKEND_PROTOCOL_API, BACKEND_RESPONSE_KIND, BackendProfile, ExpectedBackend, FileIdentity,
    PERSISTENT_CAPABILITY, ProfileAuth, ProfileEndpoint, ProfileTransport, ProfileTrust,
    ProtocolRange, ProtocolVersion, SSH_GATEWAY_CAPABILITY, SelectedProfile, SshReferences, now_ms,
    ssh_references,
};

/// Writes `source` as a new owner-only file, executable when asked.
pub fn write_owner_file(path: &Path, source: &[u8], executable: bool) {
    if executable {
        return write_program(path, source);
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(source).unwrap();
    file.sync_all().unwrap();
}

/// Writes a new program through a short-lived writer process. A child that
/// another test thread forks meanwhile would otherwise inherit this process's
/// writable descriptor, and Linux refuses to run a file that is open for
/// writing (`ETXTBSY`).
fn write_program(path: &Path, source: &[u8]) {
    let status = Command::new("/bin/sh")
        .args([
            "-c",
            r#"umask 077 && set -C && printf '%s' "$1" > "$2" && chmod 700 "$2""#,
            "writer",
        ])
        .arg(OsStr::from_bytes(source))
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success(), "write {}: {status}", path.display());
}

/// Writes the shared SSH reference catalog (`testdata/ssh-reference-catalog.json`,
/// which the CLI's tests read too) under `root`, with its material files, and
/// returns each placeholder's path.
pub fn write_ssh_reference_fixture(root: &Path) -> BTreeMap<String, PathBuf> {
    let paths = BTreeMap::from([
        ("__IDENTITY_A__".into(), root.join("identity-a")),
        ("__IDENTITY_B__".into(), root.join("identity-b")),
        ("__KNOWN_HOSTS_A__".into(), root.join("known-hosts-a")),
        ("__KNOWN_HOSTS_B__".into(), root.join("known-hosts-b")),
    ]);
    for path in paths.values() {
        write_owner_file(path, b"fixture-material\n", false);
    }
    let mut catalog: Value =
        serde_json::from_str(include_str!("../testdata/ssh-reference-catalog.json")).unwrap();
    for entry in catalog["references"].as_array_mut().unwrap() {
        let token = entry["path"].as_str().unwrap();
        entry["path"] = Value::from(paths[token].to_str().unwrap());
    }
    write_owner_file(
        &root.join(ssh_references::CATALOG_FILE),
        format!("{catalog}\n").as_bytes(),
        false,
    );
    paths
}

// Profile catalogs, profiles and backend answers the transport tests build on.
pub fn write_catalog(root: &Path, profile: Value) {
    write_catalog_profiles(root, vec![profile]);
}

pub fn write_catalog_profiles(root: &Path, profiles: Vec<Value>) {
    write_owner_file(
        &root.join("backend-profiles.json"),
        format!(
            "{}\n",
            json!({
                "schemaVersion": 1,
                "kind": "dure.backend_profiles",
                "profiles": profiles
            })
        )
        .as_bytes(),
        false,
    );
}

pub fn replace_catalog(root: &Path, profile: Value) {
    replace_catalog_profiles(root, vec![profile]);
}

pub fn replace_catalog_profiles(root: &Path, profiles: Vec<Value>) {
    let temporary = root.join("backend-profiles.next.json");
    write_owner_file(
        &temporary,
        format!(
            "{}\n",
            json!({
                "schemaVersion": 1,
                "kind": "dure.backend_profiles",
                "profiles": profiles
            })
        )
        .as_bytes(),
        false,
    );
    std::fs::rename(temporary, root.join("backend-profiles.json")).unwrap();
}

pub fn local_profile(socket_path: &Path) -> Value {
    json!({
        "id": "local",
        "default": true,
        "transport": {
            "kind": "local",
            "endpoint": { "kind": "unix_socket", "path": socket_path }
        },
        "auth": { "kind": "peer" },
        "trust": { "kind": "local_peer" },
        "expected": {
            "backendId": "dure-local",
            "generation": "local-v1-11111111111111111111111111111111",
            "protocol": {
                "minimum": { "major": 1, "minor": 0 },
                "maximum": { "major": 1, "minor": 0 }
            },
            "capabilities": [
                "backend.connection.persistent",
                "client_view.authority.read",
                "agent_conversation.read.v7",
                "agent_runtime.transition",
                "dispatch.stop.status"
            ]
        },
        "deadlineMs": 2_000
    })
}

pub fn remote_profile(profile_id: &str, default: bool) -> Value {
    json!({
        "id": profile_id,
        "default": default,
        "transport": {
            "kind": "ssh",
            "host": "build.example.test",
            "port": 22,
            "user": "dure_runner",
            "endpoint": { "kind": "tcp", "host": "127.0.0.1", "port": 4681 }
        },
        "auth": {
            "kind": "identity_file",
            "reference": format!("credential-profile:{profile_id}")
        },
        "trust": {
            "kind": "known_hosts",
            "reference": format!("known-hosts-profile:{profile_id}")
        },
        "expected": {
            "backendId": format!("backend-{profile_id}"),
            "generation": format!("generation-{profile_id}"),
            "protocol": {
                "minimum": { "major": 1, "minor": 0 },
                "maximum": { "major": 1, "minor": 0 }
            },
            "capabilities": [
                "backend.connection.persistent",
                "client_view.authority.read"
            ]
        },
        "deadlineMs": 2_000
    })
}

pub fn response_for(request: &Value, backend_id: &str, generation: &str) -> Vec<u8> {
    format!(
        "{}\n",
        json!({
            "schemaVersion": 1,
            "apiVersion": BACKEND_PROTOCOL_API,
            "kind": BACKEND_RESPONSE_KIND,
            "requestId": request["requestId"],
            "backend": {
                "id": backend_id,
                "generation": generation,
                "protocol": { "major": 1, "minor": 0 },
                "capabilities": [
                    "backend.connection.persistent",
                    "client_view.authority.read",
                    "agent_conversation.read.v7",
                    "agent_runtime.transition",
                    "dispatch.stop.status"
                ],
                "observedAtMs": now_ms().unwrap()
            },
            "result": { "schemaVersion": 1, "authority": null }
        })
    )
    .into_bytes()
}

pub fn ssh_selected(endpoint: ProfileEndpoint) -> SelectedProfile {
    SelectedProfile {
        profile: BackendProfile {
            ssh: None,
            id: "remote-build".into(),
            default: true,
            transport: ProfileTransport::Ssh {
                host: "build.example.test".into(),
                port: 22,
                user: "dure_runner".into(),
                endpoint,
                batch_mode: true,
                strict_host_key_checking: "yes".into(),
                connect_timeout_ms: Some(1_500),
            },
            auth: ProfileAuth::SshAgent,
            trust: ProfileTrust::KnownHosts {
                reference: "known-hosts-profile:remote-build".into(),
            },
            expected: ExpectedBackend {
                backend_id: "remote-backend".into(),
                generation: "remote-v1".into(),
                protocol: ProtocolRange {
                    minimum: ProtocolVersion { major: 1, minor: 0 },
                    maximum: ProtocolVersion { major: 1, minor: 0 },
                },
                capabilities: vec![PERSISTENT_CAPABILITY.into(), SSH_GATEWAY_CAPABILITY.into()],
            },
            deadline_ms: 5_000,
        },
        ssh_references: Some(SshReferences {
            known_hosts_file: FileIdentity {
                path: PathBuf::from("/tmp/dure-known-hosts"),
                digest: [0; 32],
                device: 1,
                inode: 2,
                size: 3,
                modified_seconds: 4,
                modified_nanoseconds: 5,
                changed_seconds: 6,
                changed_nanoseconds: 7,
            },
            identity_file: None,
            ssh_config_alias: None,
        }),
        app_host_id: None,
        catalog_profile_ids: BTreeSet::from(["remote-build".into()]),
    }
}

/// Whether this kernel names a socket's peer exactly. A Linux kernel
/// before 6.5 gives no pidfd of it, so there a backend proves nothing.
pub fn exact_peers() -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd as _;
        let (left, _right) = std::os::unix::net::UnixStream::pair().unwrap();
        let mut pidfd: libc::c_int = -1;
        let mut length = libc::socklen_t::try_from(std::mem::size_of_val(&pidfd)).unwrap();
        // SAFETY: pidfd is writable storage of the advertised size, and
        // left is a live socket.
        let result = unsafe {
            libc::getsockopt(
                left.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERPIDFD,
                std::ptr::addr_of_mut!(pidfd).cast(),
                &mut length,
            )
        };
        if result == 0 {
            // SAFETY: the kernel created this descriptor for this call.
            unsafe { libc::close(pidfd) };
        }
        result == 0
    }
    #[cfg(not(target_os = "linux"))]
    true
}
