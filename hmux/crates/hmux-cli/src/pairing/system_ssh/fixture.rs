//! An `ssh` stand-in for these tests: a shell script in a private directory.

use super::*;

/// The stand-in is written by a short-lived writer process. A child that
/// another test thread forks meanwhile would otherwise inherit this process's
/// writable descriptor, and Linux refuses to run a file open for writing
/// (`ETXTBSY`).
pub(super) fn wrapper(script: &str) -> (tempfile::TempDir, SystemSsh) {
    let directory = tempfile::tempdir().unwrap();
    let program = directory.path().join("ssh-fixture");
    let status = Command::new("/bin/sh")
        .args([
            "-c",
            r#"printf '%s' "$1" > "$2" && chmod 700 "$2""#,
            "writer",
        ])
        .arg(format!("#!/bin/sh\n{script}\n"))
        .arg(&program)
        .status()
        .unwrap();
    assert!(status.success(), "write the ssh stand-in: {status}");
    let ssh = SystemSsh {
        program: program.to_str().unwrap().into(),
        connect_timeout_seconds: 10,
    };
    (directory, ssh)
}

/// A Host saved as `dev` at `db.example` port 2222, reached by `invocation`.
pub(super) fn host(invocation: SshInvocation) -> InventoryHost {
    InventoryHost {
        id: "owned-fixture".into(),
        name: "owned fixture".into(),
        host: "db.example".into(),
        port: 2222,
        user: "dev".into(),
        auth: "auto".into(),
        key_path: None,
        known_hosts_name: None,
        target: HostTarget::Remote(invocation),
    }
}

/// A key known_hosts holds for a server, as `ssh-ed25519` with `fingerprint`.
pub(super) fn trusted_key(blob: &str, fingerprint: &str) -> HostKey {
    HostKey {
        key_type: "ssh-ed25519".into(),
        blob: blob.into(),
        fingerprint: fingerprint.into(),
    }
}

/// A route with nothing to check again, and the one key known_hosts holds
/// for it.
pub(super) fn route() -> (KeyRoute, Vec<HostKey>) {
    let known_host = KnownHost {
        entry: "[db.example]:2222".into(),
        entry_without_port: None,
        user_files: Vec::new(),
        global_files: Vec::new(),
        revoked_keys: None,
        known_hosts_command: false,
        accepted_in_dure: None,
        connect: ConnectCommand::to_alias("db-via-bastion"),
    };
    let route = KeyRoute {
        known_host,
        checks: Vec::new(),
    };
    let key = trusted_key(
        "AAAAkey",
        "SHA256:NFcLH9/wH3EK7sALDPE/VAZ2QF7R6V+zAL2UWC6DAqQ",
    );
    (route, vec![key])
}
