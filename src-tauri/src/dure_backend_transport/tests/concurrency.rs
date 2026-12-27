use super::*;
use tokio::sync::{oneshot, Notify};
use tokio::task::JoinSet;

/// `profile` reaching its backend over SSH through the host's gateway, where
/// `ssh_command` stands in for ssh.
fn through_gateway(root: &Path, profile: &mut Value, ssh_command: PathBuf) -> RuntimeConfig {
    let socket = profile["transport"]["endpoint"]["path"].clone();
    profile["transport"] = json!({
        "kind": "ssh", "host": "build.example.test", "port": 22,
        "user": "dure_runner",
        "endpoint": { "kind": "unix_socket", "path": socket }
    });
    profile["auth"] = json!({ "kind": "ssh_agent" });
    profile["trust"] = json!({
        "kind": "known_hosts", "reference": "known-hosts-profile:local"
    });
    profile["expected"]["capabilities"]
        .as_array_mut()
        .unwrap()
        .push(json!(SSH_GATEWAY_CAPABILITY));
    let known_hosts = root.join("known-hosts");
    write_owner_file(&known_hosts, b"disposable fixture\n", false);
    RuntimeConfig {
        ssh_command,
        route_command: None,
        profile_selector_override: Some("local".into()),
        ssh_reference_profile_override: Some("local".into()),
        known_hosts_override: Some(known_hosts),
        identity_override: None,
    }
}

/// Ends a test that hangs. The first request is held until the test releases
/// it, so the order is certain however long a busy machine takes.
const HANG_LIMIT: Duration = Duration::from_secs(30);

