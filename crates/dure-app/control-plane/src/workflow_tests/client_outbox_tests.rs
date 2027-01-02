//! The client outbox over the backend wire (#1799): an agent here leaves a
//! message, a computer reads it on its own link and settles it. A Run an
//! agent of that computer started here leaves its results the same way.
use tokio::time::{Duration, Instant};

use super::child_limit_stop_tests::limited_turn;
use super::child_result_delivery_tests::{
    ChatConversation, move_child_to_chat, quiet_pass, report_child, report_quiet_child,
    spawn_child_linked_to,
};
use super::*;
use crate::child_result_delivery::{self, ChildResultDeliveries};

pub(super) const COMPUTER: &str = "computer-0123456789abcdef";

pub(super) async fn outbox_request(
    state: &ServiceState,
    operation: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, operation, "", Value::Null);
    wire.operation = operation.into();
    wire.expected.required_capabilities = vec!["client_outbox.v1".into()];
    wire.body = body;
    dispatch(state, &wire).await
}

fn refused(result: Result<Value, BackendDispatchError>) -> String {
    backend_error_body(result.unwrap_err())["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn read_body(wait_ms: u64) -> Value {
    read_body_accepting(wait_ms, &["message"])
}

pub(super) fn read_body_accepting(wait_ms: u64, accepts: &[&str]) -> Value {
    json!({
        "schemaVersion": 1,
        "client": { "clientId": COMPUTER, "label": "a computer" },
        "afterSequence": 0,
        "waitMs": wait_ms,
        "accepts": accepts
    })
}

fn send_body(sender: Value, text: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "recipient": { "name": "claude-1" },
        "content": { "kind": "message", "text": text },
        "sender": sender
    })
}

