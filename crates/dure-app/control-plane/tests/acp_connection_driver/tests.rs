#[cfg(unix)]
use std::fs::Permissions;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::path::Path;

use serde_json::{Value, json};
#[cfg(unix)]
use tokio::task::JoinHandle;
#[cfg(unix)]
use tokio::time::{Duration, Instant, sleep, timeout};

use super::relay::{AcpRelay, Allowed};
use super::{OPEN_REQUESTS_METHOD, PROMPT_STATUS_METHOD, STEER_METHOD};
#[cfg(unix)]
use crate::json_rpc_socket_client::{JsonRpcSocketClient, JsonRpcSocketIncoming};
use crate::stdio_connection_driver::{Error, Output, Relay};

fn connected() -> AcpRelay {
    let mut relay = AcpRelay::default();
    relay.connect();
    relay
}

fn prompt(id: u64, client_message_id: &str, text: &str) -> Value {
    json!({"id": id, "method": "session/prompt", "params": {
        "sessionId": "s", "prompt": [{"type": "text", "text": text}], "clientMessageId": client_message_id,
    }})
}

fn outputs(outputs: Result<Vec<Output>, Error>) -> Vec<Output> {
    outputs.expect("the ACP relay never ends the driver")
}

fn agent(sent: Result<Vec<Output>, Error>) -> Value {
    match outputs(sent).as_slice() {
        [Output::Agent(message)] => message.clone(),
        other => panic!("expected one message for the agent, got {other:?}"),
    }
}

fn client(sent: Result<Vec<Output>, Error>) -> Value {
    match outputs(sent).as_slice() {
        [Output::Client(message)] => message.clone(),
        other => panic!("expected one message for the client, got {other:?}"),
    }
}

fn none(sent: Result<Vec<Output>, Error>) {
    assert_eq!(outputs(sent), Vec::new());
}

fn refused(sent: Result<Vec<Output>, Error>) -> String {
    client(sent)["error"]["message"]
        .as_str()
        .expect("a refusal")
        .to_owned()
}

fn status(relay: &mut AcpRelay, client_message_id: &str) -> Value {
    client(relay.on_client(json!({
        "id": 99, "method": PROMPT_STATUS_METHOD, "params": {"clientMessageId": client_message_id},
    })))["result"]
        .clone()
}

fn open(relay: &mut AcpRelay) -> Value {
    client(relay.on_client(
        json!({"id": 98, "method": OPEN_REQUESTS_METHOD, "params": {}}),
    ))["result"]["requests"]
        .clone()
}

#[test]
fn a_prompt_reaches_the_agent_once_without_its_client_message_id() {
    let mut relay = connected();
    let sent = agent(relay.on_client(prompt(1, "m1", "hello")));
    assert_eq!(sent["method"], "session/prompt");
    assert_eq!(sent["id"], "dure-1");
    assert_eq!(sent["jsonrpc"], "2.0");
    assert_eq!(
        sent["params"],
        json!({"sessionId": "s", "prompt": [{"type": "text", "text": "hello"}]})
    );
    assert_eq!(status(&mut relay, "m1"), json!({"status": "pending"}));
    // The same connection's first request keeps the answer.
    assert_eq!(
        refused(relay.on_client(prompt(2, "m1", "hello"))),
        "ACP prompt acceptance is still pending"
    );
    assert_eq!(
        refused(relay.on_client(prompt(3, "m2", "another"))),
        "ACP prompt admission unavailable"
    );

    assert_eq!(
        client(relay.on_agent(
            json!({"jsonrpc": "2.0", "id": "dure-1", "result": {"stopReason": "end_turn"}})
        )),
        json!({"jsonrpc": "2.0", "id": 1, "result": {"stopReason": "end_turn"}})
    );
    // A retry reads the receipt; the agent sees nothing.
    assert_eq!(
        client(relay.on_client(prompt(4, "m1", "hello"))),
        json!({"jsonrpc": "2.0", "id": 4, "result": {"stopReason": "end_turn"}})
    );
    assert_eq!(
        refused(relay.on_client(prompt(5, "m1", "changed"))),
        "ACP prompt identity conflict"
    );
    assert_eq!(
        refused(
            relay.on_client(
                json!({"id": 6, "method": "session/prompt", "params": {"sessionId": "s"}})
            )
        ),
        "ACP prompt needs a client message ID"
    );
    // The next prompt runs once this one has ended.
    assert_eq!(
        agent(relay.on_client(prompt(7, "m2", "another")))["id"],
        "dure-2"
    );
}