async fn independent_request_progress(operation: &'static str, ssh: bool) {
    let temporary = tempfile::Builder::new()
        .prefix("dure-independent-request-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let socket = root.join("backend.sock");
    let mut profile = local_profile(&socket);
    // Longer than the three waits below, so that they end a hang first.
    profile["deadlineMs"] = json!(120_000);
    profile["expected"]["capabilities"]
        .as_array_mut()
        .unwrap()
        .push(json!("browser.resource.v1"));
    let config = if ssh {
        let bridge = root.join("ssh-fixture");
        write_owner_file(
            &bridge,
            format!(
                r#"#!/usr/bin/env python3
import socket, sys
with socket.socket(socket.AF_UNIX) as peer:
    peer.connect({socket:?})
    with peer.makefile('rb') as responses:
        for request in sys.stdin.buffer:
            peer.sendall(request)
            response = responses.readline()
            if not response:
                break
            sys.stdout.buffer.write(response)
            sys.stdout.buffer.flush()
"#,
                socket = socket.to_str().unwrap(),
            )
            .as_bytes(),
            true,
        );
        through_gateway(root, &mut profile, bridge)
    } else {
        RuntimeConfig::default()
    };
    write_catalog(root, profile);
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let release = Arc::new(Notify::new());
    let (entered, mut observed) = tokio::sync::mpsc::unbounded_channel();
    let (closed, mut closed_connections) = tokio::sync::mpsc::unbounded_channel();
    let (stop, mut stopped) = oneshot::channel();
    let held = Arc::clone(&release);
    let server = tokio::spawn(async move {
        let mut connections = JoinSet::new();
        loop {
            let stream = tokio::select! {
                _ = &mut stopped => break,
                accepted = listener.accept() => accepted.unwrap().0,
            };
            let held = Arc::clone(&held);
            let entered = entered.clone();
            let closed = closed.clone();
            connections.spawn(async move {
                let mut stream = BufReader::new(stream);
                let mut was_held = false;
                loop {
                    let mut line = String::new();
                    if stream.read_line(&mut line).await.unwrap() == 0 {
                        break;
                    }
                    let request: Value = serde_json::from_str(&line).unwrap();
                    assert_eq!(request["connection"]["mode"], "persistent_v1");
                    if request["body"]["held"] == true {
                        was_held = true;
                        entered.send(()).unwrap();
                        held.notified().await;
                    }
                    let mut response: Value = serde_json::from_slice(&response_for(
                        &request,
                        "dure-local",
                        "local-v1-11111111111111111111111111111111",
                    ))
                    .unwrap();
                    response["backend"]["capabilities"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!("browser.resource.v1"));
                    if ssh {
                        response["backend"]["capabilities"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!(SSH_GATEWAY_CAPABILITY));
                    }
                    response["result"]["held"] = request["body"]["held"].clone();
                    stream
                        .get_mut()
                        .write_all(format!("{response}\n").as_bytes())
                        .await
                        .unwrap();
                }
                closed.send(was_held).unwrap();
            });
        }
        while let Some(result) = connections.join_next().await {
            result.unwrap();
        }
    });
    let state = Arc::new(DureBackendTransportState {
        config,
        ..DureBackendTransportState::default()
    });
    let slow_state = Arc::clone(&state);
    let slow_root = root.to_path_buf();
    let slow = tokio::spawn(async move {
        slow_state
            .request(
                &slow_root,
                &selected_route("local"),
                operation,
                json!({ "held": true }),
                None,
            )
            .await
    });
    let admitted = tokio::time::timeout(HANG_LIMIT, observed.recv()).await;
    let independent = tokio::time::timeout(
        HANG_LIMIT,
        state.request(
            root,
            &selected_route("local"),
            operation,
            json!({ "held": false }),
            None,
        ),
    )
    .await;
    let concurrent_ssh_closed = if ssh {
        tokio::time::timeout(HANG_LIMIT, closed_connections.recv())
            .await
            .ok()
            .flatten()
    } else {
        None
    };
    release.notify_one();
    let slow_result = slow.await.unwrap();
    state.close().await;
    stop.send(()).unwrap();
    server.await.unwrap();

    assert_eq!(admitted.unwrap(), Some(()));
    assert_eq!(slow_result.unwrap().result["held"], true);
    assert_eq!(
        independent
            .expect("an independent request must finish before the held response is released")
            .unwrap()
            .result["held"],
        false
    );
    if ssh {
        assert_eq!(
            concurrent_ssh_closed,
            Some(false),
            "the concurrent SSH exchange must close before the cached request completes"
        );
    }
}

#[tokio::test]
async fn browser_control_can_progress_while_a_browser_observation_waits() {
    independent_request_progress("browser.resource", false).await;
}

#[tokio::test]
async fn client_view_read_can_progress_while_another_view_waits() {
    independent_request_progress("client_view.authority.read", false).await;
}

#[tokio::test]
async fn concurrent_ssh_exchange_closes_without_interrupting_the_cached_request() {
    independent_request_progress("client_view.authority.read", true).await;
}

#[tokio::test]
async fn a_replaced_backend_is_asked_once_per_request() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-replaced-backend-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut profile = local_profile(&root.join("backend.sock"));
    // The host's gateway refuses the generation the profile pins.
    let calls = root.join("ssh-calls");
    let gateway = root.join("ssh-replaced");
    write_owner_file(
        &gateway,
        format!(
            "#!/bin/sh\necho call >> {calls:?}\nexit {}\n",
            include!("../../../../cli/lib/backend-gateway-replaced-status.json")
        )
        .as_bytes(),
        true,
    );
    let config = through_gateway(root, &mut profile, gateway);
    write_catalog(root, profile);
    let state = DureBackendTransportState {
        config,
        ..DureBackendTransportState::default()
    };

    let error = state
        .request(
            root,
            &selected_route("local"),
            "client_view.authority.read",
            json!({ "schemaVersion": 1 }),
            None,
        )
        .await
        .unwrap_err();
    state.close().await;

    assert_eq!(error.code, BACKEND_REPLACED_CODE);
    assert_eq!(std::fs::read_to_string(&calls).unwrap(), "call\n");
}