/// An agent of this backend leaves a message, the one linked computer reads
/// it with the sender this backend names, and its settlement is what the
/// sender then sees.
#[tokio::test]
async fn a_message_is_left_read_and_settled() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-work", "project-one").await;
    assert_eq!(
        refused(
            outbox_request(
                &state,
                "client_outbox.send",
                send_body(json!({ "agentId": "agent-work" }), "too early"),
            )
            .await
        ),
        "client_outbox_no_linked_client"
    );
    let page = outbox_request(&state, "client_outbox.read", read_body(0))
        .await
        .unwrap();
    assert_eq!(page["entries"], json!([]));

    let sent = outbox_request(
        &state,
        "client_outbox.send",
        send_body(json!({ "agentId": "agent-work" }), "the build is green"),
    )
    .await
    .unwrap();
    assert_eq!(sent["state"], "queued");
    assert_eq!(sent["clientId"], COMPUTER);
    let entry_id = sent["entryId"].as_str().unwrap().to_owned();
    // What waits for that agent is counted here, this one included.
    assert_eq!(
        sent["waiting"],
        json!({ "count": 1, "oldestCreatedAtMs": sent["createdAtMs"] })
    );
    let next = outbox_request(
        &state,
        "client_outbox.send",
        send_body(json!({ "agentId": "agent-work" }), "and merged"),
    )
    .await
    .unwrap();
    let both = json!({ "count": 2, "oldestCreatedAtMs": sent["createdAtMs"] });
    assert_eq!(next["waiting"], both);
    let status = outbox_request(
        &state,
        "client_outbox.status",
        json!({ "schemaVersion": 1, "entryId": entry_id }),
    )
    .await
    .unwrap();
    assert_eq!(
        (&status["state"], &status["waiting"]),
        (&json!("queued"), &both)
    );
    // Its beginning, as text shows it, names it for the agent that sent it.
    known_agent(&state, "agent-other", "project-one").await;
    let by_beginning = async |agent: &str| {
        let body = json!({
            "schemaVersion": 1,
            "entryId": &entry_id[..31],
            "sender": { "agentId": agent }
        });
        outbox_request(&state, "client_outbox.status", body).await
    };
    assert_eq!(by_beginning("agent-work").await.unwrap(), status);
    assert_eq!(
        refused(by_beginning("agent-other").await),
        "client_outbox_entry_not_found"
    );

    let page = outbox_request(&state, "client_outbox.read", read_body(0))
        .await
        .unwrap();
    assert_eq!(page["entries"][0]["entryId"], entry_id);
    assert_eq!(
        page["entries"][0]["sender"],
        json!({ "agentId": "agent-work", "name": "agent-work" })
    );
    assert_eq!(
        page["entries"][0]["content"],
        json!({ "kind": "message", "text": "the build is green" })
    );

    let settled = outbox_request(
        &state,
        "client_outbox.settle",
        json!({
            "schemaVersion": 1,
            "clientId": COMPUTER,
            "settlements": [{ "entryId": entry_id, "outcome": "delivered" }]
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        settled["results"],
        json!([{ "entryId": entry_id, "result": "settled" }])
    );
    let status = outbox_request(
        &state,
        "client_outbox.status",
        json!({ "schemaVersion": 1, "entryId": entry_id }),
    )
    .await
    .unwrap();
    assert_eq!(status["state"], "delivered");
    assert_eq!(status.get("waiting"), None);
    let clients = outbox_request(
        &state,
        "client_outbox.clients",
        json!({ "schemaVersion": 1 }),
    )
    .await
    .unwrap();
    assert_eq!(clients["clients"][0]["clientId"], COMPUTER);
}

/// A send past a bound says which one, how many wait there and since when, and
/// when that computer last read this backend.
#[tokio::test]
async fn a_full_outbox_says_what_fills_it() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-work", "project-one").await;
    outbox_request(&state, "client_outbox.read", read_body(0))
        .await
        .unwrap();
    let send = async || {
        let body = send_body(json!({ "agentId": "agent-work" }), "hi");
        outbox_request(&state, "client_outbox.send", body).await
    };
    let first = send().await.unwrap();
    for _ in 1..dure_app::CLIENT_OUTBOX_MAX_QUEUED_PER_RECIPIENT_V1 {
        send().await.unwrap();
    }
    let error = backend_error_body(send().await.unwrap_err());
    assert_eq!(error["code"], "client_outbox_full");
    let full = &error["details"]["outboxFull"];
    assert_eq!(full["limit"], "recipient");
    assert_eq!(
        full["count"],
        dure_app::CLIENT_OUTBOX_MAX_QUEUED_PER_RECIPIENT_V1
    );
    assert_eq!(full["oldestCreatedAtMs"], first["createdAtMs"]);
    let clients = outbox_request(
        &state,
        "client_outbox.clients",
        json!({ "schemaVersion": 1 }),
    )
    .await
    .unwrap();
    assert_eq!(
        full["computerLastReadAtMs"],
        clients["clients"][0]["lastSeenAtMs"]
    );
}

/// Only an agent this backend has can leave a message, and the request
/// can't name a sender of its own.
#[tokio::test]
async fn a_process_that_is_no_agent_here_sends_nothing() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    outbox_request(&state, "client_outbox.read", read_body(0))
        .await
        .unwrap();
    for sender in [
        json!({}),
        json!({ "agentId": "agent-nobody" }),
        json!({ "session": { "sessionId": "session-none", "workspaceId": "workspace-none" } }),
    ] {
        assert_eq!(
            refused(
                outbox_request(
                    &state,
                    "client_outbox.send",
                    send_body(sender.clone(), "hi")
                )
                .await
            ),
            "client_outbox_sender_unknown",
            "{sender}"
        );
    }
    known_agent(&state, "agent-work", "project-one").await;
    let mut forged = send_body(json!({ "agentId": "agent-work" }), "hi");
    forged["senderName"] = json!("the person");
    assert_eq!(
        refused(outbox_request(&state, "client_outbox.send", forged).await),
        "client_outbox_request_invalid"
    );
}