#[test]
fn a_retry_after_a_reconnect_gets_the_running_prompts_answer_when_its_turn_ends() {
    let mut relay = connected();
    agent(relay.on_client(prompt(1, "m1", "hello")));
    relay.connect();
    // The retry waits with the new connection, and the agent sees it once.
    none(relay.on_client(prompt(2, "m1", "hello")));
    assert_eq!(
        client(relay.on_agent(
            json!({"jsonrpc": "2.0", "id": "dure-1", "result": {"stopReason": "end_turn"}})
        )),
        json!({"jsonrpc": "2.0", "id": 2, "result": {"stopReason": "end_turn"}})
    );
}

#[test]
fn a_prompt_that_ends_while_another_connection_is_open_keeps_its_answer() {
    let mut relay = connected();
    agent(relay.on_client(prompt(1, "m1", "hello")));
    relay.connect();
    none(relay.on_agent(
        json!({"jsonrpc": "2.0", "id": "dure-1", "error": {"code": -32603, "message": "quota"}}),
    ));
    assert_eq!(
        status(&mut relay, "m1"),
        json!({"status": "answered", "answer": {"error": {"code": -32603, "message": "quota"}}})
    );
    assert_eq!(status(&mut relay, "never"), json!({"status": "missing"}));
}

#[test]
fn an_answer_with_neither_result_nor_error_ends_the_prompt_as_failed() {
    let mut relay = connected();
    agent(relay.on_client(prompt(1, "m1", "hello")));
    let failed = client(relay.on_agent(json!({"jsonrpc": "2.0", "id": "dure-1"})));
    assert_eq!(failed["id"], 1);
    assert_eq!(failed["error"]["code"], -32603);
    assert_eq!(status(&mut relay, "m1")["status"], "answered");
}

#[test]
fn an_answer_goes_only_to_the_connection_that_asked() {
    let mut relay = connected();
    agent(
        relay.on_client(json!({"id": 1, "method": "session/load", "params": {"sessionId": "s"}})),
    );
    relay.connect();
    none(relay.on_agent(json!({"jsonrpc": "2.0", "id": "dure-1", "result": {}})));
    // An answer to nothing the driver asked is dropped.
    none(relay.on_agent(json!({"jsonrpc": "2.0", "id": "dure-9", "result": {}})));
}

#[test]
fn the_agent_is_initialized_once_and_every_later_connection_reads_its_answer() {
    let mut relay = connected();
    let params = json!({"protocolVersion": 1, "clientCapabilities": {}});
    let sent = agent(relay.on_client(json!({"id": 1, "method": "initialize", "params": params})));
    assert_eq!(
        refused(relay.on_client(json!({"id": 9, "method": "initialize", "params": params}))),
        "ACP initialize is still pending"
    );
    relay.connect();
    // A second connection takes over the answer the agent owes.
    none(relay.on_client(json!({"id": 2, "method": "initialize", "params": params})));
    assert_eq!(
        client(relay.on_agent(
            json!({"jsonrpc": "2.0", "id": sent["id"], "result": {"protocolVersion": 1}})
        )),
        json!({"jsonrpc": "2.0", "id": 2, "result": {"protocolVersion": 1}})
    );
    relay.connect();
    // A newer client that declares more still reaches this agent.
    assert_eq!(
        client(
            relay.on_client(json!({"id": 3, "method": "initialize", "params": {
                "protocolVersion": 1, "clientCapabilities": {"elicitation": {"form": {}}},
            }}))
        ),
        json!({"jsonrpc": "2.0", "id": 3, "result": {"protocolVersion": 1}})
    );
}