#[tokio::test]
async fn a_request_nobody_wants_any_more_is_not_handed_to_the_backend() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-unwanted-request-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut profile = local_profile(&root.join("backend.sock"));
    // It keeps what it is handed.
    let calls = root.join("handed");
    let gateway = root.join("gateway");
    write_owner_file(
        &gateway,
        format!("#!/bin/sh\nread line || exit 0\necho \"$line\" >> {calls:?}\n").as_bytes(),
        true,
    );
    let config = through_gateway(root, &mut profile, gateway);
    write_catalog(root, profile);
    let state = DureBackendTransportState {
        config,
        ..DureBackendTransportState::default()
    };

    let error = state
        .request_while(
            root,
            &selected_route("local"),
            "client_view.authority.read",
            json!({ "schemaVersion": 1 }),
            None,
            Some(&|| false),
        )
        .await
        .unwrap_err();
    state.close().await;

    assert_eq!(error.code, "backend_transport_not_wanted");
    assert!(!calls.exists(), "the backend got it");
}

/// A connection over SSH takes what it is handed before it has signed in. A request
/// that is given up then goes with the connection, and reaches no backend.
#[tokio::test]
async fn a_request_given_up_while_its_connection_signs_in_goes_with_it() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-unwanted-request-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut profile = local_profile(&root.join("backend.sock"));
    // It keeps what it is handed.
    let calls = root.join("handed");
    let gateway = root.join("gateway");
    write_owner_file(
        &gateway,
        format!("#!/bin/sh\nsleep 3\nread line || exit 0\necho \"$line\" >> {calls:?}\n")
            .as_bytes(),
        true,
    );
    let config = through_gateway(root, &mut profile, gateway);
    write_catalog(root, profile);
    let state = DureBackendTransportState {
        config,
        ..DureBackendTransportState::default()
    };

    let began = std::time::Instant::now();
    let error = state
        .request_while(
            root,
            &selected_route("local"),
            "client_view.authority.read",
            json!({ "schemaVersion": 1 }),
            None,
            Some(&move || began.elapsed() < Duration::from_millis(300)),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "backend_transport_not_wanted");
    // It would have signed in by then.
    tokio::time::sleep(Duration::from_millis(3_200)).await;

    // One that was given up before it was handed over leaves no connection behind that
    // only looks as if it had signed in.
    let error = state
        .request_while(
            root,
            &selected_route("local"),
            "client_view.authority.read",
            json!({ "schemaVersion": 1 }),
            None,
            Some(&|| false),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "backend_transport_not_wanted");
    let connection = state
        .connection_cell("local", Line::Requests)
        .unwrap();
    assert!(connection.lock().await.is_none());
    state.close().await;
    assert!(!calls.exists(), "the backend got it");
}

