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