/// An agent that an agent of a computer started here sends to that computer
/// unless it names another, and may send to that agent itself by its
/// Agent ID (`parent`). Without such a parent, `parent` is refused; with a
/// recipient, or another computer named, it is an invalid request.
#[tokio::test]
async fn a_run_started_from_a_computer_sends_there_and_to_its_parent() {
    let (_root, state, _launcher, _prompts) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let (child, _repository) = spawn_child_linked_to(
        &state,
        json!({ "parentClient": { "clientId": COMPUTER, "agentId": "agent-on-the-computer" } }),
    )
    .await;
    let me = json!({ "agentId": child.plan.agent_id.as_str() });
    let to_parent = |client: Option<&str>| {
        let mut body = json!({
            "schemaVersion": 1,
            "parent": true,
            "content": { "kind": "message", "text": "done" },
            "sender": me.clone(),
        });
        if let Some(client) = client {
            body["clientId"] = json!(client);
        }
        body
    };
    // Its computer doesn't read yet: the send is refused for that computer,
    // not for another one that does.
    let other = "computer-other-0123456789";
    let mut elsewhere = read_body(0);
    elsewhere["client"]["clientId"] = json!(other);
    outbox_request(&state, "client_outbox.read", elsewhere)
        .await
        .unwrap();
    let unlinked = outbox_request(&state, "client_outbox.send", send_body(me.clone(), "hi")).await;
    let error = backend_error_body(unlinked.unwrap_err());
    assert_eq!(error["code"], "client_outbox_client_unknown");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("whose agent started this one"),
        "{error}"
    );
    outbox_request(&state, "client_outbox.read", read_body(0))
        .await
        .unwrap();
    // Two computers read now; a name goes to its own.
    let named = outbox_request(&state, "client_outbox.send", send_body(me.clone(), "hi"))
        .await
        .unwrap();
    assert_eq!(named["clientId"], COMPUTER);
    let parent = outbox_request(&state, "client_outbox.send", to_parent(None))
        .await
        .unwrap();
    assert_eq!(parent["clientId"], COMPUTER);
    let page = outbox_request(&state, "client_outbox.read", read_body(0))
        .await
        .unwrap();
    let entries = page["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "{page}");
    assert_eq!(
        entries[1]["recipient"],
        json!({ "agentId": "agent-on-the-computer" })
    );
    // Naming its own computer is the same; another one, or a recipient
    // beside `parent`, isn't a request.
    outbox_request(&state, "client_outbox.send", to_parent(Some(COMPUTER)))
        .await
        .unwrap();
    assert_eq!(
        refused(outbox_request(&state, "client_outbox.send", to_parent(Some(other))).await),
        "client_outbox_request_invalid"
    );
    let mut both = to_parent(None);
    both["recipient"] = json!({ "name": "claude-1" });
    assert_eq!(
        refused(outbox_request(&state, "client_outbox.send", both).await),
        "client_outbox_request_invalid"
    );
    let mut neither = to_parent(None);
    neither["parent"] = json!(false);
    assert_eq!(
        refused(outbox_request(&state, "client_outbox.send", neither).await),
        "client_outbox_request_invalid"
    );
    // An agent no computer's agent started has no parent there.
    known_agent(&state, "agent-work", "project-one").await;
    let mut orphan = to_parent(None);
    orphan["sender"] = json!({ "agentId": "agent-work" });
    assert_eq!(
        refused(outbox_request(&state, "client_outbox.send", orphan).await),
        "client_outbox_no_parent_client"
    );
}

