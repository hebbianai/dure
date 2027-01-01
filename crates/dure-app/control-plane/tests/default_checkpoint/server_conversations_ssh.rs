//! #2825 over real SSH: what an agent on a server said to the person is read
//! and answered from their computer, in the server's own personal workspace.
//! When the connection ends after an answer left and before the server's word
//! on it came back, the computer can't know whether it arrived. It finds it
//! there by its client ID, and the same answer sent again stands there once.
//! A file goes there the same way, in parts, and is read back through the
//! message that carries it.
//!
//! The server is a backend of this build behind a private `sshd` on loopback,
//! and this test is the computer, as in `host_hub_ssh`. Linux only.

use super::client_link_ssh::{
    StopOnFailure, add_profile, ask, backend_home, capabilities, kill_backend, seed_agent,
};
use super::host_hub_ssh::over_ssh;
use super::*;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

const PROFILE: &str = "build-box";
const AGENT: &str = "agent-builder";
const WORKSPACE: &str = "workspace-builder";

fn read(query: &Value) -> Value {
    json!({ "schemaVersion": 1, "query": query })
}

/// The messages in `conversation` after `seq` that carry `client_id`.
fn carrying(answered: &Value, client_id: &str) -> Vec<Value> {
    answered["answer"]["with"]["messages"]
        .as_array()
        .unwrap_or_else(|| panic!("no messages in {answered}"))
        .iter()
        .filter(|message| message["clientId"] == client_id)
        .cloned()
        .collect()
}

/// The agent runs in a terminal session there: only then is a notice its word.
fn bind_session(runtime: &tokio::runtime::Runtime, root: &Path) {
    let database = root.join("backend/application-state.sqlite3");
    runtime.block_on(async {
        let store = SqliteDomainStore::open(&database).await.unwrap();
        store
            .upsert_agent_checkpoint_binding_authority(
                &dure_app::AgentCheckpointBindingAuthorityV1 {
                    schema_version: dure_app::AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
                    binding: dure_app::SessionBindingRecordV1 {
                        agent_id: AgentIdV1::new(AGENT).unwrap(),
                        runtime_kind_id: dure_app::RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                        session_id: "session-builder".into(),
                        provider_conversation_id: None,
                        credential_reference_id: None,
                        binding_generation: 1,
                        bound_at_ms: 40,
                    },
                    runtime_workspace_id: WORKSPACE.into(),
                    runner_principal: "builder-runner".into(),
                    runner_instance: "builder-runner-1".into(),
                    channel_epoch: "1".into(),
                    host_instance_id: "builder-host-1".into(),
                    terminal_epoch: "builder-terminal-1".into(),
                    updated_at_ms: 40,
                },
            )
            .await
            .unwrap();
        store.close().await;
    });
}

/// Sent again from its beginning under the same client ID, as after a break,
/// a file is there once.
fn a_file_goes_there_and_back<E: std::fmt::Debug>(
    ask_over: impl Fn(&str, Value) -> Result<Value, E>,
    conversation: &Value,
) {
    const PART: usize = 128 * 1024;
    let bytes: Vec<u8> = (0..PART + 5).map(|at| (at % 251) as u8).collect();
    let upload = |step: Value| ask_over("team.personal_upload", step).unwrap();
    let send = || {
        let begun = upload(json!({
            "do": "begin", "conversation": conversation, "name": "plan.bin", "clientId": "file-1",
            "bytes": bytes.len(), "sha256": format!("{:x}", Sha256::digest(&bytes)),
        }));
        let id = &begun["upload"];
        for (at, part) in bytes.chunks(PART).enumerate() {
            let offset = at * PART;
            let data = STANDARD.encode(part);
            let taken =
                upload(json!({ "do": "part", "upload": id, "offset": offset, "data": data }));
            assert_eq!(taken["received"], offset + part.len(), "{taken}");
        }
        upload(json!({ "do": "end", "upload": id }))["reply"]["attachment"].clone()
    };
    let file = send();
    assert!(file.is_string(), "{file}");
    assert_eq!(send(), file);

    let post = json!({ "command": {
        "do": "post", "conversation": conversation, "body": "The plan.", "mentions": [],
        "clientId": "press-2", "attachments": [file],
    } });
    let posted = ask_over("team.personal_command", post).unwrap();
    let mut back = Vec::new();
    loop {
        let part = ask_over(
            "team.personal_file",
            json!({
                "conversation": conversation, "seq": posted["reply"]["seq"], "attachment": file,
                "offset": back.len(), "limit": PART,
            }),
        )
        .unwrap();
        assert_eq!(part["file"]["name"], "plan.bin", "{}", part["file"]);
        back.extend(STANDARD.decode(part["data"].as_str().unwrap()).unwrap());
        if part["more"] == false {
            break;
        }
    }
    assert_eq!(back, bytes);
}

