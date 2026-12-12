//! An `ssh` stand-in for these tests: a shell script in a private directory.

use super::*;
use std::os::unix::fs::PermissionsExt as _;

pub(super) fn wrapper(script: &str) -> (tempfile::TempDir, SystemSsh) {
    let directory = tempfile::tempdir().unwrap();
    let program = directory.path().join("ssh-fixture");
    std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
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