#[test]
fn a_failed_initialize_is_not_kept() {
    let mut relay = connected();
    let first = agent(relay.on_client(json!({"id": 1, "method": "initialize", "params": {}})));
    client(relay.on_agent(
        json!({"jsonrpc": "2.0", "id": first["id"], "error": {"code": -32603, "message": "starting"}}),
    ));
    assert_eq!(
        agent(relay.on_client(json!({"id": 2, "method": "initialize", "params": {}})))["method"],
        "initialize"
    );
}

#[test]
fn an_agent_request_stays_open_until_a_client_answers_it() {
    let mut relay = connected();
    let request = json!({"jsonrpc": "2.0", "id": 7, "method": "session/request_permission",
        "params": {"sessionId": "s", "options": [{"optionId": "once", "kind": "allow_once"}]}});
    assert_eq!(client(relay.on_agent(request.clone())), request);
    let later = json!({"jsonrpc": "2.0", "id": "q", "method": "elicitation/create", "params": {}});
    client(relay.on_agent(later.clone()));
    relay.connect();
    assert_eq!(open(&mut relay), json!([request, later]));

    let answer =
        json!({"id": 7, "result": {"outcome": {"outcome": "selected", "optionId": "once"}}});
    assert_eq!(
        agent(relay.on_client(answer.clone())),
        json!({"jsonrpc": "2.0", "id": 7, "result": {"outcome": {"outcome": "selected", "optionId": "once"}}})
    );
    // A second answer is late: the agent has its answer.
    none(relay.on_client(answer));
    // The agent withdrew the other one.
    let cancel =
        json!({"jsonrpc": "2.0", "method": "$/cancel_request", "params": {"requestId": "q"}});
    assert_eq!(client(relay.on_agent(cancel.clone())), cancel);
    assert_eq!(open(&mut relay), json!([]));
}

#[test]
fn what_the_agent_asked_during_a_turn_ends_with_the_turn() {
    let mut relay = connected();
    agent(relay.on_client(prompt(1, "m1", "hello")));
    client(relay.on_agent(
        json!({"jsonrpc": "2.0", "id": 7, "method": "session/request_permission", "params": {}}),
    ));
    // The agent gave the request up without withdrawing it.
    client(relay.on_agent(
        json!({"jsonrpc": "2.0", "id": "dure-1", "result": {"stopReason": "cancelled"}}),
    ));
    assert_eq!(open(&mut relay), json!([]));
    none(relay.on_client(json!({"id": 7, "result": {}})));
}

#[test]
fn an_agent_that_asks_again_with_the_same_id_is_answered_once() {
    let mut relay = connected();
    let request =
        json!({"jsonrpc": "2.0", "id": 7, "method": "session/request_permission", "params": {}});
    client(relay.on_agent(request.clone()));
    client(relay.on_agent(request.clone()));
    // A string ID that reads the same is another request.
    let other =
        json!({"jsonrpc": "2.0", "id": "7", "method": "session/request_permission", "params": {}});
    client(relay.on_agent(other.clone()));
    assert_eq!(open(&mut relay), json!([request, other]));
    agent(relay.on_client(json!({"id": 7, "result": {}})));
    none(relay.on_client(json!({"id": 7, "result": {}})));
    assert_eq!(open(&mut relay), json!([other]));
    // A numeric withdrawal names only a numeric request.
    client(relay.on_agent(
        json!({"jsonrpc": "2.0", "method": "$/cancel_request", "params": {"requestId": 7}}),
    ));
    assert_eq!(open(&mut relay), json!([other]));
}