/// A read with nothing waiting answers as soon as a message is left, not
/// when its wait runs out.
#[tokio::test]
async fn a_waiting_read_answers_when_a_message_is_left() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-work", "project-one").await;
    outbox_request(&state, "client_outbox.read", read_body(0))
        .await
        .unwrap();
    let started = Instant::now();
    let (page, sent) = tokio::join!(
        outbox_request(&state, "client_outbox.read", read_body(20_000)),
        async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            outbox_request(
                &state,
                "client_outbox.send",
                send_body(json!({ "agentId": "agent-work" }), "now"),
            )
            .await
        }
    );
    let sent = sent.unwrap();
    let page = page.unwrap();
    assert_eq!(page["entries"][0]["entryId"], sent["entryId"]);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
}

/// A read can't hold a request longer than its wait bound allows.
#[tokio::test]
async fn a_read_longer_than_its_bound_is_refused() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    assert_eq!(
        refused(outbox_request(&state, "client_outbox.read", read_body(25_001)).await),
        "client_outbox_request_invalid"
    );
}

/// Outbox reads are admitted from their own pool of four slots, apart from
/// ordinary requests and conversation subscriptions.
#[tokio::test]
async fn reads_take_the_outbox_pool_not_the_request_slots() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let read_slots = state.slots_for(crate::client_outbox::READ);
    assert!(Arc::ptr_eq(read_slots, state.client_outbox.read_slots()));
    assert!(!Arc::ptr_eq(read_slots, &state.request_slots));
    assert!(!Arc::ptr_eq(read_slots, &state.subscription_slots));
    assert_eq!(
        read_slots.available_permits(),
        dure_app::CLIENT_OUTBOX_MAX_HELD_READS_V1
    );
    assert!(Arc::ptr_eq(
        state.slots_for("client_outbox.send"),
        &state.request_slots
    ));
    // Four reads hold the pool; a fifth finds no slot.
    let held: Vec<_> = (0..dure_app::CLIENT_OUTBOX_MAX_HELD_READS_V1)
        .map(|_| Arc::clone(read_slots).try_acquire_owned().unwrap())
        .collect();
    assert!(Arc::clone(read_slots).try_acquire_owned().is_err());
    assert!(Arc::clone(&state.request_slots).try_acquire_owned().is_ok());
    drop(held);
}

/// A computer has one read waiting: a newer read takes the place, the older
/// one answers at once, and the newer one gets the next message.
#[tokio::test]
async fn a_newer_read_takes_over_from_the_waiting_one() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-work", "project-one").await;
    outbox_request(&state, "client_outbox.read", read_body(0))
        .await
        .unwrap();
    let older = outbox_request(&state, "client_outbox.read", read_body(20_000));
    let newer = outbox_request(&state, "client_outbox.read", read_body(20_000));
    tokio::pin!(older, newer);
    // The older read waits before the newer one starts.
    while !state.client_outbox.has_waiting_read() {
        tokio::select! {
            page = &mut older => panic!("the older read answered alone: {page:?}"),
            () = tokio::time::sleep(Duration::from_millis(5)) => {}
        }
    }
    // Nothing is sent yet, so only the newer read can end the older one
    // before its own 20 seconds are over.
    let page = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::select! {
            page = &mut older => page,
            page = &mut newer => panic!("the newer read answered first: {page:?}"),
        }
    })
    .await
    .expect("the older read gives up its place");
    assert_eq!(page.unwrap()["entries"], json!([]));
    let (newer, sent) = tokio::join!(
        newer,
        outbox_request(
            &state,
            "client_outbox.send",
            send_body(json!({ "agentId": "agent-work" }), "now"),
        )
    );
    assert_eq!(
        newer.unwrap()["entries"][0]["entryId"],
        sent.unwrap()["entryId"]
    );
}

