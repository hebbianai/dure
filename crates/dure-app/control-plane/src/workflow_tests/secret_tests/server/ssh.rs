//! A real SSH login and gateway on a disposable loopback server. The test
//! backend owns its socket and holder. Only the agent's process tree is fake.
use super::*;
use dure_backend_client::{
    ProfileEndpoint, RuntimeConfig,
    local_stream::LocalListener,
    pinned_keys_of, server_once,
    test_support::{loopback_profile, remote_machine, sshd::Machine, write_owner_file},
};

/// The same executable as the test backend, so the production peer check
/// applies. Keep the test harness's own stdout out of the protocol.
#[tokio::test]
async fn work_gateway_child() {
    let Ok(socket) = std::env::var("DURE_TEST_ONCE_SOCKET_HEX") else {
        return;
    };
    let options = crate::GatewayOptions {
        server_once: std::env::var_os("DURE_TEST_APPS").is_none(),
        server_apps: std::env::var_os("DURE_TEST_APPS").is_some(),
        socket_path: crate::decode_gateway_socket_hex(&socket).unwrap(),
        expected_generation: std::env::var("DURE_TEST_ONCE_GENERATION").unwrap(),
    };
    crate::gateway::serve_once(options, tokio::io::stderr())
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_answer_over_ssh_is_read_on_the_proved_server_and_never_releases_twice() {
    let (root, mut state) = backend().await;
    let backend_root = crate::backend_runtime_root::ensure(root.path()).unwrap();
    state.canonical_descriptor_path = backend_root.durable().join("control-plane.json");
    crate::service_fixture::make_fixture_mutation_authority(&mut state);
    state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
    seed_native_owner(&state, LEAD, "lead-session", "lead-workspace").await;
    computer(&state);
    let state = Arc::new(state);
    let inspect = preview(&state).await;
    let socket = &state.descriptor.socket_path;
    let listener = LocalListener::bind(socket).unwrap();
    fs::set_permissions(socket, fs::Permissions::from_mode(0o600)).unwrap();
    let service = state.clone();
    let serve = tokio::spawn(async move {
        loop {
            let connection = listener.accept().await.unwrap();
            crate::handle_connection(service.clone(), connection)
                .await
                .unwrap();
        }
    });

    let computer = tempfile::tempdir_in("/tmp").unwrap();
    let lab = computer.path();
    fs::set_permissions(lab, fs::Permissions::from_mode(0o700)).unwrap();
    let program = lab.join("work");
    // The first frame is the gateway's proof. Only cut the receipt after
    // the server has had the whole input and produced its answer.
    let script = format!(
        r#"#!/bin/sh
test "$1" = server-once || exit 2
export DURE_TEST_ONCE_SOCKET_HEX="$3" DURE_TEST_ONCE_GENERATION="$5"
run() {{
  '{}' --exact workflow_tests::secret_tests::server::ssh::work_gateway_child --nocapture 2>&1 >>'{}/harness'
}}
if test -e '{}/lose'; then
  run | {{ IFS= read -r line && printf '%s\n' "$line"; cat >/dev/null; }}
else
  run
fi
"#,
        std::env::current_exe().unwrap().display(),
        lab.display(),
        lab.display()
    );
    write_owner_file(&program, script.as_bytes(), true);
    let first = remote_machine(lab, program.to_str().unwrap(), false);
    let second = Machine::start(lab, "second", "ForceCommand false\n");
    let profile = |port| {
        let mut selected = loopback_profile(
            lab,
            port,
            &[&first.host_key, &second.host_key],
            ProfileEndpoint::UnixSocket {
                path: socket.clone(),
            },
        );
        let expected = &mut selected.profile.expected;
        expected.backend_id.clone_from(&state.descriptor.backend_id);
        expected.generation.clone_from(&state.descriptor.generation);
        expected
            .capabilities
            .extend([SERVER_ONCE.into(), SERVER_KEPT.into()]);
        selected
    };
    let selected = profile(first.port);
    let moved = profile(second.port);
    let key = pinned_keys_of(&selected).unwrap().remove(0);
    let config = RuntimeConfig::default();
    let mut give = inspect.clone();
    give["action"] = json!({"give":{"submissionId":"one","value":MARKER,"latestStartMs":NOW_MS}});
    let refusal = server_once(&moved, &config, &key, &give, || panic!("changed key"))
        .await
        .unwrap_err();
    assert_eq!(refusal.details.unwrap()["serverKey"], "refused");
    assert!(!second.logins().contains("Accepted"));
    let send = |body| server_once(&selected, &config, &key, body, || true);
    assert_eq!(send(&inspect).await.unwrap()["ready"], true);
    fs::write(lab.join("lose"), []).unwrap();
    assert!(send(&give).await.is_err());
    fs::remove_file(lab.join("lose")).unwrap();
    let received = send(&inspect).await.unwrap();
    assert_eq!(received["held"]["state"], "held");
    assert_eq!(send(&give).await.unwrap(), received);
    assert!(secret(&state, Some(600), lead_run()).await.is_err());
    assert_eq!(
        secret(&state, Some(300), lead_run()).await.unwrap()["value"],
        MARKER
    );
    assert_eq!(send(&inspect).await.unwrap()["held"]["state"], "used");
    // A value given ahead on that same login is reusable until the
    // desktop revokes the entry, even if the first receipt was lost.
    let target = offers::direct(&state, LEAD).await;
    let envelope = |mut body: Value| {
        body["schemaVersion"] = json!(1);
        body["generation"] = json!(state.descriptor.generation);
        body
    };
    let preview = envelope(json!({"preview":target}));
    assert_eq!(send(&preview).await.unwrap()["project"], PROJECT);
    let post = envelope(ahead(&target, false));
    let mut older = selected.clone();
    older
        .profile
        .expected
        .capabilities
        .retain(|c| c != SERVER_KEPT);
    assert!(
        server_once(&older, &config, &key, &post, || panic!("older server"))
            .await
            .is_err()
    );
    fs::write(lab.join("lose"), []).unwrap();
    assert!(send(&post).await.is_err());
    fs::remove_file(lab.join("lose")).unwrap();
    let check =
        envelope(json!({"checkOffer":{"target":target,"submissionId":post["submissionId"]}}));
    let receipt = send(&check).await.unwrap();
    assert!(receipt["seq"].is_u64());
    // Full history would overflow one frame. The newest complete
    // commands and the actual use count remain readable over the gateway.
    let command = |index| format!("task-{index} {}", "\\".repeat(1400));
    for index in 1..=13 {
        assert!(timed_offers::release(&state, &command(index)).await);
    }
    let read = envelope(
        json!({"offer":{"conversation":target["conversation"], "seq":receipt["seq"], "until":true}}),
    );
    let reply = send(&read).await.unwrap();
    let history = &reply["offer"];
    let uses = history["uses"].as_array().unwrap();
    assert!(uses.len() < 13);
    assert_eq!(uses.last().unwrap()["command"], command(13));
    assert_eq!(uses.len() as u64 + history["earlier"].as_u64().unwrap(), 13);
    let end = envelope(json!({"endKept":ENTRY}));
    fs::write(lab.join("lose"), []).unwrap();
    assert!(send(&end).await.is_err());
    fs::remove_file(lab.join("lose")).unwrap();
    assert_eq!(send(&end).await.unwrap()["ended"], true);
    assert!(timed_offers::attempt(&state, "third").await.unwrap()["value"].is_null());
    assert!(
        secret(&state, Some(300), lead_run())
            .await
            .unwrap()
            .get("value")
            .is_none()
    );
    check_files(root.path(), ENTRY.as_bytes());
    check_files(lab, ENTRY.as_bytes());
    check_files(root.path(), MARKER.as_bytes());
    check_files(lab, MARKER.as_bytes());
    serve.abort();
}
