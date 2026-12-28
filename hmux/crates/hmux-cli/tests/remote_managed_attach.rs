#![cfg(unix)]

mod route_lab;

use std::process::Command;

fn fence() -> String {
    serde_json::json!({
        "workspace_id": "workspace-1",
        "session_id": "session-1",
        "runner_principal": "runner",
        "runner_instance": "runner-1",
        "channel_epoch": "7",
        "host_instance_id": "host-1",
        "terminal_epoch": "terminal-1",
    })
    .to_string()
}

#[test]
fn remote_managed_attach_does_not_initialize_local_discovery() {
    let root = tempfile::tempdir().unwrap();
    let missing_identity = root.path().join("missing-identity");
    let missing_known_hosts = root.path().join("missing-known-hosts");
    let output = Command::new(env!("CARGO_BIN_EXE_hmux"))
        .args([
            "remote-managed-attach",
            "session-1",
            "--workspace",
            "workspace-1",
            "--host",
            "remote.example.test",
            "--port",
            "2222",
            "--user",
            "dure",
            "--connect-timeout-ms",
            "1000",
            "--identity-file",
        ])
        .arg(&missing_identity)
        .arg("--known-hosts-file")
        .arg(&missing_known_hosts)
        .args(["--expected-fence-json", &fence()])
        .env("HMUX_DISCOVERY_ROOT", "")
        .env_remove("HMUX")
        .output()
        .expect("run remote managed attach");

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("hmux_remote_attach_reference_unavailable"),
        "{stderr}"
    );
    assert!(!stderr.contains("HMUX_DISCOVERY_ROOT"), "{stderr}");
}

#[test]
fn remote_attach_with_ssh_agent_can_log_in_with_just_a_default_key() {
    check_default_key(false);
    check_default_key(true);
}

fn check_default_key(linked: bool) {
    // Stop at login. No session or installed gateway is needed for this check.
    let route = route_lab::RouteLab::start_with("ForceCommand true\n");
    let key = route.lab.path("client_key");
    let default = route.home.join(".ssh/id_ed25519");
    if linked {
        std::os::unix::fs::symlink(key, default).unwrap();
    } else {
        std::fs::copy(key, default).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_hmux"))
        .args([
            "remote-managed-attach",
            "session-1",
            "--workspace",
            "workspace-1",
        ])
        .args(["--host", "127.0.0.1", "--port", &route.lab.port.to_string()])
        .args([
            "--user",
            &route_lab::sshd_lab::current_username(),
            "--ssh-agent",
        ])
        .args(["--connect-timeout-ms", "5000", "--known-hosts-file"])
        .arg(route.pins("127.0.0.1"))
        .args(["--expected-fence-json", &fence()])
        .env("HOME", &route.home)
        .env_remove("SSH_AUTH_SOCK")
        .env_remove("HMUX")
        .output()
        .unwrap();
    assert_eq!(
        route.logins(),
        1,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