/// A send for another computer wakes a waiting read, which finds nothing of
/// its own and waits on until its time is up.
#[tokio::test]
async fn a_wake_for_another_computer_keeps_the_read_waiting() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-work", "project-one").await;
    let other = "other-0123456789abcdef";
    let mut other_read = read_body(0);
    other_read["client"]["clientId"] = json!(other);
    outbox_request(&state, "client_outbox.read", read_body(0))
        .await
        .unwrap();
    outbox_request(&state, "client_outbox.read", other_read)
        .await
        .unwrap();
    let started = Instant::now();
    let (page, sent) = tokio::join!(
        outbox_request(&state, "client_outbox.read", read_body(1_000)),
        async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let mut body = send_body(json!({ "agentId": "agent-work" }), "for the other one");
            body["clientId"] = json!(other);
            outbox_request(&state, "client_outbox.send", body).await
        }
    );
    sent.unwrap();
    assert_eq!(page.unwrap()["entries"], json!([]));
    assert!(
        started.elapsed() >= Duration::from_millis(900),
        "{:?}",
        started.elapsed()
    );
}

/// The whole response to a page of the largest messages, envelope and a
/// full capability list of the longest names included, fits the CLI's
/// 256 KiB response bound.
#[tokio::test]
async fn a_full_page_fits_the_response_bound_with_its_envelope() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    outbox_request(&state, "client_outbox.read", read_body(0))
        .await
        .unwrap();
    let text = "\"".repeat(dure_app::CLIENT_OUTBOX_MAX_TEXT_BYTES_V1);
    for n in 0..20 {
        let agent = format!("agent-work-{n}");
        known_agent(&state, &agent, "project-one").await;
        let mut body = send_body(json!({ "agentId": agent }), &text);
        body["recipient"] = json!({ "name": format!("claude-{n}") });
        outbox_request(&state, "client_outbox.send", body)
            .await
            .unwrap();
    }
    let page = outbox_request(&state, "client_outbox.read", read_body(0))
        .await
        .unwrap();
    assert_eq!(page["more"], true);
    let mut response = backend_request_response(&state.descriptor, "request-1", Ok(page));
    response["backend"]["capabilities"] = json!(
        (0..dure_app::MAX_ADVERTISED_BACKEND_CAPABILITIES_V1)
            .map(|n| format!("{n:0>128}"))
            .collect::<Vec<_>>()
    );
    let bytes = serde_json::to_vec(&response).unwrap().len();
    assert!(bytes <= 256 * 1024, "{bytes}");
}

/// An agent here can't send a child's result: only this backend leaves one.
#[tokio::test]
async fn an_agent_cannot_send_a_child_result() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-work", "project-one").await;
    outbox_request(&state, "client_outbox.read", read_body(0))
        .await
        .unwrap();
    let mut body = send_body(json!({ "agentId": "agent-work" }), "unused");
    body["content"] = json!({
        "kind": "child_result", "operationId": "operation-forged", "outcome": "turn_completed"
    });
    assert_eq!(
        refused(outbox_request(&state, "client_outbox.send", body).await),
        "client_outbox_request_invalid"
    );
}

/// A Run an agent of a computer started here reports to that agent through
/// the client outbox (#1799, slice 4): nothing is left while that computer
/// isn't linked; once it is, each outcome is left for the agent by its ID,
/// and a newer one replaces one still waiting. The entry carries what the
/// child did, never words for the computer to show.
#[tokio::test]
async fn a_run_started_from_a_computer_leaves_its_results_for_that_agent() {
    let (_root, state, _launcher, _prompts) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let (child, _repository) = spawn_child_linked_to(
        &state,
        json!({ "parentClient": { "clientId": COMPUTER, "agentId": "agent-on-the-computer" } }),
    )
    .await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    let mut deliveries = ChildResultDeliveries::new(&state);
    let read = || {
        outbox_request(
            &state,
            "client_outbox.read",
            read_body_accepting(0, &["message", "child_result"]),
        )
    };

    // Not linked yet: a finished turn is left out.
    report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(read().await.unwrap()["entries"], json!([]));

    // Linked: the next turn is left, then replaced by the approval that
    // follows before the computer reads.
    report_child(&state, &authority, "ready", "waiting", ("none", None), "2");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    report_child(
        &state,
        &authority,
        "ready",
        "working",
        ("approval_required", Some("attention-4")),
        "2",
    );
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let page = read().await.unwrap();
    let entries = page["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{page}");
    assert_eq!(
        entries[0]["recipient"],
        json!({ "agentId": "agent-on-the-computer" })
    );
    assert_eq!(
        entries[0]["sender"],
        json!({ "agentId": child.plan.agent_id.as_str(), "name": "fix-12" })
    );
    assert_eq!(
        entries[0]["content"],
        json!({
            "kind": "child_result",
            "operationId": child.operation_id.as_str(),
            "outcome": "approval_required"
        })
    );

    // The same outcome isn't left again, nor after a restart forgets it.
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    let after = entries[0]["sequence"].as_u64().unwrap();
    let mut body = read_body_accepting(0, &["message", "child_result"]);
    body["afterSequence"] = json!(after);
    let later = outbox_request(&state, "client_outbox.read", body)
        .await
        .unwrap();
    assert_eq!(later["entries"], json!([]), "{later}");
}