/// The driver answers what the permission mode allows with the agent's own
/// one-time option, with or without a client, and leaves the rest open.
#[test]
fn approvals_the_mode_gave_are_answered_without_the_person() {
    let ask = |id: u64, kind: &str| {
        json!({"jsonrpc": "2.0", "id": id, "method": "session/request_permission", "params": {
            "sessionId": "s", "toolCall": {"kind": kind}, "options": [
                {"optionId": "always", "kind": "allow_always"},
                {"optionId": "once", "kind": "allow_once"},
                {"optionId": "reject", "kind": "reject_once"},
            ],
        }})
    };
    for (allowed, answered) in [
        (Allowed::Nothing, [false, false]),
        (Allowed::Edits, [true, false]),
        (Allowed::Everything, [true, true]),
    ] {
        let mut relay = AcpRelay::allowing(allowed);
        let mut left = Vec::new();
        for (id, (kind, answered)) in (1..).zip(["edit", "execute"].into_iter().zip(answered)) {
            let sent = relay.on_agent(ask(id, kind));
            if answered {
                let outcome = json!({"outcome": "selected", "optionId": "once"});
                assert_eq!(
                    agent(sent)["result"]["outcome"],
                    outcome,
                    "{allowed:?} {kind}"
                );
            } else {
                left.push(client(sent));
            }
        }
        assert_eq!(open(&mut relay), json!(left), "{allowed:?}");
        // Another request is never the mode's to answer.
        let question =
            json!({"jsonrpc": "2.0", "id": 9, "method": "elicitation/create", "params": {}});
        client(relay.on_agent(question));
    }
}

/// OpenCode's replay leaves out the message it is writing (measured on
/// 1.19.6), so the driver adds what was written while no client was connected.
#[test]
fn a_load_ends_with_the_message_opencode_is_writing() {
    let chunk = |kind: &str, id: &str, text: &str| {
        json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s", "update": {
            "sessionUpdate": kind, "messageId": id, "content": {"type": "text", "text": text},
        }}})
    };
    let reply = |id: &str, text: &str| chunk("agent_message_chunk", id, text);
    let done = |id: u64| json!({"jsonrpc": "2.0", "id": format!("dure-{id}"), "result": {}});
    const PART: &str = "A part that is finished. ";
    let finished = format!("{PART}Another that ended.");
    for (during, ended) in [
        // Nothing new, and new text.
        (vec![], vec![("m2", format!("{PART}Another"))]),
        (
            vec![("m2", " one")],
            vec![("m2", format!("{PART}Another one"))],
        ),
        // The replay tells the part that is finished, before or after new text.
        (vec![("m2", PART)], vec![("m2", format!("{PART}Another"))]),
        (
            vec![("m2", " one"), ("m2", PART)],
            vec![("m2", format!("{PART}Another one"))],
        ),
        // The message ends during the load, and the next one starts.
        (
            vec![("m2", " that ended."), ("m2", &finished), ("m3", "Next")],
            vec![("m2", finished.clone()), ("m3", "Next".into())],
        ),
        (
            vec![("m2", PART), ("m2", "Another that ended.")],
            vec![("m2", finished.clone())],
        ),
    ] {
        let mut relay = connected();
        agent(relay.on_client(json!({"id": 1, "method": "initialize", "params": {}})));
        client(relay.on_agent(json!({"jsonrpc": "2.0", "id": "dure-1", "result": {"agentInfo": {"name": "OpenCode"}}})));
        agent(relay.on_client(prompt(2, "p1", "Go")));
        client(relay.on_agent(chunk("agent_thought_chunk", "m2", "Hmm")));
        client(relay.on_agent(reply("m2", PART)));
        // The client goes here.
        client(relay.on_agent(reply("m2", "Another")));
        relay.connect();
        let load =
            |id: u64| json!({"id": id, "method": "session/load", "params": {"sessionId": "s"}});
        agent(relay.on_client(load(3)));
        client(relay.on_agent(reply("m1", "An earlier turn")));
        client(relay.on_agent(chunk("agent_thought_chunk", "m2", "Hmm")));
        for (id, text) in &during {
            none(relay.on_agent(reply(id, text)));
        }
        let mut expected: Vec<_> = ended
            .iter()
            .map(|(id, text)| Output::Client(reply(id, text)))
            .collect();
        expected.push(Output::Client(
            json!({"jsonrpc": "2.0", "id": 3, "result": {}}),
        ));
        assert_eq!(outputs(relay.on_agent(done(3))), expected, "{during:?}");

        // What it writes then goes on as before, also for the next client.
        let (id, text) = ended.last().unwrap();
        client(relay.on_agent(reply(id, " more")));
        relay.connect();
        agent(relay.on_client(load(4)));
        let sent = outputs(relay.on_agent(done(4)));
        assert_eq!(sent[0], Output::Client(reply(id, &format!("{text} more"))));
        assert_eq!(sent.len(), 2);

        // The connection that sent the prompt is gone, and its answer with it.
        none(relay.on_agent(done(2)));
        // A finished message is the replay's alone.
        agent(relay.on_client(load(5)));
        client(relay.on_agent(reply(id, text)));
        client(relay.on_agent(done(5)));
    }
}