#[test]
fn an_answer_whose_connection_ended_before_its_reply_is_found_there_and_stands_once() {
    let temporary = tempfile::Builder::new()
        .prefix("dure-server-talk-")
        .tempdir_in("/tmp")
        .unwrap();
    fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let lab = temporary.path().to_owned();
    let _stop_on_failure = StopOnFailure(vec![lab.join("server"), lab.join("computer")]);
    let home = |name: &str| {
        let (root, _) = backend_home(&lab, name, |root| {
            let hmux = root.join("hmux");
            write_fixture_executable(&hmux, b"#!/bin/sh\nexit 1\n");
            hmux
        });
        root
    };
    let (server, computer) = (home("server"), home("computer"));
    let runtime = tokio::runtime::Runtime::new().unwrap();
    seed_agent(&runtime, &server, AGENT, WORKSPACE);
    bind_session(&runtime, &server);
    // The gateway and its backend run from the same installation. The
    // cargo build and the installed copy have different file identities.
    let gateway = server.join("installed-cli/dure-control-plane");
    let machine =
        dure_backend_client::test_support::remote_machine(&lab, gateway.to_str().unwrap(), false);
    add_profile(
        &computer,
        &lab,
        &machine,
        &read_descriptor(&server),
        PROFILE,
        &capabilities(&["team.v1", dure_backend_client::SERVER_ONCE]),
    );
    let over = |operation: &str, body: Value, cut_once: Option<&dyn Fn() -> bool>| {
        over_ssh(
            &runtime,
            &computer,
            (PROFILE, "team.v1"),
            operation,
            body,
            cut_once,
        )
    };
    let ask_over = |operation: &str, body: Value| over(operation, body, None);

    // Before its agent says anything, the server has no workspace.
    let status = until(Duration::from_secs(30), "the server's workspace", || {
        ask_over("team.status", json!({})).ok()
    });
    let offered = status["personal"]["features"].as_array().unwrap();
    for feature in ["kept_notices.v1", "conversations.recent.v1", "files.v1"] {
        assert!(offered.contains(&json!(feature)), "{status}");
    }
    assert_eq!(status["personal"]["organizationId"], Value::Null);

    let notice = json!({
        "schemaVersion": 1, "text": "Ship it?", "sender": { "agentId": AGENT },
    });
    let told = ask(&server, "phone_hub.notify", &["phone_hub.v1"], notice).unwrap();
    assert!(told["kept"].is_object(), "{told}");
    let list = read(&json!({ "read": "recent", "kinds": ["dm"], "limit": 50 }));
    let listed = ask_over("team.personal_query", list).unwrap();
    let [row] = listed["answer"]["with"]["items"]
        .as_array()
        .unwrap()
        .as_slice()
    else {
        panic!("one conversation, not {listed}");
    };
    assert_eq!(row["with"][0]["agentId"], AGENT, "{row}");
    assert_eq!(row["newest"]["text"], "Ship it?");
    let conversation = &row["conversation"];
    let opened = ask_over("team.personal_open", json!({ "agentId": AGENT })).unwrap();
    assert_eq!(opened["conversation"], *conversation);

    let post = json!({ "command": {
        "do": "post", "conversation": conversation, "body": "Go ahead.", "mentions": [],
        "clientId": "press-1",
    } });
    let after = read(&json!({
        "read": "timeline", "conversation": conversation, "limit": 50,
        "range": { "after": row["newest"]["seq"] },
    }));
    let arrived = || {
        let there = ask(&server, "team.personal_query", &["team.v1"], after.clone()).unwrap();
        !carrying(&there, "press-1").is_empty()
    };
    assert!(!arrived());
    over("team.personal_command", post.clone(), Some(&arrived))
        .expect_err("its answer was never read");

    let found = ask_over("team.personal_query", after.clone()).unwrap();
    let [message] = carrying(&found, "press-1")
        .try_into()
        .unwrap_or_else(|found| panic!("once, not {found:?}"));
    assert_eq!(message["body"], "Go ahead.");
    let again = ask_over("team.personal_command", post).unwrap();
    assert_eq!(again["reply"]["seq"], message["seq"], "{again}");
    let found = ask_over("team.personal_query", after).unwrap();
    assert_eq!(carrying(&found, "press-1"), [message]);

    a_file_goes_there_and_back(ask_over, conversation);

    // The new gateway must prove this real backend before receiving a
    // marker. A plain post is never an open card, even over a proved SSH hop.
    runtime.block_on(async {
        use dure_backend_client::{RuntimeConfig, pinned_keys_of, selected_profile, server_once};
        let config = RuntimeConfig::default();
        let selected = selected_profile(&computer, &config, Some(PROFILE)).unwrap();
        let key = pinned_keys_of(&selected).unwrap().remove(0);
        let marker = dure_backend_client::request_id().unwrap();
        let request = json!({
            "schemaVersion":1, "generation": selected.profile.expected.generation,
            "card": {"conversation": conversation, "message": "m-1", "seq": 1, "agent":AGENT,
                "label":"Release key", "command":"./release", "name":"KEY", "folder":"/srv"},
            "action":{"give":{"submissionId":"one","latestStartMs":i64::MAX,"value":marker}}
        });
        let refusal = server_once(&selected, &config, &key, &request, || true)
            .await
            .unwrap_err();
        assert_eq!(refusal.code(), "team_refused");
        assert!(!format!("{refusal:?}").contains(&marker));

        let mut replaced = selected.clone();
        replaced.profile.expected.generation = "local-v1-11111111111111111111111111111111".into();
        let refusal = server_once(&replaced, &config, &key, &request, || {
            panic!("wrong generation invited input")
        })
        .await
        .unwrap_err();
        assert_eq!(refusal.code(), "backend_transport_generation_mismatch");

        // Another program owned by the very same account at the right
        // address. The gateway must refuse before the client can write.
        let socket = read_descriptor(&server).socket_path;
        let saved = socket.with_extension("saved");
        fs::rename(&socket, &saved).unwrap();
        let other = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
        let answer = server_once(&selected, &config, &key, &request, || {
            panic!("wrong program invited input")
        })
        .await;
        drop(other);
        fs::rename(&saved, &socket).unwrap();
        assert!(answer.is_err());
        for root in [&computer, &server] {
            no_marker(root, marker.as_bytes());
        }
    });

    for root in [&server, &computer] {
        kill_backend(root);
    }
}

fn no_marker(root: &Path, marker: &[u8]) {
    for entry in fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            no_marker(&entry.path(), marker);
        } else if kind.is_file() {
            let bytes = fs::read(entry.path()).unwrap();
            assert!(!bytes.windows(marker.len()).any(|part| part == marker));
        }
    }
}