#[tokio::test]
async fn a_quiet_child_reaches_its_linked_parent_once_and_still_finishes() {
    use super::child_result_policy_tests::set_policy;
    use crate::agent_runtime_transition_apply::left_work::QUIET_WAIT;

    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let read = || {
        outbox_request(
            &state,
            "client_outbox.read",
            read_body_accepting(0, &["message", "child_result", "child_quiet"]),
        )
    };
    read().await.unwrap();
    let (child, _repository) = spawn_child_linked_to(
        &state,
        json!({ "parentClient": { "clientId": COMPUTER, "agentId": "remote-lead" } }),
    )
    .await;
    let host = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    let mut deliveries = ChildResultDeliveries::new(&state);
    let since = crate::now_ms().unwrap() - 12_000_000;
    report_quiet_child(&state, &host, since);
    QUIET_WAIT
        .scope(
            Some(true),
            child_result_delivery::tick(&state, &mut deliveries),
        )
        .await
        .unwrap();
    assert_eq!(read().await.unwrap()["entries"], json!([]));

    report_quiet_child(&state, &host, since + 4_000_000);
    set_policy(&state, &child, "none").await;
    quiet_pass(&state, &mut deliveries).await;
    assert_eq!(read().await.unwrap()["entries"], json!([]));
    set_policy(&state, &child, "attention").await;
    quiet_pass(&state, &mut deliveries).await;
    assert!(!state.run_links.is_settled(&child.operation_id));
    let page = read().await.unwrap();
    let entries = page["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{page}");
    let entry = &entries[0];
    assert_eq!(entry["recipient"], json!({"agentId": "remote-lead"}));
    assert_eq!(entry["sender"]["agentId"], child.plan.agent_id.as_str());
    assert_eq!(
        entry["content"],
        json!({"kind":"child_result", "operationId":child.operation_id, "outcome":"quiet"})
    );
    outbox_request(
        &state,
        "client_outbox.settle",
        json!({
            "schemaVersion": 1, "clientId": COMPUTER,
            "settlements": [{"entryId": entry["entryId"], "outcome": "delivered"}]
        }),
    )
    .await
    .unwrap();
    let mut restarted = ChildResultDeliveries::new(&state);
    quiet_pass(&state, &mut restarted).await;
    assert_eq!(read().await.unwrap()["entries"], json!([]));

    // The next wait in the same turn has its own ID. If the parent is
    // offline, the completed turn takes the place of the obsolete warning.
    set_policy(&state, &child, "all").await;
    report_quiet_child(&state, &host, since + 8_000_000);
    quiet_pass(&state, &mut restarted).await;
    let again = read().await.unwrap();
    assert_eq!(again["entries"][0]["content"]["outcome"], "quiet");
    assert_ne!(again["entries"][0]["entryId"], entry["entryId"]);
    report_child(&state, &host, "ready", "waiting", ("none", None), "1");
    quiet_pass(&state, &mut restarted).await;
    let done = read().await.unwrap();
    assert_eq!(done["entries"].as_array().unwrap().len(), 1);
    assert_eq!(done["entries"][0]["content"]["outcome"], "turn_completed");
    assert!(state.run_links.is_settled(&child.operation_id));
}