/// agy replays the message it is writing, so its replay stays as it is.
#[test]
fn a_replay_that_holds_all_text_is_left_alone() {
    let mut relay = connected();
    agent(relay.on_client(prompt(1, "p1", "Go")));
    let chunk = json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s", "update": {
        "sessionUpdate": "agent_message_chunk", "messageId": "step-1", "content": {"type": "text", "text": "One"},
    }}});
    client(relay.on_agent(chunk.clone()));
    relay.connect();
    agent(relay.on_client(json!({"id": 2, "method": "session/load", "params": {}})));
    client(relay.on_agent(chunk));
    client(relay.on_agent(json!({"jsonrpc": "2.0", "id": "dure-2", "result": {}})));
}

#[test]
fn an_agent_with_too_many_open_requests_is_told_so() {
    let mut relay = AcpRelay::default();
    for id in 0..256 {
        client(relay.on_agent(
            json!({"jsonrpc": "2.0", "id": id, "method": "session/request_permission", "params": {}}),
        ));
    }
    let answer = agent(relay.on_agent(
        json!({"jsonrpc": "2.0", "id": 256, "method": "session/request_permission", "params": {}}),
    ));
    assert_eq!(answer["id"], 256);
    assert_eq!(answer["error"]["code"], -32603);
}

#[test]
fn only_the_managed_session_contract_reaches_the_agent() {
    let mut relay = connected();
    for method in [
        "authenticate",
        "logout",
        "session/close",
        "fs/read_text_file",
    ] {
        assert_eq!(
            refused(relay.on_client(json!({"id": 1, "method": method, "params": {}}))),
            "outside the managed ACP session contract",
            "{method}"
        );
    }
    for method in [
        "session/new",
        "session/load",
        "session/resume",
        "session/set_mode",
        "session/set_model",
        "session/set_config_option",
    ] {
        assert_eq!(
            agent(
                relay.on_client(json!({"id": 1, "method": method, "params": {"sessionId": "s"}}))
            )["method"],
            method
        );
    }
    assert_eq!(
        agent(relay.on_client(json!({"method": "session/cancel", "params": {"sessionId": "s"}}))),
        json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": "s"}})
    );
    none(relay.on_client(json!({"method": "session/other", "params": {}})));
}