/// A watch waits at the backend for something to happen. The other requests meanwhile
/// share one connection, as without it: none signs in beside it.
#[tokio::test]
async fn a_held_watch_leaves_the_other_requests_their_connection() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-held-watch-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut profile = local_profile(&root.join("backend.sock"));
    profile["deadlineMs"] = json!(20_000);
    profile["expected"]["capabilities"]
        .as_array_mut()
        .unwrap()
        .push(json!("team.v1"));
    let [signed_in, held, release] = ["signed-in", "held", "release"].map(|name| root.join(name));
    let gateway = root.join("gateway");
    write_owner_file(
        &gateway,
        format!(
            r#"#!/bin/sh
echo call >> {signed_in:?}
while IFS= read -r line; do
  case "$line" in
    *team.personal_watch*) : > {held:?}; while [ ! -e {release:?} ]; do sleep 0.05; done ;;
  esac
  request_id=$(printf '%s\n' "$line" | sed -E 's/.*"requestId":"([^"]+)".*/\1/')
  printf '{{"schemaVersion":1,"apiVersion":"dure.backend-transport/v1","kind":"dure.backend.response","requestId":"%s","backend":{{"id":"dure-local","generation":"local-v1-11111111111111111111111111111111","protocol":{{"major":1,"minor":0}},"capabilities":["backend.connection.persistent","{SSH_GATEWAY_CAPABILITY}","client_view.authority.read","agent_conversation.read.v7","agent_runtime.transition","dispatch.stop.status","team.v1"],"observedAtMs":%s}},"result":{{"schemaVersion":1}}}}\n' "$request_id" "$(($(date +%s) * 1000))"
done
"#
        )
        .as_bytes(),
        true,
    );
    let config = through_gateway(root, &mut profile, gateway);
    write_catalog(root, profile);
    let state = DureBackendTransportState {
        config,
        ..DureBackendTransportState::default()
    };
    let route = selected_route("local");
    let ask = |operation: &'static str| {
        state.request(root, &route, operation, json!({ "schemaVersion": 1 }), None)
    };

    let others = async {
        while !held.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        for _ in 0..3 {
            ask("client_view.authority.read").await.unwrap();
        }
        std::fs::write(&release, b"").unwrap();
    };
    let (watched, ()) = tokio::join!(ask("team.personal_watch"), others);
    watched.unwrap();
    ask("team.personal_watch").await.unwrap();

    let calls = std::fs::read_to_string(&signed_in).unwrap();
    assert_eq!(calls.lines().count(), 2, "one for the watch, one for the rest");
    // Both go with the key they rest on.
    state
        .end_links_of_withdrawn_profiles(&["local".into()])
        .await;
    assert!(state.connections.lock().unwrap().is_empty());
}

/// An older server's gateway says nothing when its backend stops, so what waits on
/// it would wait out its deadline, and the gateway with it.
#[tokio::test]
async fn a_removed_backend_ends_a_waiting_request_and_its_connection() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-removed-backend-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = temporary.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut profile = local_profile(&root.join("backend.sock"));
    // Longer than the hang limit, so that a request nothing ends fails the test.
    profile["deadlineMs"] = json!(120_000);
    profile["expected"]["capabilities"]
        .as_array_mut()
        .unwrap()
        .push(json!("team.v1"));
    let [started, ended] = ["started", "ended"].map(|name| root.join(name));
    let gateway = root.join("gateway");
    write_owner_file(
        &gateway,
        format!(
            "#!/bin/sh\necho call >> {started:?}\nwhile IFS= read -r line; do :; done\n: > {ended:?}\n"
        )
        .as_bytes(),
        true,
    );
    let config = through_gateway(root, &mut profile, gateway);
    // The same server, registered as a second Host.
    let mut second = profile.clone();
    second["id"] = json!("second");
    second["default"] = json!(false);
    let mut elsewhere = second.clone();
    elsewhere["id"] = json!("elsewhere");
    elsewhere["transport"]["host"] = json!("other.example.test");
    write_catalog_profiles(root, vec![profile, second, elsewhere]);
    let state = DureBackendTransportState {
        config,
        ..DureBackendTransportState::default()
    };
    let route = selected_route("local");
    let removal = async {
        while !started.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // Another backend's removal is none of this one's.
        state.end_links_of_removed_backend(root, "elsewhere").await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!ended.exists());
        assert!(!state.connections.lock().unwrap().is_empty());
        // Its removal, begun from the row of the second Host.
        state.end_links_of_removed_backend(root, "second").await;
    };
    let watch = state.request(
        root,
        &route,
        "team.personal_watch",
        json!({ "schemaVersion": 1 }),
        None,
    );
    let (watched, ()) = tokio::time::timeout(HANG_LIMIT, async { tokio::join!(watch, removal) })
        .await
        .expect("the request ends with its backend");

    assert_eq!(watched.unwrap_err().code, "backend_transport_unavailable");
    assert!(state.connections.lock().unwrap().is_empty());
    let calls = std::fs::read_to_string(&started).unwrap();
    assert_eq!(calls.lines().count(), 1, "it doesn't connect again");
}