/// A child stopped at its provider's limit leaves what this backend knows of
/// the limit for the computer to quote: an outcome alone says only `error`
/// (#2672).
#[tokio::test]
async fn a_result_left_for_a_computer_says_which_limit_stopped_the_child() {
    let (_root, state, _launcher, _prompts) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let (child, _repository) = spawn_child_linked_to(
        &state,
        json!({ "parentClient": { "clientId": COMPUTER, "agentId": "agent-on-the-computer" } }),
    )
    .await;
    let read = || {
        outbox_request(
            &state,
            "client_outbox.read",
            read_body_accepting(0, &["message", "child_result"]),
        )
    };
    // The read links the computer.
    read().await.unwrap();
    let mut chat = ChatConversation {
        binding: move_child_to_chat(&state, &child.plan.agent_id).await,
        sequence: 0,
    };
    let resets_at_ms = chat.at_ms() + 48 * 60 * 60 * 1_000;
    let rows = limited_turn(&chat, "1", "rate_limit", Some(resets_at_ms));
    chat.commit(&state, rows).await;
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert_eq!(
        read().await.unwrap()["entries"][0]["content"],
        json!({
            "kind": "child_result",
            "operationId": child.operation_id.as_str(),
            "outcome": "error",
            "response": format!(
                "It stopped at its provider's limit. The limit resets at {}. Account recovery \
                 does not continue it, and the reset alone does not start it again.",
                utc_minute(resets_at_ms)
            )
        })
    );
}

/// A child at Claude's one-time question leaves what it asks for the computer
/// to quote: the outcome alone says only `input_required` (#3392).
#[tokio::test]
async fn a_result_left_for_a_computer_says_that_the_child_asks_about_code_mode() {
    let (_root, state, _launcher, _prompts) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let (child, _repository) = spawn_child_linked_to(
        &state,
        json!({ "parentClient": { "clientId": COMPUTER, "agentId": "agent-on-the-computer" } }),
    )
    .await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    let read = || {
        outbox_request(
            &state,
            "client_outbox.read",
            read_body_accepting(0, &["message", "child_result"]),
        )
    };
    // The read links the computer.
    read().await.unwrap();
    report_child(
        &state,
        &authority,
        "ready",
        "waiting",
        ("input_required", Some("first-run-1")),
        "0",
    );
    let path = state
        .hmux_identity
        .discovery_root
        .join(format!("session-{}.json", authority.binding.session_id));
    let mut report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    report["agentRuntimeState"]["input_reason"] = json!("first_run_prompt");
    std::fs::write(&path, report.to_string()).unwrap();
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert_eq!(
        read().await.unwrap()["entries"][0]["content"],
        json!({
            "kind": "child_result",
            "operationId": child.operation_id.as_str(),
            "outcome": "input_required",
            "response":
                "It is asking once whether to turn on Code Mode, and only a person decides that."
        })
    );
}