/// A stand-in agent: it answers every request it reads in order, with the IDs
/// the driver gives them, and logs each line. A prompt that says `ASK` asks
/// for a permission first and waits for its answer; before that it writes a
/// line that is not a message, which the driver skips, and one longer than
/// the driver reads at once, which it carries whole.
#[cfg(unix)]
const AGENT: &str = r#"#!/bin/sh
log="$1"
n=0
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$log"
  case "$line" in
    *'"method":"session/cancel"'*) continue ;;
  esac
  n=$((n + 1))
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":"dure-%s","result":{"protocolVersion":1}}\n' "$n" ;;
    *ASK*)
      printf 'not a message\n'
      long=$(awk 'BEGIN { while (i++ < 100000) printf "w" }')
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"%s"}}}}\n' "$long"
      printf '{"jsonrpc":"2.0","id":7,"method":"session/request_permission","params":{"sessionId":"s","options":[{"optionId":"once","kind":"allow_once","name":"Allow once"}]}}\n'
      IFS= read -r answer
      printf '%s\n' "$answer" >> "$log"
      printf '{"jsonrpc":"2.0","id":"dure-%s","result":{"stopReason":"end_turn"}}\n' "$n" ;;
    *)
      printf '{"jsonrpc":"2.0","id":"dure-%s","result":{"stopReason":"end_turn"}}\n' "$n" ;;
  esac
done
"#;

#[cfg(unix)]
fn driver(endpoint: &Path, executable: &Path, log: &Path) -> JoinHandle<Result<(), Error>> {
    tokio::spawn(super::run_from_arguments(
        [
            "--endpoint".into(),
            endpoint.as_os_str().to_owned(),
            "--".into(),
            executable.as_os_str().to_owned(),
            log.as_os_str().to_owned(),
        ]
        .into_iter(),
    ))
}

#[cfg(unix)]
async fn connect(
    endpoint: &Path,
    driver: &mut JoinHandle<Result<(), Error>>,
) -> (JsonRpcSocketClient, JsonRpcSocketIncoming) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if driver.is_finished() {
            panic!("the ACP driver ended: {:?}", driver.await);
        }
        match JsonRpcSocketClient::connect(endpoint, Default::default()).await {
            Ok(connection) => return connection,
            Err(_) if Instant::now() < deadline => sleep(Duration::from_millis(20)).await,
            Err(error) => panic!("connect to the ACP driver: {error}"),
        }
    }
}

#[cfg(unix)]
fn logged(log: &Path) -> Vec<Value> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).expect("the agent logs messages"))
        .collect()
}

