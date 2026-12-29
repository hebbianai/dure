//! `dure secret run` on the backend (#2843): an agent's run asks for a
//! value, the person gives it, and only that agent's own session gets it, for
//! the command and the folder the card showed, once.

use std::collections::HashMap;

use super::kept_notice_tests::{backend, hosting, personal, timeline};
use super::native_session_lookup_tests::seed_native_owner;
use super::*;
#[cfg(not(windows))]
use crate::phone_hub::personal_secret::OPERATION;
use crate::phone_hub::personal_secret::{self, Peer};
use crate::phone_hub::test_support::personal_phones;
use dure_phone_hub::permission::Asks;
use dure_phone_hub::personal::PersonalBackend;
use dure_team::host::Refusal;
use hmux_client::{ProcessDescriptor, exact_local_process_generation};

const LEAD: &str = "lead-agent";
const OTHER: &str = "other-agent";
const MARKER: &str = "mk-2843-a1b2c3d4e5";
const NOW_MS: i64 = 1_800_000_000_000;

/// How long a phone's request has in these tests: longer than a slow machine
/// takes over one. A test whose request runs out of time moves the clock on by
/// this much itself.
const PHONE_BUDGET: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// Each agent's session root, and the made-up processes below them: 300 is
/// a command the lead's shell 200 started, 400 runs outside every session,
/// and 600 is the other agent's.
fn computer(state: &ServiceState) {
    *state.phone_hub.secrets.test() = personal_secret::TestComputer {
        now_ms: Some(NOW_MS),
        phone_budget: Some(PHONE_BUDGET),
        roots: HashMap::from([
            (LEAD.to_string(), made_up(100).0),
            (OTHER.to_string(), made_up(500).0),
        ]),
        parents: Some(HashMap::from([
            (300, 200),
            (200, 100),
            (100, 1),
            (400, 1),
            (600, 500),
            (500, 1),
        ])),
        ..Default::default()
    };
}

fn later(state: &ServiceState, by_ms: i64) {
    state.phone_hub.secrets.test().now_ms = Some(NOW_MS + by_ms);
}

/// A made-up process, as the socket would name it.
fn made_up(process: u32) -> Peer {
    Peer(ProcessDescriptor {
        process_id: process,
        start_marker: format!("made-up-{process}"),
    })
}

async fn dispatch_secret(
    state: &ServiceState,
    peer: Option<&Peer>,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        .to_string();
    personal_secret::dispatch(
        state,
        peer,
        body,
        &id,
        &[personal_secret::RELEASE_ONCE.to_owned()],
    )
    .await
}

async fn secret(
    state: &ServiceState,
    process: Option<u32>,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let peer = process.map(made_up);
    dispatch_secret(state, peer.as_ref(), &body).await
}

fn run(agent: &str, name: &str, command: &str, folder: &str) -> Value {
    json!({ "schemaVersion": 1, "run": {
        "agent": { "agentId": agent }, "name": name, "label": "npm token",
        "command": command, "folder": folder,
    }})
}

fn lead_run() -> Value {
    run(LEAD, "NPM_TOKEN", "npm publish", "/work/site")
}

fn give(card: &Value, value: &str) -> Value {
    json!({ "schemaVersion": 1, "give": {
        "conversation": card["conversation"], "seq": card["seq"], "value": value,
    }})
}

fn reason(result: Result<Value, BackendDispatchError>) -> (String, String) {
    let body = backend_error_body(result.unwrap_err());
    let reason = body["details"]["reasonCode"].as_str().unwrap_or_default();
    (body["code"].as_str().unwrap().to_owned(), reason.to_owned())
}

async fn setup() -> (TempDir, Arc<ServiceState>) {
    let (root, state) = hosting().await;
    seed_native_owner(&state, LEAD, "lead-session", "lead-workspace").await;
    seed_native_owner(&state, OTHER, "other-session", "other-workspace").await;
    computer(&state);
    (root, state)
}

/// The lead's run asks, and the card is kept with Dure's words.
async fn asked(state: &ServiceState) -> Value {
    let answer = secret(state, Some(300), lead_run()).await.unwrap();
    answer["asked"].clone()
}