/// A Run started by an agent on a computer records that agent as its
/// `parentClient`: validated and kept in the Run's request. A computer ID
/// that isn't one is refused.
#[tokio::test]
async fn a_run_records_a_parent_client() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let repository = crate::workspace_git::tests::repository().await;
    register_project(
        &state.projects_catalog_path,
        "client-project".into(),
        "Client fixture".into(),
        dunce::canonicalize(repository.path())
            .unwrap()
            .to_str()
            .unwrap()
            .into(),
    )
    .unwrap();
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let body = |client_id: &str| {
        json!({
            "schemaVersion": 1,
            "idempotencyKey": format!("remote-child-{client_id}"),
            "projectId": "client-project",
            "providerId": "codex",
            "agentName": "remote-child",
            "worktree": { "kind": "project_root" },
            "promptDigest": null,
            "parentClient": { "clientId": client_id, "agentId": "agent-on-the-computer" },
        })
    };
    let preview = preview_agent_spawn(&state, &authority, &body("computer-0123456789"))
        .await
        .unwrap();
    assert_eq!(
        preview["receipt"]["plan"]["request"]["parentClient"],
        json!({ "clientId": "computer-0123456789", "agentId": "agent-on-the-computer" })
    );
    assert!(
        preview["receipt"]["plan"]["request"]
            .get("parentAgent")
            .is_none()
    );
    assert!(
        preview_agent_spawn(&state, &authority, &body("Laptop"))
            .await
            .is_err()
    );
}

/// When the linked computer's last `client_outbox.read` omitted
/// `recipient_words` (e.g. v0.3.157) or `relay`, `client_outbox.send`
/// immediately refuses with `client_outbox_recipient_unsupported` instead of
/// queueing an entry that would silently settle unsupported.
#[tokio::test]
async fn send_refuses_recipient_forms_the_linked_computer_did_not_accept() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-work", "project-one").await;
    let sender = json!({ "agentId": "agent-work" });
    let send_name = |name: &str| {
        json!({
            "schemaVersion": 1,
            "recipient": { "name": name },
            "content": { "kind": "message", "text": "hello" },
            "sender": sender.clone(),
        })
    };
    let send_relay = json!({
        "schemaVersion": 1,
        "recipient": { "relay": { "profileId": "gpu-box", "agentId": "claude-1" } },
        "content": { "kind": "message", "text": "hello" },
        "sender": sender.clone(),
    });

    // Older computer (v0.3.157) advertises message + child_result + relay, no recipient_words.
    outbox_request(
        &state,
        "client_outbox.read",
        read_body_accepting(0, &["message", "child_result", "relay"]),
    )
    .await
    .unwrap();
    for unsupported in [
        "dure lead",
        "서버 메시지",
        "alpha/worker",
        "alpha/dure lead",
    ] {
        let error = backend_error_body(
            outbox_request(&state, "client_outbox.send", send_name(unsupported))
                .await
                .unwrap_err(),
        );
        assert_eq!(
            error["code"], "client_outbox_recipient_unsupported",
            "{unsupported}"
        );
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .contains("Agent ID or single-word name"),
            "{error}"
        );
    }
    // Single-word name without '/' and relay still work.
    outbox_request(&state, "client_outbox.send", send_name("solo"))
        .await
        .unwrap();
    outbox_request(&state, "client_outbox.send", send_relay.clone())
        .await
        .unwrap();

    // Even older computer without `relay`: relay is also refused immediately.
    outbox_request(
        &state,
        "client_outbox.read",
        read_body_accepting(0, &["message"]),
    )
    .await
    .unwrap();
    let relay_error = backend_error_body(
        outbox_request(&state, "client_outbox.send", send_relay)
            .await
            .unwrap_err(),
    );
    assert_eq!(relay_error["code"], "client_outbox_recipient_unsupported");
    assert!(
        relay_error["message"]
            .as_str()
            .unwrap()
            .contains("relaying messages to another backend"),
        "{relay_error}"
    );

    // Upgraded computer (v0.3.158+) advertises `recipient_words`: all succeed.
    outbox_request(
        &state,
        "client_outbox.read",
        read_body_accepting(0, &["message", "child_result", "relay", "recipient_words"]),
    )
    .await
    .unwrap();
    for supported in [
        "dure lead",
        "서버 메시지",
        "alpha/worker",
        "alpha/dure lead",
    ] {
        outbox_request(&state, "client_outbox.send", send_name(supported))
            .await
            .unwrap();
    }
}