#[cfg(unix)]
#[tokio::test]
async fn the_driver_refuses_a_socket_others_can_reach() {
    let root = crate::fixture_files::private_root();
    std::fs::set_permissions(root.path(), Permissions::from_mode(0o755)).unwrap();
    let executable = root.path().join("agent");
    crate::fixture_executable::write_fixture_executable(&executable, AGENT);
    let ended = driver(
        &root.path().join("driver.sock"),
        &executable,
        &root.path().join("agent.log"),
    )
    .await
    .unwrap();
    assert_eq!(ended.unwrap_err().to_string(), "socket_parent_unsafe");
    assert!(!root.path().join("agent.log").exists());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_second_connection_answers_the_agent_and_gets_the_first_ones_prompt_answer() {
    let root = crate::fixture_files::private_root();
    let executable = root.path().join("agent");
    crate::fixture_executable::write_fixture_executable(&executable, AGENT);
    let log = root.path().join("agent.log");
    let endpoint = root.path().join("driver.sock");
    let mut driver = driver(&endpoint, &executable, &log);
    let initialize = json!({"protocolVersion": 1, "clientCapabilities": {}});
    let ask = json!({"sessionId": "s", "prompt": [{"type": "text", "text": "ASK"}], "clientMessageId": "m2"});

    let (first, mut first_incoming) = connect(&endpoint, &mut driver).await;
    assert_eq!(
        first
            .request("initialize", initialize.clone())
            .await
            .unwrap(),
        json!({"protocolVersion": 1})
    );
    let hello = json!({"sessionId": "s", "prompt": [{"type": "text", "text": "hello"}], "clientMessageId": "m1"});
    assert_eq!(
        first
            .request("session/prompt", hello.clone())
            .await
            .unwrap(),
        json!({"stopReason": "end_turn"})
    );
    assert_eq!(
        first.request("session/prompt", hello).await.unwrap(),
        json!({"stopReason": "end_turn"})
    );
    let asking = {
        let first = first.clone();
        let ask = ask.clone();
        tokio::spawn(async move { first.request("session/prompt", ask).await })
    };
    let update = timeout(Duration::from_secs(10), first_incoming.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(update.method, "session/update");
    assert_eq!(
        update.params["update"]["content"]["text"]
            .as_str()
            .map(str::len),
        Some(100_000)
    );
    let request = timeout(Duration::from_secs(10), first_incoming.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(request.method, "session/request_permission");
    assert_eq!(request.id, Some(json!(7)));
    first.disconnect();
    assert!(asking.await.unwrap().is_err());

    let (second, _second_incoming) = connect(&endpoint, &mut driver).await;
    assert_eq!(
        second.request("initialize", initialize).await.unwrap(),
        json!({"protocolVersion": 1})
    );
    assert_eq!(
        second
            .request(PROMPT_STATUS_METHOD, json!({"clientMessageId": "m2"}))
            .await
            .unwrap(),
        json!({"status": "pending"})
    );
    let open = second
        .request(OPEN_REQUESTS_METHOD, json!({}))
        .await
        .unwrap();
    assert_eq!(open["requests"][0]["id"], 7);
    // The retry ends with the turn the first connection started.
    let retry = {
        let second = second.clone();
        tokio::spawn(async move { second.request("session/prompt", ask).await })
    };
    second
        .respond(
            json!(7),
            Ok(json!({"outcome": {"outcome": "selected", "optionId": "once"}})),
        )
        .await
        .unwrap();
    assert_eq!(
        retry.await.unwrap().unwrap(),
        json!({"stopReason": "end_turn"})
    );
    assert_eq!(
        second
            .request(PROMPT_STATUS_METHOD, json!({"clientMessageId": "m2"}))
            .await
            .unwrap(),
        json!({"status": "answered", "answer": {"result": {"stopReason": "end_turn"}}})
    );
    assert_eq!(
        second
            .request(OPEN_REQUESTS_METHOD, json!({}))
            .await
            .unwrap(),
        json!({"requests": []})
    );

    // The agent saw one initialize, each prompt once and without Dure's
    // client message ID, and the permission's answer.
    let seen = logged(&log);
    let methods = seen
        .iter()
        .map(|message| {
            message
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or("answer")
        })
        .collect::<Vec<_>>();
    assert_eq!(
        methods,
        ["initialize", "session/prompt", "session/prompt", "answer"]
    );
    assert!(
        seen.iter()
            .all(|message| message.pointer("/params/clientMessageId").is_none())
    );
    assert_eq!(seen[3]["result"]["outcome"]["optionId"], "once");
    driver.abort();
}

/// The server an agent opens for itself has a password of its own each run,
/// which the driver's own output never names, and the ID of the Dure Agent it
/// runs for.
#[cfg(unix)]
#[tokio::test]
async fn the_agent_gets_its_id_and_a_new_secret_each_run() {
    let root = crate::fixture_files::private_root();
    let executable = root.path().join("agent");
    crate::fixture_executable::write_fixture_executable(
        &executable,
        "#!/bin/sh\nprintf '%s %s' \"$DURE_AGENT_ID\" \"$AGENT_PASSWORD\" > \"$1\"\n",
    );
    let mut secrets = std::collections::BTreeSet::new();
    for run in ["first", "second"] {
        let written = root.path().join(run);
        let arguments = [
            "--allow".into(),
            "edits".into(),
            "--secret".into(),
            "AGENT_PASSWORD".into(),
            "--agent".into(),
            "agent-1".into(),
            "--endpoint".into(),
            root.path().join("driver.sock").into_os_string(),
            "--".into(),
            executable.clone().into_os_string(),
            written.clone().into_os_string(),
        ];
        // The agent ends as soon as it has written its secret.
        let _ = super::run_from_arguments(arguments.into_iter()).await;
        let given = std::fs::read_to_string(written).unwrap();
        let secret = given.strip_prefix("agent-1 ").unwrap();
        assert_eq!(secret.len(), 43);
        secrets.insert(secret.to_owned());
    }
    assert_eq!(secrets.len(), 2);

    let refused = super::run_from_arguments(["--allow".into(), "all".into()].into_iter()).await;
    assert!(refused.is_err());
}

fn steer(id: u64, joins: &str, text: &str) -> Value {
    json!({"id": id, "method": STEER_METHOD, "params": {
        "sessionId": "s", "prompt": [{"type": "text", "text": text}], "joinsClientMessageId": joins,
    }})
}

fn ended(id: &Value, reason: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": {"stopReason": reason}})
}

/// agy answers a prompt as soon as it takes one more, and works on with both
/// (measured on 1.6.4): the turn ends with the last one it took.
#[test]
fn a_prompt_that_joins_a_turn_ends_it() {
    let mut relay = connected();
    let first = agent(relay.on_client(prompt(1, "m1", "hello")));
    let second = agent(relay.on_client(steer(2, "m1", "and this")));
    assert_eq!(second["method"], "session/prompt");
    assert_eq!(
        second["params"],
        json!({"sessionId": "s", "prompt": [{"type": "text", "text": "and this"}]})
    );
    assert_eq!(
        client(relay.on_agent(ended(&first["id"], "end_turn"))),
        json!({"jsonrpc": "2.0", "id": 2, "result": {}})
    );
    assert_eq!(status(&mut relay, "m1"), json!({"status": "pending"}));
    // What it asks now stays open, and one more can join.
    client(relay.on_agent(
        json!({"jsonrpc": "2.0", "id": 7, "method": "session/request_permission", "params": {}}),
    ));
    let third = agent(relay.on_client(steer(3, "m1", "and that")));
    // It refuses one while it waits for the person. The turn goes on.
    assert_eq!(
        client(relay.on_agent(json!({"jsonrpc": "2.0", "id": third["id"],
            "error": {"code": -32603, "message": "answer it first"}})))["error"]["message"],
        "answer it first"
    );
    assert_eq!(open(&mut relay).as_array().unwrap().len(), 1);
    // The turn's end reaches the connection that waits for it by then.
    relay.connect();
    none(relay.on_client(prompt(4, "m1", "hello")));
    assert_eq!(
        client(relay.on_agent(ended(&second["id"], "end_turn"))),
        json!({"jsonrpc": "2.0", "id": 4, "result": {"stopReason": "end_turn"}})
    );
    assert_eq!(status(&mut relay, "m1")["status"], "answered");
}

/// A prompt that came too late to join would start a turn of its own.
#[test]
fn only_a_running_turn_takes_another_prompt() {
    let mut relay = connected();
    let none_runs = "no ACP turn takes another prompt now";
    assert_eq!(refused(relay.on_client(steer(1, "m1", "x"))), none_runs);
    let first = agent(relay.on_client(prompt(2, "m1", "hello")));
    assert_eq!(refused(relay.on_client(steer(3, "m0", "x"))), none_runs);
    let second = agent(relay.on_client(steer(4, "m1", "x")));
    assert_eq!(
        refused(relay.on_client(steer(5, "m1", "y"))),
        "another ACP prompt is joining the turn"
    );
    // Stopped before it answered either: both end, the turn as stopped.
    agent(relay.on_client(json!({"method": "session/cancel", "params": {"sessionId": "s"}})));
    client(relay.on_agent(ended(&first["id"], "end_turn")));
    assert_eq!(refused(relay.on_client(steer(6, "m1", "z"))), none_runs);
    assert_eq!(
        client(relay.on_agent(ended(&second["id"], "cancelled"))),
        json!({"jsonrpc": "2.0", "id": 2, "result": {"stopReason": "cancelled"}})
    );
    agent(relay.on_client(prompt(7, "m2", "next")));
    agent(relay.on_client(steer(8, "m2", "x")));
}
