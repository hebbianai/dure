//! Removing a phone also ends the connections served by its account's key lines.
use super::*;

fn remove(home: &Path, line: &str) -> serde_json::Value {
    let mut command = Command::new(hmux())
        .env("HOME", home)
        .args(["pair", "remove-authorized-key"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let request = serde_json::json!({"version": 1, "entry": line});
    command
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    let output = command.wait_with_output().unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

fn removal(options: &str, request: Option<&str>) {
    let sessions = Sessions::start(&["open"]);
    let mut lab = SshdLab::start();
    let home = lab.path("home");
    let keys = home.join(".ssh/authorized_keys");
    std::fs::create_dir_all(keys.parent().unwrap()).unwrap();
    // sshd follows the account's file across its atomic replacement.
    std::fs::remove_file(lab.path("authorized_keys")).unwrap();
    std::os::unix::fs::symlink(&keys, lab.path("authorized_keys")).unwrap();
    let line = |options: &str, key: String| {
        format!(
            "command=\"env HOME={} {} {options}\",restrict {key}",
            home.display(),
            unfenced_gateway_command(&sessions)
        )
    };
    let phone = line(options, lab.public_key());
    let mut lines = vec![phone.clone()];
    let mut other = Vec::new();
    for (name, login) in [
        ("desktop", "--login person"),
        ("hub", "--login phone"),
        ("paired", ""),
    ] {
        keygen(&lab.path(name), name);
        let key = std::fs::read_to_string(lab.path(&format!("{name}.pub"))).unwrap();
        lines.push(line(login, key.trim().into()));
    }
    std::fs::write(&keys, lines.join("\n") + "\n").unwrap();
    let attach = |mut relay: SshRelay| {
        relay.send_frame(hello(sessions.fence(0), AttachMode::Observer));
        assert!(matches!(relay.next_frame(), FrameBody::HelloAck(_)));
        relay
    };
    let mut first = attach(lab.relay_asking(&lab.path("client_key"), request));
    for key in ["desktop", "hub"] {
        other.push(attach(lab.relay_with_key(&lab.path(key), "open")));
    }
    let mut paired = attach(lab.relay_with_key(&lab.path("paired"), "open"));
    let receipt = remove(&home, &phone);
    assert!(!std::fs::read_to_string(&keys).unwrap().contains(&phone));
    for relay in [&mut first, &mut paired] {
        let deadline = Instant::now() + Duration::from_secs(3);
        while relay.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "a key gateway is still attached");
            thread::sleep(Duration::from_millis(20));
        }
    }
    assert_eq!(receipt["connections"], "ended", "{receipt}");
    let _back = attach(lab.relay_with_key(&lab.path("paired"), "open"));
    assert!(lab.server.try_wait().unwrap().is_none());
    for mut login in other {
        assert!(login.child.try_wait().unwrap().is_none());
    }
}

#[test]
fn removal_ends_key_gateways_and_keeps_both_logins() {
    removal("", Some("mobile-gateway --login person"));
}

#[test]
fn removal_ends_a_key_gateway_when_the_phone_asks_for_a_shell() {
    removal("", None);
}

#[test]
fn removal_includes_keys_that_can_start_sessions() {
    removal("--allow-create", Some("open"));
}

#[test]
fn removal_reports_an_unreadable_count_after_taking_the_key_out() {
    let home = tempfile::tempdir().unwrap();
    let line = "command=\"hmux mobile-gateway\",restrict ssh-ed25519 AAAA";
    let keys = home.path().join(".ssh/authorized_keys");
    std::fs::create_dir_all(keys.parent().unwrap()).unwrap();
    std::fs::write(&keys, line).unwrap();
    std::fs::create_dir(home.path().join(".hmux")).unwrap();
    std::fs::write(home.path().join(".hmux/key-removal.json"), b"partial").unwrap();
    let receipt = remove(home.path(), line);
    assert!(std::fs::read(keys).unwrap().is_empty());
    assert_eq!(receipt["connections"], "unchecked", "{receipt}");
    let gateway = Command::new(hmux())
        .env("HOME", home.path())
        .args(["mobile-gateway", "--list"])
        .output()
        .unwrap();
    assert!(!gateway.status.success());
    assert!(String::from_utf8_lossy(&gateway.stderr).contains("removal count"));
}

/// Exercise the shared SSH transport the phone uses. A fresh request goes
/// over the same dialer, without clearing its connection pool.
#[test]
fn a_paired_phone_gets_one_reconnect_and_reopens_the_terminal() {
    use hmux_client::{LocalAttachRole, RetryDirective};
    use hmux_ssh_transport::{
        HostKeyPolicy, RemoteAttach, SshAuthentication, SshEndpoint, SshExecConfig, attach_over_ssh,
    };
    let sessions = Sessions::start(&["paired"]);
    let lab = SshdLab::start();
    let home = lab.path("home");
    std::fs::create_dir_all(&home).unwrap();
    lab.authorize_options(&format!(
        "command=\"env HOME={} {}\",restrict",
        home.display(),
        unfenced_gateway_command(&sessions)
    ));
    let fence = sessions.fence(0);
    let config = SshExecConfig::new(
        SshEndpoint {
            host: "127.0.0.1".into(),
            port: lab.port,
        },
        current_username(),
        SshAuthentication::PrivateKey {
            openssh_pem: std::fs::read_to_string(lab.path("client_key")).unwrap(),
            passphrase: None,
        },
        HostKeyPolicy::pinned([public_key_fingerprint(&lab.path("host_key.pub"))]),
    );
    let open = move || {
        attach_over_ssh(
            config.clone(),
            RemoteAttach {
                fence: fence.clone(),
                attach_secret: "relayed-placeholder".into(),
                role: LocalAttachRole::Observer,
                reconnect_cursor: None,
            },
        )
        .unwrap()
    };
    let mut terminal = open();
    let (sent, back) = mpsc::channel();
    thread::spawn(move || {
        let lost = loop {
            if let Err(error) = terminal.read_record() {
                break error;
            }
        };
        assert_eq!(
            lost.retry_directive(),
            RetryDirective::Reconnect,
            "{lost:?}"
        );
        let reconnected = open();
        sent.send(reconnected.hello_ack().actual_fence.clone())
            .unwrap();
    });
    let receipt = remove(
        &home,
        "command=\"hmux mobile-gateway\",restrict ssh-ed25519 other",
    );
    assert_eq!(receipt["connections"], "ended");
    assert_eq!(
        back.recv_timeout(Duration::from_secs(5)).unwrap(),
        sessions.fence(0)
    );
}

#[test]
fn a_gateway_run_by_hand_ends_only_itself_and_reports_an_unchecked_connection() {
    let home = tempfile::tempdir().unwrap();
    let mut gateway = Command::new(hmux())
        .env("HOME", home.path())
        .arg("mobile-gateway")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let lock = home.path().join(".hmux/gateways-0");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(file) = std::fs::File::open(&lock) {
            if fs2::FileExt::try_lock_exclusive(&file).is_err() {
                break;
            }
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    let receipt = remove(
        home.path(),
        "command=\"hmux mobile-gateway\",restrict ssh-ed25519 phone",
    );
    assert_eq!(receipt["connections"], "unchecked", "{receipt}");
    assert!(!gateway.wait().unwrap().success());
}