/// The whole path: asked once, given once, handed only to the lead's own
/// session for the card's command and folder, and gone once used.
#[tokio::test(flavor = "multi_thread")]
async fn the_value_goes_to_the_cards_command_in_the_agents_own_session_once() {
    let (_root, state) = setup().await;
    let card = asked(&state).await;
    assert!(card["seq"].is_u64(), "{card}");
    let messages = timeline(&state, &card["conversation"]).await;
    let message = messages.iter().find(|it| it["seq"] == card["seq"]).unwrap();
    assert_eq!(message["ask"]["state"], "open");
    assert_eq!(message["ask"]["response"]["command"], "npm publish");
    assert!(
        message["body"]
            .as_str()
            .unwrap()
            .starts_with("Asks for a password")
    );

    // Asked again before the answer: it waits, and names the card.
    let again = secret(&state, Some(300), lead_run()).await.unwrap();
    assert_eq!(again["waiting"]["seq"], card["seq"]);
    assert_eq!(again["waiting"]["same"], true);
    let other_command = run(LEAD, "NPM_TOKEN", "npm publish --tag beta", "/work/site");
    let other = secret(&state, Some(300), other_command).await.unwrap();
    assert_eq!(
        other["waiting"]["same"], false,
        "one open card per agent and name"
    );

    let given = secret(&state, None, give(&card, MARKER)).await.unwrap();
    assert_eq!(given["given"]["state"], "held", "{given}");
    assert_eq!(given["given"]["untilMs"], NOW_MS + 3_600_000);
    // A second give is refused, with the same value or another: the first
    // counts, and no answer says whether a value was the one held.
    for again in [MARKER, "another-value"] {
        let resent = secret(&state, None, give(&card, again)).await;
        let refused = ("team_refused".to_owned(), "given_already".to_owned());
        assert_eq!(reason(resent), refused);
    }
    let asked = json!({ "schemaVersion": 1, "held": { "conversation": card["conversation"] } });
    let held = secret(&state, None, asked).await.unwrap();
    assert_eq!(held["cards"][0], given["given"]);
    let messages = timeline(&state, &card["conversation"]).await;
    let answers: Vec<&Value> = messages
        .iter()
        .filter(|it| it["answers"]["seq"] == card["seq"])
        .collect();
    assert_eq!(answers.len(), 1, "{messages:?}");
    assert_eq!(answers[0]["body"], "npm token: given, once");
    let flat = serde_json::to_string(&messages).unwrap();
    assert!(
        !flat.contains(MARKER),
        "the conversation never holds the value"
    );

    // Each mismatch gets no value: another name, command, folder or agent
    // asks for itself; a process outside the session is refused.
    for mismatch in [
        run(LEAD, "NPM_TOKEN_2", "npm publish", "/work/site"),
        run(LEAD, "NPM_TOKEN", "npm publish --tag beta", "/work/site"),
        run(LEAD, "NPM_TOKEN", "npm publish", "/work/other"),
    ] {
        let answer = secret(&state, Some(300), mismatch.clone()).await.unwrap();
        assert!(answer.get("value").is_none(), "{mismatch}: {answer}");
        assert!(
            answer["asked"].is_object() || answer["waiting"].is_object(),
            "{answer}"
        );
    }
    let answer = secret(
        &state,
        Some(600),
        run(OTHER, "NPM_TOKEN", "npm publish", "/work/site"),
    );
    let answer = answer.await.unwrap();
    assert!(answer.get("value").is_none(), "{answer}");
    let refused = ("team_refused".to_string(), "not_the_agent".to_string());
    assert_eq!(reason(secret(&state, Some(400), lead_run()).await), refused);
    assert_eq!(reason(secret(&state, Some(600), lead_run()).await), refused);
    assert_eq!(reason(secret(&state, None, lead_run()).await), refused);

    let served = secret(&state, Some(100), lead_run()).await.unwrap();
    assert!(served["value"] == MARKER);
    assert_eq!(served["card"]["seq"], card["seq"]);
    assert_eq!(held_in(&state, &card).await[0]["state"], "used");

    // An older client's receipt only confirms this agent's release.
    let mut used = json!({ "schemaVersion": 1, "used": {
        "agent": { "agentId": LEAD }, "conversation": card["conversation"], "seq": card["seq"],
    }});
    assert_eq!(
        reason(secret(&state, Some(400), used.clone()).await),
        refused
    );
    used["used"]["agent"]["agentId"] = json!(OTHER);
    let not_its = secret(&state, Some(600), used.clone()).await.unwrap();
    assert_eq!(not_its["used"], false);
    used["used"]["agent"]["agentId"] = json!(LEAD);
    let done = secret(&state, Some(300), used).await.unwrap();
    assert_eq!(done["used"], true);
    let after = secret(&state, Some(300), lead_run()).await.unwrap();
    assert!(after.get("value").is_none(), "{after}");
    let held = json!({ "schemaVersion": 1, "held": { "conversation": card["conversation"] }});
    let cards = secret(&state, None, held).await.unwrap();
    let first = cards["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|it| it["seq"] == card["seq"]);
    assert_eq!(first.unwrap()["state"], "used");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_submission_can_be_acknowledged_again_and_a_late_second_answer_is_refused() {
    let (_root, state) = setup().await;
    let card = asked(&state).await;
    let pause = Arc::new(tokio::sync::Barrier::new(2));
    state.phone_hub.secrets.test().pause_give = Some(pause.clone());
    let late = tokio::spawn({
        let state = Arc::clone(&state);
        let body = give(&card, "second-submission");
        async move { secret(&state, None, body).await }
    });
    pause.wait().await;
    let body = give(&card, MARKER);
    let submit = || personal_secret::dispatch(&state, None, &body, "same-request", &[]);
    let first = submit().await.unwrap();
    assert_eq!(first["given"]["state"], "held");
    assert_eq!(submit().await.unwrap()["given"], first["given"]);
    assert!(secret(&state, Some(300), lead_run()).await.unwrap()["value"] == MARKER);
    pause.wait().await;
    let reply = late.await.unwrap().unwrap();
    assert!(reply.get("refused").is_some() && reply.get("given").is_none());
    assert_eq!(submit().await.unwrap()["given"]["state"], "used");
    assert!(!state.phone_hub.secrets.holds(
        &serde_json::from_value(card["conversation"].clone()).unwrap(),
        card["seq"].as_u64().unwrap()
    ));
    assert!(secret(&state, Some(300), lead_run()).await.unwrap()["asked"].is_object());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_single_card_read_requires_the_capability_and_its_own_conversation() {
    let (_root, state) = setup().await;
    let card = asked(&state).await;
    let read = json!({"schemaVersion": 1, "held": card});
    let old = personal_secret::dispatch(&state, None, &read, "old", &[]).await;
    assert_eq!(reason(old).0, "team_request_invalid");
    secret(&state, None, give(&card, MARKER)).await.unwrap();
    assert_eq!(
        secret(&state, None, read.clone()).await.unwrap()["cards"][0]["state"],
        "held"
    );
    let served = secret(&state, Some(300), lead_run()).await.unwrap();
    assert!(served["value"] == MARKER);
    let next = asked(&state).await;
    secret(&state, None, give(&next, MARKER)).await.unwrap();
    let released = secret(&state, None, read).await.unwrap();
    assert_eq!(released["cards"].as_array().unwrap().len(), 1);
    assert_eq!(released["cards"][0]["endedAtMs"], NOW_MS);
    assert_eq!(held_in(&state, &card).await.as_array().unwrap().len(), 2);
    let other = secret(&state, Some(600), run(OTHER, "KEY", "deploy", "/work"))
        .await
        .unwrap();
    let outside = json!({"schemaVersion": 1, "held": {"conversation": other["asked"]["conversation"], "seq": next["seq"]}});
    let refused = secret(&state, None, outside).await;
    assert_eq!(
        reason(refused),
        ("team_refused".into(), "not_a_card".into())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn simultaneous_runs_have_one_winner_even_without_a_receipt() {
    let (_root, state) = setup().await;
    let card = asked(&state).await;
    secret(&state, None, give(&card, MARKER)).await.unwrap();
    later(&state, 42);
    let (one, two) = tokio::join!(
        secret(&state, Some(300), lead_run()),
        secret(&state, Some(100), lead_run()),
    );
    let mut winners = 0;
    for reply in [one, two] {
        match reply {
            Ok(answer) if answer.get("value").is_some() => {
                assert!(answer["value"] == MARKER);
                assert_eq!(answer["card"]["seq"], card["seq"]);
                winners += 1;
            }
            Ok(answer) => assert!(answer["asked"].is_object()),
            Err(error) => assert_eq!(reason(Err(error)).1, "settled"),
        }
    }
    assert_eq!(winners, 1);
    let record = held_in(&state, &card).await;
    assert_eq!(record.as_array().unwrap().len(), 1);
    assert_eq!(record[0]["endedAtMs"], NOW_MS + 42);
    assert!(!record.to_string().contains(MARKER));
    assert!(
        !timeline(&state, &card["conversation"])
            .await
            .iter()
            .any(|it| it.to_string().contains(MARKER))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_reply_still_spends_the_approval_and_a_fresh_holder_reads_the_time() {
    let (_root, state) = setup().await;
    let card = asked(&state).await;
    secret(&state, None, give(&card, MARKER)).await.unwrap();
    later(&state, 3_600_000 - 1);
    let served = secret(&state, Some(300), lead_run()).await.unwrap();
    assert!(served["value"] == MARKER);
    assert_eq!(served["card"]["seq"], card["seq"]);
    drop(served);
    let next = secret(&state, Some(300), lead_run()).await.unwrap();
    assert!(next["asked"].is_object() && next.get("value").is_none());
    let state = until::restart(state).await;
    let cards = held_in(&state, &card).await;
    assert_eq!(cards[0]["state"], "used");
    assert_eq!(cards[0]["endedAtMs"], NOW_MS + 3_600_000 - 1);
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_record_write_delivers_nothing_and_drops_the_claim() {
    let (_root, state) = setup().await;
    let card = asked(&state).await;
    secret(&state, None, give(&card, MARKER)).await.unwrap();
    let (opened, home) = crate::phone_hub::personal_ops::opened(&state, None)
        .await
        .unwrap();
    let request = opened
        .secret_card(
            &home,
            serde_json::from_value(card["conversation"].clone()).unwrap(),
            card["seq"].as_u64().unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    // A prior commit makes the conditional write fail.
    opened
        .use_secret(request.message, NOW_MS, None)
        .await
        .unwrap();
    later(&state, 1);
    let failed = secret(&state, Some(300), lead_run()).await;
    assert!(failed.is_err());
    assert!(
        !backend_error_body(failed.unwrap_err())
            .to_string()
            .contains(MARKER)
    );
    let next = secret(&state, Some(300), lead_run()).await.unwrap();
    assert!(next["asked"].is_object() && next.get("value").is_none());
    assert_eq!(held_in(&state, &card).await[0]["endedAtMs"], NOW_MS);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_value_goes_when_taken_back_and_when_its_hour_is_up() {
    let (_root, state) = setup().await;
    let card = asked(&state).await;
    secret(&state, None, give(&card, MARKER)).await.unwrap();
    let back = json!({ "schemaVersion": 1, "takeBack": {
        "conversation": card["conversation"], "seq": card["seq"],
    }});
    let taken = secret(&state, None, back.clone()).await.unwrap();
    assert_eq!(taken["takenBack"], true);
    assert_eq!(
        secret(&state, None, back).await.unwrap()["takenBack"],
        false
    );
    let after = secret(&state, Some(300), lead_run()).await.unwrap();
    assert!(after.get("value").is_none(), "{after}");

    // A second card, given and left: an hour later nothing is handed out.
    let card = after["asked"].clone();
    secret(&state, None, give(&card, MARKER)).await.unwrap();
    later(&state, 3_600_000 - 1);
    assert_eq!(held_in(&state, &card).await[1]["state"], "held");
    later(&state, 3_600_000);
    let gone = secret(&state, Some(300), lead_run()).await.unwrap();
    assert!(gone.get("value").is_none(), "{gone}");
    let held = json!({ "schemaVersion": 1, "held": { "conversation": card["conversation"] }});
    let cards = secret(&state, None, held).await.unwrap();
    let states: Vec<&Value> = cards["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|it| &it["state"])
        .collect();
    assert_eq!(states, [&json!("taken_back"), &json!("time_up")]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_person_gives_one_line_to_an_open_card_of_their_agents() {
    let (_root, state) = setup().await;
    let card = asked(&state).await;
    let invalid = |why: &str| ("team_request_invalid".to_string(), why.to_string());
    for (value, why) in [
        ("two\nlines", "value_lines"),
        ("abc", "value"),
        (&*"x".repeat(4097), "value"),
        ("tab\there", "value"),
    ] {
        let given = secret(&state, None, give(&card, value)).await;
        assert_eq!(reason(given), invalid(why));
    }
    let not_a_card = json!({ "conversation": card["conversation"], "seq": 999_999 });
    let refused = reason(secret(&state, None, give(&not_a_card, MARKER)).await);
    assert_eq!(refused, ("team_refused".into(), "not_a_card".into()));
    // An unreadable body is refused without a word of it.
    let unread = secret(
        &state,
        None,
        json!({ "schemaVersion": 1, "give": { "value": MARKER }}),
    );
    let unread = backend_error_body(unread.await.unwrap_err());
    assert!(!unread.to_string().contains(MARKER), "{unread}");

    // Declined from the person's client, the card is settled: a give after
    // it holds nothing.
    let declined = json!({ "schemaVersion": 1, "command": {
        "do": "post", "conversation": card["conversation"], "body": "", "clientId": "c-decline",
        "answers": { "seq": card["seq"], "value": { "kind": "secret", "given": false }},
    }});
    let answer = personal(&state, "team.personal_command", declined)
        .await
        .unwrap();
    assert_eq!(answer["reply"]["reply"], "posted", "{answer}");
    let settled = reason(secret(&state, None, give(&card, MARKER)).await);
    assert_eq!(settled, ("team_refused".into(), "settled".into()));
    let after = secret(&state, Some(300), lead_run()).await.unwrap();
    assert!(after.get("value").is_none(), "{after}");
}

/// No client asks for a secret or says one was given: only this backend
/// does, through `dure secret run` and the give.
#[tokio::test(flavor = "multi_thread")]
async fn a_clients_command_neither_asks_for_a_secret_nor_says_one_was_given() {
    let (_root, state) = setup().await;
    let card = asked(&state).await;
    let ask = json!({ "schemaVersion": 1, "agent": { "agentId": LEAD }, "command": {
        "do": "post", "conversation": card["conversation"], "body": "key?", "clientId": "c-ask",
        "ask": { "response": { "kind": "secret", "label": "Key", "name": "KEY",
                 "command": "./deploy.sh", "folder": "/work" }},
    }});
    let refused = personal(&state, "team.personal_command", ask)
        .await
        .unwrap();
    let by_dure = Refusal::InvalidAsk("by_dure_secret_run".into());
    assert_eq!(
        refused["refused"],
        serde_json::to_value(by_dure).unwrap(),
        "{refused}"
    );
    let given = json!({ "schemaVersion": 1, "command": {
        "do": "post", "conversation": card["conversation"], "body": "", "clientId": "c-given",
        "answers": { "seq": card["seq"], "value": { "kind": "secret", "given": true }},
    }});
    let refused = personal(&state, "team.personal_command", given)
        .await
        .unwrap();
    let by_dure = Refusal::InvalidAnswer("by_dure_secret_run".into());
    assert_eq!(
        refused["refused"],
        serde_json::to_value(by_dure).unwrap(),
        "{refused}"
    );
}

/// What a phone is answered.
async fn on_a_phone(state: &Arc<ServiceState>, operation: &'static str, body: Value) -> Value {
    let phones = Arc::new(personal_phones(state).await);
    let reading = move || phones.request(operation, body, Duration::from_secs(10), Asks::Reads);
    tokio::task::spawn_blocking(reading).await.unwrap().unwrap()
}

/// A phone gives no secret: of the card it reads that it is one and its
/// state (#3487), in the conversation and as it watches, and the desktop
/// the whole card. An alert carries the message's words alone.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_reads_of_a_secrets_card_only_that_it_is_one_and_its_state() {
    let (_root, state) = setup().await;
    let watch = |cursor: &Value| json!({ "schemaVersion": 1, "limit": 50, "cursor": cursor });
    let opened = json!({ "schemaVersion": 1, "limit": 50 });
    let before = on_a_phone(&state, "team.personal_watch", opened).await;
    let (_subscriber, mut events) = state.phone_hub.notices.join().unwrap();
    let card = asked(&state).await;
    let query = json!({
        "schemaVersion": 1,
        "query": { "read": "timeline", "conversation": card["conversation"], "range": "latest", "limit": 50 },
    });
    let phone = on_a_phone(&state, "team.personal_query", query).await;
    let on_phone = phone["answer"]["with"]["messages"].as_array().unwrap();
    let message = on_phone.iter().find(|it| it["seq"] == card["seq"]).unwrap();
    let left = json!({ "response": { "kind": "secret" }, "state": "open" });
    assert_eq!(message["ask"], left, "{message}");
    let body = message["body"].as_str().unwrap();
    assert!(body.starts_with("Asks for a password"), "{body}");

    let cursor = &before["answer"]["with"]["cursor"];
    let watched = on_a_phone(&state, "team.personal_watch", watch(cursor)).await;
    let told = watched["answer"]["with"]["events"].as_array().unwrap();
    let asks: Vec<_> = told.iter().filter_map(|event| event.get("ask")).collect();
    assert_eq!(asks, [&left], "{watched}");
    for held in ["npm token", "NPM_TOKEN", "npm publish", "/work/site"] {
        assert!(!phone.to_string().contains(held), "{phone}");
        assert!(!watched.to_string().contains(held), "{watched}");
    }

    let alert = events.recv().await.unwrap();
    assert_eq!(alert.text, body);
    let desktop = timeline(&state, &card["conversation"]).await;
    let message = desktop.iter().find(|it| it["seq"] == card["seq"]).unwrap();
    assert_eq!(message["ask"]["response"]["kind"], "secret");
}

/// This computer's own processes: the caller must still be the process
/// that connected, and the agent's session root one of its parents. An
/// agent without a terminal session of Hmux's has none.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "a process's parent isn't read yet (#1954)")]
async fn the_caller_is_the_process_that_connected_and_its_session_root_a_parent() {
    let (_root, state) = setup().await;
    state.phone_hub.secrets.test().parents = None;
    let own = exact_local_process_generation(std::process::id()).unwrap();
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let not_a_parent = child.id();
    let refused = ("team_refused".to_string(), "not_the_agent".to_string());
    let ask = |peer: Peer| {
        let state = Arc::clone(&state);
        async move { dispatch_secret(&state, Some(&peer), &lead_run()).await }
    };

    state.phone_hub.secrets.test().roots.insert(
        LEAD.into(),
        exact_local_process_generation(not_a_parent).unwrap(),
    );
    assert_eq!(reason(ask(Peer(own.clone())).await), refused);
    state
        .phone_hub
        .secrets
        .test()
        .roots
        .insert(LEAD.into(), own.clone());
    let asked = ask(Peer(own.clone())).await.unwrap();
    assert!(asked["asked"]["seq"].is_u64(), "{asked}");
    // Another process given the same ID later is not the one that connected.
    let reused = Peer(ProcessDescriptor {
        process_id: own.process_id,
        start_marker: format!("{}-earlier", own.start_marker),
    });
    assert_eq!(reason(ask(reused).await), refused);
    child.kill().unwrap();
    child.wait().unwrap();

    // Without a root a test gives, the launcher is asked, never a file: it
    // started no Host for this agent's session, as after a restart.
    state.phone_hub.secrets.test().roots.clear();
    let none = ("team_refused".to_string(), "started_before".to_string());
    assert_eq!(reason(ask(Peer(own)).await), none);
}

/// The root is the Host the runtime this backend ran started for the
/// lead's session, here this test process: a command it starts is the
/// lead's, read from the OS hop by hop. The other agent, whose session this
/// backend did not start, has no root at all.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "a process's parent isn't read yet (#1954)")]
async fn a_command_under_the_host_started_for_the_agents_session_is_the_agents() {
    use crate::workflow_launch::HmuxWorkflowSessionLauncher;
    use dure_session_runtime::workflow_launch::started_hosts::Generation;
    let launcher = HmuxWorkflowSessionLauncher::new("/nowhere/runtime".into(), "/nowhere".into());
    let lead_terminal = format!("terminal-{LEAD}");
    let generation = Generation::new("lead-workspace", "lead-session", "host", &lead_terminal);
    let host = exact_local_process_generation(std::process::id()).unwrap();
    launcher.started_hosts().started(generation.clone(), host);
    launcher.started_hosts().give(LEAD, &generation);
    let (_root, mut state) = backend().await;
    state.credential_aware_workflow_launcher = Arc::new(launcher);
    state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
    let state = Arc::new(state);
    seed_native_owner(&state, LEAD, "lead-session", "lead-workspace").await;
    seed_native_owner(&state, OTHER, "other-session", "other-workspace").await;
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let command = Peer(exact_local_process_generation(child.id()).unwrap());

    let asked = dispatch_secret(&state, Some(&command), &lead_run()).await;
    let other = run(OTHER, "NPM_TOKEN", "npm publish", "/work/site");
    let others = dispatch_secret(&state, Some(&command), &other).await;
    child.kill().unwrap();
    child.wait().unwrap();
    let asked = asked.unwrap();
    assert!(asked["asked"]["seq"].is_u64(), "{asked}");
    let none = ("team_refused".to_string(), "started_before".to_string());
    assert_eq!(reason(others), none);
}

/// The Chat names its agent. Its tool must still run under the Host of
/// the exact live relay, including after a verified backend handover.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "a caller's agent isn't known yet (#1954)")]
async fn a_chat_tool_needs_its_own_live_generation_and_started_host() {
    use super::agent_conversation_activity_tests::{host_chat_runtime, relay_of};
    use crate::workflow_launch::HmuxWorkflowSessionLauncher;
    use dure_session_runtime::workflow_launch::started_hosts::Generation;
    let (_root, mut state) = backend().await;
    state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
    let (chat, _) = super::child_result_delivery_tests::chat_agent(
        &state,
        LEAD,
        "Chat",
        "chat-conversation",
        "chat-interaction",
    )
    .await;
    let relay = relay_of(&chat.binding);
    let unavailable = ("team_refused".to_string(), "started_before".to_string());
    let host = exact_local_process_generation(std::process::id()).unwrap();
    let tool = Peer(host.clone());
    let launcher =
        || HmuxWorkflowSessionLauncher::new("/nowhere/runtime".into(), "/nowhere".into());
    let before = launcher();
    let generation = Generation::of(&relay);
    before.started_hosts().started(generation.clone(), host);
    before.started_hosts().give(LEAD, &generation);
    state.credential_aware_workflow_launcher = Arc::new(before.clone());
    let mut runtime = HostingChatRuntime {
        session: relay.clone(),
        binding: chat.binding,
        recorded_relay: Some(relay.session_id.clone()),
        activity: ProviderActivity::Unreported,
    };
    let request = lead_run();

    runtime.session.terminal_epoch.push_str("-next");
    host_chat_runtime(&mut state, runtime.clone());
    assert_eq!(
        reason(dispatch_secret(&state, Some(&tool), &request).await),
        unavailable
    );
    runtime.session = relay;
    host_chat_runtime(&mut state, runtime.clone());
    let card = dispatch_secret(&state, Some(&tool), &request)
        .await
        .unwrap()["asked"]
        .clone();
    assert!(card["seq"].is_u64());
    let after = launcher();
    state.credential_aware_workflow_launcher = Arc::new(after.clone());
    assert_eq!(
        reason(dispatch_secret(&state, Some(&tool), &request).await),
        unavailable
    );
    assert_eq!(
        after
            .started_hosts()
            .take_carried(before.started_hosts().to_carry()),
        1
    );
    secret(&state, None, give(&card, MARKER)).await.unwrap();
    let fetched = dispatch_secret(&state, Some(&tool), &request)
        .await
        .unwrap();
    assert!(fetched["value"] == MARKER);
    runtime.binding.runtime.provider_epoch.push_str("-next");
    host_chat_runtime(&mut state, runtime);
    assert_eq!(
        reason(dispatch_secret(&state, Some(&tool), &request).await),
        unavailable
    );
}

/// After an update, the new backend has the Host the old one started for
/// the lead's session, here this test process, as the old one's answer to
/// `backend.shutdown` carried it: the value given for the lead's command
/// reaches it with no restart of the lead's terminal.
#[tokio::test(flavor = "multi_thread")]
async fn a_value_given_after_an_update_reaches_the_agent_without_a_terminal_restart() {
    use crate::replacement::handover::{self, test_support};
    if !test_support::exact_peers() {
        return;
    }
    use crate::workflow_launch::{
        CredentialAwareWorkflowSessionLauncher as _, HmuxWorkflowSessionLauncher,
    };
    use dure_session_runtime::workflow_launch::started_hosts::Generation;
    let before = HmuxWorkflowSessionLauncher::new("/nowhere/runtime".into(), "/nowhere".into());
    let lead_terminal = format!("terminal-{LEAD}");
    let generation = Generation::new("lead-workspace", "lead-session", "host", &lead_terminal);
    let host = exact_local_process_generation(std::process::id()).unwrap();
    before.started_hosts().started(generation.clone(), host);
    before.started_hosts().give(LEAD, &generation);
    let (root, mut state) = backend().await;
    let socket = crate::fixture_stream::endpoint(root.path(), "before-the-update.sock");
    let stopping = json!({
        "schemaVersion": 1,
        "status": "stopping",
        "startedHosts": before.started_hosts_to_carry(),
    });
    let served = test_support::answering(&socket, stopping);

    let replaced = test_support::served_here(root.path(), &socket);
    let proven = handover::prove(&socket, &replaced, &std::env::current_exe().unwrap()).await;
    let (answer, from_proven) = handover::exchange(&socket, "{}\n", proven.as_ref(), 128 * 1024)
        .await
        .unwrap();
    served.abort();
    assert!(from_proven);
    let after = HmuxWorkflowSessionLauncher::new("/nowhere/runtime".into(), "/nowhere".into());
    assert_eq!(after.take_carried_hosts(handover::hosts_in(&answer)), 1);
    state.credential_aware_workflow_launcher = Arc::new(after);
    state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
    let state = Arc::new(state);
    seed_native_owner(&state, LEAD, "lead-session", "lead-workspace").await;
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let command = Peer(exact_local_process_generation(child.id()).unwrap());

    let asked = dispatch_secret(&state, Some(&command), &lead_run()).await;
    let card = asked.unwrap()["asked"].clone();
    let given = dispatch_secret(&state, None, &give(&card, MARKER)).await;
    let served = dispatch_secret(&state, Some(&command), &lead_run()).await;
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(given.unwrap()["given"]["state"], "held");
    assert!(served.unwrap()["value"] == MARKER);
}

/// Dure's Work screen draws the card (#2843 PR 2b), so this build
/// advertises `team.personal_secret` and serves it over its socket: to a
/// caller that is no agent's own command, it still hands nothing and asks
/// nothing.
#[cfg(not(windows))]
#[tokio::test(flavor = "multi_thread")]
async fn this_build_serves_secrets_and_to_an_agents_own_command_alone() {
    // The app sends it on a connection of its own, as this socket serves it.
    assert!(dure_backend_client::served_alone(OPERATION));
    let (_root, state) = setup().await;
    let request = test_request(&state, OPERATION, &[], lead_run());
    let answer = exchange_over_test_connection(Arc::clone(&state), &request).await;
    let answer: Value = serde_json::from_slice(&answer).unwrap();
    let listed = answer["backend"]["capabilities"].as_array().unwrap();
    assert!(
        listed
            .iter()
            .any(|capability| capability == personal_secret::CAPABILITY),
        "{answer}"
    );
    assert!(
        listed
            .iter()
            .any(|cap| cap == personal_secret::RELEASE_ONCE)
    );
    assert_eq!(answer["error"]["code"], "team_refused", "{answer}");
    assert_eq!(
        answer["error"]["details"]["reasonCode"], "not_the_agent",
        "{answer}"
    );
    assert_eq!(recent_dms(&state).await, json!([]), "nothing was asked");
}

/// A Chat agent of the person's to remove: its session root is the made-up
/// 700, and 800 a command below it.
const GONE: &str = "removed-agent";

async fn agent_to_remove(
    state: &ServiceState,
) -> super::child_result_delivery_tests::ChatConversation {
    let (chat, _) = super::child_result_delivery_tests::chat_agent(
        state,
        GONE,
        "Removed agent",
        "removed-conversation",
        "removed-interaction",
    )
    .await;
    let mut computer = state.phone_hub.secrets.test();
    computer.roots.insert(GONE.to_string(), made_up(700).0);
    let parents = computer.parents.get_or_insert_with(HashMap::new);
    parents.extend([(800, 700), (700, 1)]);
    chat
}

async fn ask_state(state: &ServiceState, card: &Value) -> Value {
    let messages = timeline(state, &card["conversation"]).await;
    let message = messages.iter().find(|it| it["seq"] == card["seq"]).unwrap();
    message["ask"]["state"].clone()
}

async fn held_in(state: &ServiceState, card: &Value) -> Value {
    let held = json!({ "schemaVersion": 1, "held": { "conversation": card["conversation"] }});
    secret(state, None, held).await.unwrap()["cards"].clone()
}

/// The agent to remove asks in words, beside its cards.
async fn ask_day(state: &ServiceState, conversation: &Value) -> Value {
    let question = json!({ "schemaVersion": 1, "agent": { "agentId": GONE }, "command": {
        "do": "post", "conversation": conversation, "body": "Which day?", "clientId": "c-day",
        "ask": { "response": { "kind": "fields", "fields": [{ "id": "1", "label": "Day" }] }},
    }});
    let posted = personal(state, "team.personal_command", question)
        .await
        .unwrap();
    let day = json!({ "conversation": conversation, "seq": posted["reply"]["seq"] });
    assert_eq!(ask_state(state, &day).await, "open", "{posted}");
    day
}

/// Stops the agent to remove, which withdraws nothing, as it can run again,
/// and removes it as the store keeps it, without the step that withdraws:
/// as when its removal finished while this backend did not host.
async fn removed_leaving_open(
    state: &ServiceState,
    chat: &super::child_result_delivery_tests::ChatConversation,
    asked: &[&Value],
) {
    let close = chat.stop(state).await;
    let stopped = state
        .store
        .agent_runtime_close(&close)
        .await
        .unwrap()
        .unwrap();
    crate::agent_runtime_close_apply::drive_locked(state, &stopped)
        .await
        .unwrap();
    let plan = dure_app::AgentRuntimeRemovalPlanV1 {
        checkout: None,
        managed_roots: Vec::new(),
    };
    state
        .store
        .admit_agent_runtime_removal(&stopped.intent, &plan)
        .await
        .unwrap();
    for asked in asked {
        assert_eq!(ask_state(state, asked).await, "open");
    }
}

/// An agent removed has its open questions withdrawn at once, as it would
/// withdraw them: it never reads an answer, and no command of it can fetch
/// a value any more, so none is given; a value held for it is taken back.
/// Another agent's card stays open.
#[tokio::test(flavor = "multi_thread")]
async fn a_removed_agents_questions_are_withdrawn_and_its_value_taken_back() {
    let (_root, state) = setup().await;
    let chat = agent_to_remove(&state).await;
    let gone = |name: &str| run(GONE, name, "npm publish", "/work/site");
    let given = secret(&state, Some(800), gone("NPM_TOKEN")).await.unwrap()["asked"].clone();
    secret(&state, None, give(&given, MARKER)).await.unwrap();
    let open = secret(&state, Some(800), gone("DEPLOY_KEY")).await.unwrap()["asked"].clone();
    assert_eq!(ask_state(&state, &open).await, "open");
    let day = ask_day(&state, &open["conversation"]).await;
    let lead = asked(&state).await;

    chat.stop(&state).await;
    let body = crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: chat.binding.agent_id.clone(),
    };
    crate::agent_runtime_remove_apply::apply(&state, "remove-gone", body)
        .await
        .unwrap();

    assert_eq!(ask_state(&state, &open).await, "withdrawn");
    assert_eq!(ask_state(&state, &day).await, "withdrawn");
    assert_eq!(ask_state(&state, &given).await, "answered");
    let settled = reason(secret(&state, None, give(&open, MARKER)).await);
    assert_eq!(settled, ("team_refused".into(), "settled".into()));
    let cards = held_in(&state, &given).await;
    assert_eq!(cards.as_array().unwrap().len(), 1, "{cards}");
    assert_eq!(cards[0]["seq"], given["seq"], "{cards}");
    assert_eq!(cards[0]["state"], "taken_back", "{cards}");
    assert_eq!(ask_state(&state, &lead).await, "open");
}

/// A card its agent's removal left open takes no value: the give withdraws
/// it.
#[tokio::test(flavor = "multi_thread")]
async fn a_give_to_a_removed_agents_card_left_open_withdraws_it() {
    let (_root, state) = setup().await;
    let chat = agent_to_remove(&state).await;
    let card = secret(
        &state,
        Some(800),
        run(GONE, "NPM_TOKEN", "npm publish", "/work/site"),
    )
    .await
    .unwrap()["asked"]
        .clone();
    removed_leaving_open(&state, &chat, &[&card]).await;

    let settled = reason(secret(&state, None, give(&card, MARKER)).await);
    assert_eq!(settled, ("team_refused".into(), "settled".into()));
    assert_eq!(ask_state(&state, &card).await, "withdrawn");
    assert_eq!(held_in(&state, &card).await, json!([]));
}

/// What a removal left open is withdrawn as hosting begins, at the route's
/// first pass, a question in words as a card. Another agent's card stays
/// open.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_removal_left_open_is_withdrawn_as_hosting_begins() {
    use crate::phone_hub::personal_route::{Route, Runtimes, pass};
    let (_root, state) = setup().await;
    let chat = agent_to_remove(&state).await;
    let card = secret(
        &state,
        Some(800),
        run(GONE, "NPM_TOKEN", "npm publish", "/work/site"),
    )
    .await
    .unwrap()["asked"]
        .clone();
    let day = ask_day(&state, &card["conversation"]).await;
    let lead = asked(&state).await;
    removed_leaving_open(&state, &chat, &[&card, &day]).await;

    let opened = crate::phone_hub::personal_ops::opened_at_home(&state).await;
    pass(&state, &opened, &mut Route::default(), &Runtimes)
        .await
        .unwrap();
    assert_eq!(ask_state(&state, &card).await, "withdrawn");
    assert_eq!(ask_state(&state, &day).await, "withdrawn");
    assert_eq!(ask_state(&state, &lead).await, "open");
}

/// A successor inherits nothing (the Dure lead's read of #3604): `dure runs
/// resume` of a removed agent's provider conversation starts a new Agent on
/// it, under the same name. That Agent finds no value held and no card of
/// the removed one open, its own run asks it afresh in its own conversation,
/// and the old cards' ids give and fetch nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_agent_on_a_removed_agents_conversation_inherits_nothing() {
    const NEXT: &str = "successor-agent";
    let (_root, state) = setup().await;
    let chat = agent_to_remove(&state).await;
    let gone = |name: &str| run(GONE, name, "npm publish", "/work/site");
    let given = secret(&state, Some(800), gone("NPM_TOKEN")).await.unwrap()["asked"].clone();
    secret(&state, None, give(&given, MARKER)).await.unwrap();
    let open = secret(&state, Some(800), gone("DEPLOY_KEY")).await.unwrap()["asked"].clone();
    chat.stop(&state).await;
    let body = crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: chat.binding.agent_id.clone(),
    };
    crate::agent_runtime_remove_apply::apply(&state, "remove-gone", body)
        .await
        .unwrap();

    super::child_result_delivery_tests::chat_agent(
        &state,
        NEXT,
        "Removed agent",
        "removed-conversation",
        "successor-interaction",
    )
    .await;
    {
        let mut computer = state.phone_hub.secrets.test();
        computer.roots.insert(NEXT.to_string(), made_up(900).0);
        let parents = computer.parents.get_or_insert_with(HashMap::new);
        parents.extend([(1000, 900), (900, 1)]);
    }

    // Nothing of the removed agent is held or open.
    let cards = held_in(&state, &given).await;
    assert_eq!(cards.as_array().unwrap().len(), 1, "{cards}");
    assert_eq!(cards[0]["state"], "taken_back", "{cards}");
    assert_eq!(ask_state(&state, &given).await, "answered");
    assert_eq!(ask_state(&state, &open).await, "withdrawn");
    // The same run asks the person again, in the new Agent's conversation.
    let next = run(NEXT, "NPM_TOKEN", "npm publish", "/work/site");
    let answer = secret(&state, Some(1000), next).await.unwrap();
    assert!(answer.get("value").is_none(), "{answer}");
    let fresh = answer["asked"].clone();
    assert!(fresh["seq"].is_u64(), "{answer}");
    assert_ne!(fresh["conversation"], given["conversation"], "{answer}");
    assert_eq!(held_in(&state, &fresh).await, json!([]));
    // The old cards' ids: no give, and the new Agent ends nothing there.
    let refused = |why: &str| ("team_refused".to_owned(), why.to_owned());
    let again = reason(secret(&state, None, give(&given, MARKER)).await);
    assert_eq!(again, refused("given_already"));
    let closed = reason(secret(&state, None, give(&open, MARKER)).await);
    assert_eq!(closed, refused("settled"));
    for card in [&given, &open] {
        let used = json!({ "schemaVersion": 1, "used": {
            "agent": { "agentId": NEXT }, "conversation": card["conversation"], "seq": card["seq"],
        }});
        let ended = secret(&state, Some(1000), used).await.unwrap();
        assert_eq!(ended["used"], false, "{ended}");
    }
    assert_eq!(held_in(&state, &given).await[0]["state"], "taken_back");
}

#[cfg(not(windows))]
async fn recent_dms(state: &ServiceState) -> Value {
    let body = json!({
        "schemaVersion": 1,
        "query": { "read": "recent", "kinds": ["dm"], "limit": 50 },
    });
    let answered = personal(state, "team.personal_query", body).await.unwrap();
    answered["answer"]["with"]["items"].clone()
}

/// The backend being replaced, once it has answered with its agents' Hosts,
/// keeps the connection until the one replacing it has read them and closed
/// it, and stops then: that one checks then who answered (#2843).
#[tokio::test]
async fn a_replaced_backend_holds_its_answer_with_hosts_until_it_is_read() {
    use crate::replacement::handover::{self, test_support};
    use crate::workflow_launch::HmuxWorkflowSessionLauncher;
    use dure_session_runtime::workflow_launch::started_hosts::Generation;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let (root, mut state) = backend().await;
    let launcher = HmuxWorkflowSessionLauncher::new("/nowhere/runtime".into(), "/nowhere".into());
    let generation = Generation::new("lead-workspace", "lead-session", "host", "terminal-lead");
    let host = exact_local_process_generation(std::process::id()).unwrap();
    launcher.started_hosts().started(generation.clone(), host);
    launcher.started_hosts().give(LEAD, &generation);
    state.credential_aware_workflow_launcher = Arc::new(launcher);
    // What the one replacing it was started for.
    let identity = test_support::served_here(
        root.path(),
        &crate::fixture_stream::endpoint(root.path(), "unused.sock"),
    );
    let target = BackendShutdownTarget {
        generation: "local-v1-22222222222222222222222222222222".into(),
        build_id: control_plane_build_id().into(),
        control_plane_identity: identity.control_plane_identity.unwrap(),
        hmux_identity: state.hmux_identity.clone(),
    };
    let intent = PersistedReplacementIntent {
        schema_version: 1,
        kind: REPLACEMENT_INTENT_KIND.into(),
        source: PersistedReplacementSource {
            generation: state.descriptor.generation.clone(),
            build_id: state.descriptor.build_id.clone(),
            hmux_identity: Some(state.hmux_identity.clone()),
        },
        target: target.clone(),
        created_at_ms: 1,
    };
    let durable = state.canonical_descriptor_path.parent().unwrap();
    let intents = durable.join("replacement-intents");
    dure_private_files::create_private_folders(&intents).unwrap();
    let path = intents.join(format!("{}.json", state.descriptor.generation));
    crate::fixture_files::write_private(&path, serde_json::to_vec(&intent).unwrap());
    let state = Arc::new(state);
    let (mut client, server) = crate::fixture_stream::pair().await;
    let handled = tokio::spawn(handle_connection(Arc::clone(&state), server.into()));
    let body = json!({ "schemaVersion": 2, "mode": "replace", "target": target });
    let line = crate::replacement::request_line(
        &state.descriptor.generation,
        "finish-replacement",
        "backend.shutdown",
        &body,
    );

    client.write_all(line.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    client.read_to_end(&mut answer).await.unwrap();
    assert_eq!(
        handover::hosts_in(&answer).len(),
        1,
        "{}",
        String::from_utf8_lossy(&answer)
    );
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    // On Windows the answer's end is only read once the pipe was closed.
    #[cfg(unix)]
    assert!(!handled.is_finished());
    drop(client);
    handled.await.unwrap().unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(1), state.shutdown.notified())
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn secret_alert_names_the_card_but_its_notice_has_no_words() {
    let (_root, mut state) = backend().await;
    let alert = state.phone_hub.message_reader().await;
    seed_native_owner(&state, LEAD, "lead-session", "lead-workspace").await;
    computer(&state);
    let card = asked(&state).await;
    let (event, answer) = alert().await;
    assert_eq!(event["kind"], "message");
    assert_eq!(event["sessionId"], "lead-session");
    assert_eq!(
        event["notice"],
        format!("{}:{}", card["conversation"].as_str().unwrap(), card["seq"])
    );
    assert_eq!(answer, dure_hub_protocol::notice::HubNoticeAnswer::gone());

    let give = until::answer(&card, NOW_MS + 1000);
    until::request(&state, &give).await.unwrap();
    later(&state, 1001);
    let next = asked(&state).await;
    assert_ne!(next["seq"], card["seq"]);
    let (event, answer) = alert().await;
    assert_eq!(
        event["notice"],
        format!("{}:{}", next["conversation"].as_str().unwrap(), next["seq"])
    );
    assert_eq!(answer, dure_hub_protocol::notice::HubNoticeAnswer::gone());
}

#[tokio::test(flavor = "multi_thread")]
async fn secret_alert_reply_is_refused_without_writing_its_words() {
    use dure_app::AgentQueuedTurnStore as _;
    use dure_hub_protocol::personal::{PersonalCommand, PersonalFailure, PersonalOutcome};
    use dure_phone_hub::permission::PhonePermission;
    use dure_phone_hub::personal::answer_command;

    fn check_files(path: &Path, marker: &[u8]) {
        for entry in fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                check_files(&entry.path(), marker);
            } else if kind.is_file()
                // Locked on Windows: SQLite's index of the other files, and the
                // file only one hub holds. Neither has words in it.
                && !(cfg!(windows)
                    && ["-shm", ".lock"]
                        .iter()
                        .any(|end| entry.path().to_string_lossy().ends_with(end)))
            {
                let bytes = fs::read(entry.path())
                    .unwrap_or_else(|error| panic!("{}: {error}", entry.path().display()));
                assert!(!bytes.windows(marker.len()).any(|part| part == marker));
            }
        }
    }

    let (root, state) = setup().await;
    let card = asked(&state).await;
    let seq = card["seq"].as_u64().unwrap();
    let mut random = [0; 8];
    getrandom::fill(&mut random).unwrap();
    let marker = format!("marker-{}", u64::from_ne_bytes(random));
    let send = async |target: u64, read_through: u64, body: String| {
        let post = PersonalCommand::Post {
            conversation: card["conversation"].as_str().unwrap().to_string(),
            body,
            client_id: format!("alert-{target}-123"),
            read_through: Some(read_through),
            attachments: vec![],
            answers: None,
        };
        let phones = personal_phones(&state).await;
        let (answer, logs) = tokio::task::spawn_blocking(move || {
            let _ = crate::backend_log::take_recorded();
            let answer = answer_command(Ok(&phones), Ok(post), &PhonePermission::always());
            (answer.outcome, crate::backend_log::take_recorded())
        })
        .await
        .unwrap();
        assert!(!format!("{logs:?}").contains(&marker));
        answer
    };
    let refused = async |through| {
        let before = timeline(&state, &card["conversation"]).await;
        let answer = send(seq, through, marker.clone()).await;
        assert!(timeline(&state, &card["conversation"]).await == before);
        assert!(
            state
                .store
                .agents_with_queued_turns()
                .await
                .unwrap()
                .is_empty()
        );
        check_files(root.path(), marker.as_bytes());
        assert!(matches!(
            answer,
            PersonalOutcome::Failed(PersonalFailure::InvalidRequest)
        ));
    };
    refused(seq).await;

    // A retry still names the card after it is settled and the read cursor has moved.
    let decline = json!({ "schemaVersion": 1, "command": {
        "do": "post", "conversation": card["conversation"], "body": "", "clientId": "c-decline",
        "answers": { "seq": seq, "value": { "kind": "secret", "given": false }},
    }});
    let declined = personal(&state, "team.personal_command", decline)
        .await
        .unwrap();
    refused(declined["reply"]["seq"].as_u64().unwrap()).await;

    // The same phone can still answer another alert in the same conversation.
    let ordinary = json!({ "schemaVersion": 1, "agent": { "agentId": LEAD }, "command": {
        "do": "post", "conversation": card["conversation"], "body": "Which day?", "clientId": "c-day",
    }});
    let posted = personal(&state, "team.personal_command", ordinary)
        .await
        .unwrap();
    let day = posted["reply"]["seq"].as_u64().unwrap();
    let reply = send(day, day, "Monday".into()).await;
    assert!(
        matches!(reply, PersonalOutcome::Result(result) if result["reply"]["reply"] == "posted")
    );
}

mod kept;
mod offers;
#[cfg(not(windows))] // `served()`: no phone is offered it there.
mod phones;
mod timed_offers;
mod until;
