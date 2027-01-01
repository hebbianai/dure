//! Fixture writers shared by this crate's tests and the desktop app's
//! transport tests.
#[cfg(target_os = "linux")]
#[path = "../tests/support/sshd.rs"]
pub mod sshd;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

#[cfg(unix)]
use crate::fixture_executable::write_fixture_executable;
use crate::{
    BACKEND_PROTOCOL_API, BACKEND_RESPONSE_KIND, BackendProfile, ExpectedBackend, FileIdentity,
    FileState, PERSISTENT_CAPABILITY, ProfileAuth, ProfileEndpoint, ProfileTransport, ProfileTrust,
    ProtocolRange, ProtocolVersion, SSH_GATEWAY_CAPABILITY, SelectedProfile, SshReferences, now_ms,
    ssh_references,
};

/// A private SSH server that runs this build's gateway with the arguments
/// the client sent. To lose a receipt, let the backend answer one request
/// and close the stream without forwarding that frame to the client.
#[cfg(target_os = "linux")]
pub fn remote_machine(lab: &Path, program: &str, lose_reply: bool) -> sshd::Machine {
    sshd::keygen(&lab.join("client_key"));
    std::fs::copy(lab.join("client_key.pub"), lab.join("authorized_keys")).unwrap();
    let gateway = lab.join("gateway");
    let command = if lose_reply {
        format!("head -n 1 | '{program}' \"$@\" | head -n 1 > /dev/null")
    } else {
        format!("exec '{program}' \"$@\"")
    };
    write_fixture_executable(
        &gateway,
        format!("#!/bin/sh\nset -f\nset -- $SSH_ORIGINAL_COMMAND\nshift\n{command}\n"),
    );
    sshd::Machine::start(
        lab,
        "remote",
        &format!("ForceCommand {}\n", gateway.display()),
    )
}

/// Writes `source` as a new owner-only file, executable when asked. On Windows
/// a file's name says whether it can run, so none is asked for there.
pub fn write_owner_file(path: &Path, source: &[u8], executable: bool) {
    if executable {
        assert!(!path.exists(), "{} already exists", path.display());
        #[cfg(unix)]
        return write_fixture_executable(path, source);
        #[cfg(windows)]
        panic!("no fixture program on Windows");
    }
    let mut file = dure_private_files::create_private_file(path).unwrap();
    file.write_all(source).unwrap();
    file.sync_all().unwrap();
}

/// Lets every account read `path`.
pub fn for_everyone(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    #[cfg(windows)]
    grant_everyone(path, "R");
}

/// Opens `path` as far as Dure refuses what it could otherwise close: for
/// others to read it, on Windows for them to change it.
pub fn open_too_far(path: &Path) {
    #[cfg(unix)]
    for_everyone(path);
    #[cfg(windows)]
    grant_everyone(path, "M");
}

/// Gives every account `rights`, as `icacls` writes them, on `path`.
#[cfg(windows)]
pub fn grant_everyone(path: &Path, rights: &str) {
    let output = std::process::Command::new("icacls")
        .arg(path)
        .args(["/grant", &format!("*S-1-1-0:{rights}")])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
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

/// `address` is a socket's path, and on Windows a pipe's name.
pub fn local_profile(address: &Path) -> Value {
    #[cfg(unix)]
    let endpoint = json!({ "kind": "unix_socket", "path": address });
    #[cfg(windows)]
    let endpoint = json!({ "kind": "windows_named_pipe", "name": address });
    json!({
        "id": "local",
        "default": true,
        "transport": {
            "kind": "local",
            "endpoint": endpoint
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
                state: FileState {
                    size: 3,
                    // A file that stays as it is while other tests run.
                    ..FileState::of(
                        &dure_private_files::Entry::at(&std::env::current_exe().unwrap()).unwrap(),
                    )
                },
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
    // Windows doesn't ask a pipe for its exact process yet (`peer::exact_peer`).
    #[cfg(not(target_os = "linux"))]
    !cfg!(windows)
}

/// A disposable loopback profile with one name and all of its pinned keys.
#[cfg(target_os = "linux")]
pub fn loopback_profile(
    lab: &Path,
    port: u16,
    pins: &[&str],
    endpoint: ProfileEndpoint,
) -> SelectedProfile {
    let mut selected = ssh_selected(endpoint);
    let ProfileTransport::Ssh {
        host,
        port: saved_port,
        user,
        ..
    } = &mut selected.profile.transport
    else {
        unreachable!()
    };
    *host = "127.0.0.1".into();
    *saved_port = port;
    *user = sshd::current_username();
    selected.profile.auth = ProfileAuth::IdentityFile {
        reference: "credential-profile:remote-build".into(),
    };
    selected.profile.deadline_ms = 15_000;
    let file = lab.join(format!("keys-{port}"));
    let lines: String = pins
        .iter()
        .map(|key| format!("[127.0.0.1]:{port} {key}\n"))
        .collect();
    write_owner_file(&file, lines.as_bytes(), false);
    let identity = |path| ssh_references::material_identity_with_hook(path, || {}).unwrap();
    let files = selected.ssh_references.as_mut().unwrap();
    files.known_hosts_file = identity(file);
    files.identity_file = Some(identity(lab.join("client_key")));
    selected
}
