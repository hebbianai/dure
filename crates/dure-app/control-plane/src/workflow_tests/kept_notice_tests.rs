//! What an agent says to the person is kept (#2651): `dure notify` from one
//! of this backend's agents becomes its message in their direct
//! conversation, on any backend, with or without a phone or an app, and the
//! person answers there.

use std::sync::Weak;

use dure_team::conversation::beginning;

use super::child_result_delivery_tests::{ChatConversation, chat_coordinator};
use super::dispatch_stop_tests::run_git;
use super::native_session_lookup_tests::{seed_native_agent, seed_native_owner};
use super::*;
use crate::phone_hub::notices::{self, Notices};

const LEAD: &str = "lead-agent";
const WORKSPACE: &str = "lead-workspace";

/// A backend whose notices are on, as every build's are, not hosting yet.
pub(super) async fn backend() -> (TempDir, ServiceState) {
    let (root, mut state) = goal_runtime_fixture().await;
    state.phone_hub.notices = Notices::new(root.path(), true);
    // A notice waits for its receipts in one request slot while the receipts
    // come in others, as on a running backend.
    state.request_slots = Arc::new(Semaphore::new(crate::MAX_ACTIVE_REQUESTS));
    (root, state)
}

/// A backend that hosts its personal workspace, as each does.
pub(super) async fn hosting() -> (TempDir, Arc<ServiceState>) {
    let (root, state) = backend().await;
    state.phone_hub.host(Weak::new()).await.unwrap();
    (root, Arc::new(state))
}

pub(super) async fn notify(state: &Arc<ServiceState>, body: Value) -> Value {
    request_over_test_connection(Arc::clone(state), notices::NOTIFY, "phone_hub.v1", body).await
}

fn from(agent: &str, text: &str) -> Value {
    json!({ "schemaVersion": 1, "text": text, "sender": { "agentId": agent } })
}

/// What a question asks, with two choices.
fn choice() -> Value {
    json!({
        "response": {
            "kind": "select",
            "options": [{ "id": "1", "label": "Start fresh" }, { "id": "2", "label": "Keep going" }],
            "minSelections": 1,
            "maxSelections": 1,
        },
    })
}

/// `text` as a question from `agent`, on a card with [`choice`].
pub(super) fn asking(agent: &str, text: &str) -> Value {
    let mut asking = from(agent, text);
    asking["ask"] = choice();
    asking
}

/// Today's count of this computer's notices, as another process of this
/// home would have written it.
pub(super) fn put_day_count(root: &Path, count: u32) {
    let today = chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now())
        .date_naive()
        .to_string();
    let day = json!({ "version": 1, "date": today, "count": count });
    crate::private_record::write(&root.join(notices::DAY_FILE), &day).unwrap();
}

/// One of the personal workspace's operations, as a client sends it.
pub(super) async fn personal(
    state: &ServiceState,
    operation: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, operation, "", Value::Null);
    wire.operation = operation.into();
    wire.expected.required_capabilities = vec!["team.v1".into()];
    wire.body = body;
    dispatch(state, &wire).await
}

pub(super) async fn recent(state: &ServiceState) -> Value {
    let body = json!({
        "schemaVersion": 1,
        "query": { "read": "recent", "kinds": ["dm"], "limit": 50 },
    });
    let answered = personal(state, "team.personal_query", body).await.unwrap();
    assert_eq!(answered["answer"]["answer"], "recent", "{answered}");
    answered["answer"]["with"].clone()
}

pub(super) async fn timeline(state: &ServiceState, conversation: &Value) -> Vec<Value> {
    let body = json!({
        "schemaVersion": 1,
        "query": { "read": "timeline", "conversation": conversation, "range": "latest", "limit": 50 },
    });
    let answered = personal(state, "team.personal_query", body).await.unwrap();
    answered["answer"]["with"]["messages"]
        .as_array()
        .unwrap()
        .clone()
}

fn code(result: Result<Value, BackendDispatchError>) -> String {
    backend_error_body(result.unwrap_err())["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Until `reached`, giving the hub several of its paces on a loaded machine.
async fn until(what: &str, mut reached: impl AsyncFnMut() -> bool) {
    for _ in 0..1200 {
        if reached().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never: {what}");
}

/// The lead's first check on #2651: a backend on a server, with no phone
/// paired and no app connected, hosts its personal workspace by itself and
/// keeps what its agent says. Its switch stays off, as nobody turned it on.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn a_server_with_no_phone_and_no_app_keeps_what_its_agent_says() {
    let (_root, state) = backend().await;
    let state = Arc::new(state);
    let hub = tokio::spawn(crate::phone_hub::host_when_active(Arc::clone(&state)));
    until("the backend hosts", async || {
        state.phone_hub.kept_layout().await.is_some()
    })
    .await;
    seed_native_owner(&state, LEAD, "lead-session", WORKSPACE).await;
    let long = "word ".repeat(1_000).trim_end().to_string();

    let answer = notify(&state, from(LEAD, &long)).await;
    let result = &answer["result"];
    assert_eq!(result["status"], "kept", "{answer}");
    assert_eq!(result["alerted"], false, "{answer}");
    assert_eq!(
        result["desktop"],
        json!({ "status": "not_sent", "reason": "no_app" })
    );
    assert_eq!(
        result["phone"],
        json!({ "status": "not_sent", "reason": "no_phone" })
    );
    let kept = result["kept"].clone();
    assert_eq!(kept["seq"], 1, "{answer}");
    let conversation = kept["conversation"].clone();
    assert_eq!(
        result["notice"],
        format!("{}:1", conversation.as_str().unwrap())
    );

    let page = recent(&state).await;
    assert_eq!(page["organizationId"], kept["organizationId"], "{page}");
    assert_eq!(page["kinds"], json!(["dm"]));
    let row = &page["items"][0];
    assert_eq!(row["conversation"], conversation, "{page}");
    assert_eq!(row["kind"], "dm");
    assert_eq!(
        row["with"],
        json!([{
            "principal": row["with"][0]["principal"],
            "kind": "agent",
            "agentId": LEAD,
            "name": LEAD,
            "here": true,
            "provider": "claude",
            "project": "Lookup",
        }]),
        "{page}"
    );
    assert_eq!(row["newest"]["seq"], 1);
    assert_eq!(row["newest"]["text"], beginning(&long, 280));
    assert_eq!(row["newest"]["files"], 0);
    assert_eq!(row["unread"], 1);
    assert_eq!(row["lastReadSeq"], 0);
    let messages = timeline(&state, &conversation).await;
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["body"], long.as_str(), "kept whole");

    let status = personal(&state, "team.status", json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    let personal_status = &status["personal"];
    assert_eq!(personal_status["on"], false, "{status}");
    assert_eq!(personal_status["organizationId"], kept["organizationId"]);
    let features = personal_status["features"].as_array().unwrap();
    for feature in ["kept_notices.v1", "conversations.recent.v1"] {
        assert!(features.contains(&json!(feature)), "{status}");
    }

    state.phone_hub.close();
    hub.await.unwrap();
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn a_late_older_desktop_read_does_not_release_a_held_push() {
    let (_root, state) = hosting().await;
    seed_native_owner(&state, LEAD, "lead-session", WORKSPACE).await;
    let first = notify(&state, from(LEAD, "Starting")).await;
    let second = notify(&state, from(LEAD, "Done")).await;
    let conversation = &second["result"]["kept"]["conversation"];
    assert_eq!(first["result"]["kept"]["conversation"], *conversation);
    assert_eq!(second["result"]["kept"]["seq"], 2);

    // A second window's mark for the first message arrives last.
    for seq in [2, 1] {
        let body = json!({
            "schemaVersion": 1,
            "command": { "do": "mark_read", "conversation": conversation, "seq": seq },
        });
        let read = personal(&state, "team.personal_command", body)
            .await
            .unwrap();
        assert_eq!(read["reply"]["reply"], "done");
    }
    assert_eq!(recent(&state).await["items"][0]["unread"], 0);
    let notices = &state.phone_hub.notices;
    notices.hold_phones_for(Duration::ZERO);
    let id = serde_json::from_value(conversation.clone()).unwrap();
    assert!(
        !notices.hold_a_push(&id, 2).await,
        "already read on desktop"
    );
}

/// This computer's pace and day hold back only the alert: past them an
/// agent's notice is kept all the same, and the agent is told. The sender's
/// own budget still refuses, with nothing kept.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn past_this_computers_limits_an_agents_notice_is_kept_without_an_alert() {
    let (root, state) = hosting().await;
    let agents = ["agent-one", "agent-two", "agent-three"];
    for agent in agents.into_iter().chain(["agent-four"]) {
        seed_native_owner(&state, agent, &format!("{agent}-session"), WORKSPACE).await;
    }
    // Three each, nine in all: past the five of this computer's six at once
    // that notices which ask nothing may be.
    let mut answers = Vec::new();
    for round in 0..3 {
        for agent in agents {
            let answer = notify(&state, from(agent, &format!("{agent} {round}"))).await;
            answers.push(answer["result"].clone());
        }
    }
    for (index, result) in answers.iter().enumerate() {
        assert_eq!(result["status"], "kept", "{index}: {result}");
        assert_eq!(result["alerted"], false, "{index}: {result}");
        assert!(result["kept"]["seq"].is_u64(), "{index}: {result}");
        let reason = if index < 5 {
            "no_app"
        } else {
            "computer_limit"
        };
        assert_eq!(result["desktop"]["reason"], reason, "{index}: {result}");
    }
    assert_eq!(
        answers[8]["phone"],
        json!({ "status": "not_sent", "reason": "computer_limit" })
    );
    // Which limit, shared by every sender here, and for how long (#3151).
    let limit = &answers[8]["computerLimit"];
    assert_eq!(limit["limit"], "pace", "{limit}");
    assert_eq!(limit["most"], 5, "{limit}");
    assert_eq!(limit["forQuestions"], 1, "{limit}");
    assert!(limit["againInMs"].as_u64().unwrap() > 0, "{limit}");
    assert_eq!(answers[4].get("computerLimit"), None, "{}", answers[4]);
    let day = std::fs::read_to_string(root.path().join(notices::DAY_FILE)).unwrap();
    assert!(day.contains("\"count\":5"), "{day}");

    // The sixth is kept for a question (#3229): one alerts, and the next
    // finds the whole six spent.
    let asked = notify(&state, asking("agent-four", "Which way?")).await;
    let result = &asked["result"];
    assert_eq!(result["status"], "kept", "{asked}");
    assert_eq!(result["desktop"]["reason"], "no_app", "{asked}");
    assert_eq!(result.get("computerLimit"), None, "{asked}");
    let again = notify(&state, asking("agent-four", "And then?")).await;
    let limit = &again["result"]["computerLimit"];
    assert_eq!(limit["limit"], "pace", "{again}");
    assert_eq!(limit["most"], 6, "{again}");
    assert_eq!(limit.get("forQuestions"), None, "{again}");
    let day = std::fs::read_to_string(root.path().join(notices::DAY_FILE)).unwrap();
    assert!(day.contains("\"count\":6"), "{day}");

    let spent = notify(&state, from("agent-one", "a fourth")).await;
    let result = &spent["result"];
    assert_eq!(result["status"], "rate_limited", "{spent}");
    assert_eq!(result["kept"], Value::Null);
    assert_eq!(result["notKept"], "rate_limited");
    assert!(result["retryAfterMs"].as_u64().unwrap() > 0);
    let page = recent(&state).await;
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 4, "{page}");
    let mut unread: Vec<_> = items.iter().map(|item| item["unread"].as_u64()).collect();
    unread.sort_unstable();
    assert_eq!(unread, [Some(2), Some(3), Some(3), Some(3)], "{page}");
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn the_first_notice_past_the_day_alerts_once_for_work_and_the_next_sender_joins_the_summary()
{
    let (root, state) = backend().await;
    let state = Arc::new(state);
    state.phone_hub.host(Arc::downgrade(&state)).await.unwrap();
    for agent in [LEAD, "agent-two"] {
        seed_native_owner(&state, agent, &format!("{agent}-session"), WORKSPACE).await;
    }
    // One short of the day's share for notices that ask nothing.
    let plain_day = notices::DAY_LIMIT - notices::Reserve::FOR_QUESTIONS.day;
    put_day_count(root.path(), plain_day - 1);
    let last = notify(&state, from(LEAD, "Starting")).await;
    assert_eq!(last["result"].get("summary"), None);
    let (subscriber, mut events) = state.phone_hub.notices.join().unwrap();
    let app = tokio::spawn({
        let state = Arc::clone(&state);
        async move {
            let event = events.recv().await.unwrap();
            let receipt = json!({
                "schemaVersion": 1,
                "notice": event.id,
                "subscriber": subscriber,
                "desktop": { "status": "shown" },
            });
            request_over_test_connection(state, notices::RECEIPT, "phone_hub.v1", receipt).await;
            (event, events)
        }
    });
    let first = notify(&state, from(LEAD, "Ready for review")).await;
    let sent = &first["result"];
    assert_eq!(sent["alerted"], true, "{first}");
    assert_eq!(sent["kept"]["seq"], 2);
    assert_eq!(sent["summary"]["count"], 1);
    assert_eq!(sent["summary"]["pending"], false);
    let (event, mut events) = app.await.unwrap();
    assert_eq!(event.text, "1 new message in Work");
    assert_eq!(event.summary_count, Some(1));
    assert_eq!(sent["shown"], event.text);
    assert_eq!(sent["kept"], event.kept.unwrap().json());
    assert_eq!(sent["notice"], event.id);
    assert_eq!(event.sender.unwrap().agent_id.as_str(), LEAD);

    let second = notify(&state, from("agent-two", "Tests passed")).await;
    let held = &second["result"];
    assert_eq!(held["status"], "kept", "{second}");
    assert_eq!(held["desktop"]["reason"], "computer_limit");
    assert_eq!(held["summary"]["pending"], true);
    assert_eq!(held["summary"]["count"], 1);
    assert_eq!(
        held["summary"]["atMs"].as_u64().unwrap(),
        sent["summary"]["atMs"].as_u64().unwrap() + 600_000
    );
    assert!(events.try_recv().is_err());
    for (result, text) in [(sent, "Ready for review"), (held, "Tests passed")] {
        let messages = timeline(&state, &result["kept"]["conversation"]).await;
        assert_eq!(messages.last().unwrap()["body"], text);
    }

    // Even without another arrival the promised summary actually goes.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(600)).await;
    let event = tokio::time::timeout(Duration::from_secs(1), events.recv())
        .await
        .expect("the summary timer fired")
        .unwrap();
    assert_eq!(event.text, "1 new message in Work");
    assert_eq!(event.id, held["notice"]);
    assert_eq!(event.kept.unwrap().json(), held["kept"]);
    assert!(events.try_recv().is_err());
}

/// The person wrote to an agent and waits for its answer (#3151): its first
/// three messages since alert past this computer's spent day, and spend
/// none of it. Another agent starts a summary and the fourth joins the
/// next one. Their answers still name the day limit.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_to_the_person_alerts_past_this_computers_day() {
    use super::team_personal_tests::{command, post};

    let (root, state) = hosting().await;
    for agent in [LEAD, "agent-two"] {
        seed_native_owner(&state, agent, &format!("{agent}-session"), WORKSPACE).await;
    }
    let first = notify(&state, from(LEAD, "Starting on the release notes.")).await;
    let conversation: dure_team::id::ResourceId =
        serde_json::from_value(first["result"]["kept"]["conversation"].clone()).unwrap();
    put_day_count(root.path(), notices::DAY_LIMIT);

    let unasked = notify(&state, from("agent-two", "Done with the tests.")).await;
    let held = &unasked["result"];
    assert_eq!(held["status"], "kept", "{unasked}");
    assert_eq!(held["desktop"]["reason"], "no_app", "{unasked}");
    assert_eq!(held["summary"]["count"], 1);
    assert_eq!(held["computerLimit"]["limit"], "day", "{unasked}");
    assert_eq!(held["computerLimit"]["most"], 90, "{unasked}");
    let until_midnight = held["computerLimit"]["againInMs"].as_u64().unwrap();
    assert!(
        (1..=24 * 60 * 60 * 1000).contains(&until_midnight),
        "{unasked}"
    );

    command(&state, None, &post(&conversation, "Which one?", "c-ask"))
        .await
        .unwrap();
    let checking = notify(&state, from(LEAD, "Checking the changelog.")).await;
    let answer = &checking["result"];
    assert_eq!(answer["status"], "kept", "{checking}");
    assert_eq!(answer["desktop"]["reason"], "no_app", "{checking}");
    assert_eq!(answer.get("computerLimit"), None, "{checking}");
    assert_eq!(answer.get("summary"), None, "{checking}");
    // Its second and third say more, as the agent itself.
    for (index, text) in ["The second one.", "It ships today."].iter().enumerate() {
        let said = post(&conversation, text, &format!("c-more-{index}"));
        command(&state, Some(LEAD), &said).await.unwrap();
    }
    let fourth = notify(&state, from(LEAD, "Anything else?")).await;
    assert_eq!(fourth["result"]["status"], "kept", "{fourth}");
    assert_eq!(fourth["result"]["desktop"]["reason"], "computer_limit");
    assert_eq!(fourth["result"]["computerLimit"]["limit"], "day");
    assert_eq!(fourth["result"]["summary"]["pending"], true);
    let day = std::fs::read_to_string(root.path().join(notices::DAY_FILE)).unwrap();
    assert!(day.contains("\"count\":100"), "{day}");
    let messages = timeline(&state, &json!(conversation)).await;
    assert_eq!(messages.len(), 6, "{messages:?}");
}

/// A share of this computer's day is kept for questions (#3229). Once
/// the rest is spent, a notice that asks nothing joins the Work summary,
/// and its answer says how much is kept for questions. A question still
/// alerts by itself, until the whole day is spent.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn a_question_alerts_from_the_share_of_the_day_kept_for_it() {
    let (root, state) = hosting().await;
    for agent in [LEAD, "agent-two"] {
        seed_native_owner(&state, agent, &format!("{agent}-session"), WORKSPACE).await;
    }
    let kept = notices::Reserve::FOR_QUESTIONS.day;
    put_day_count(root.path(), notices::DAY_LIMIT - kept);

    let report = notify(&state, from("agent-two", "Done with the tests.")).await;
    let held = &report["result"];
    assert_eq!(held["status"], "kept", "{report}");
    assert_eq!(held["summary"]["count"], 1, "{report}");
    let limit = &held["computerLimit"];
    assert_eq!(limit["limit"], "day", "{report}");
    assert_eq!(limit["most"], 90, "{report}");
    assert_eq!(limit["forQuestions"], 10, "{report}");

    let asked = notify(&state, asking(LEAD, "Which way?")).await;
    let result = &asked["result"];
    assert_eq!(result["status"], "kept", "{asked}");
    assert_eq!(result["desktop"]["reason"], "no_app", "{asked}");
    assert_eq!(result.get("computerLimit"), None, "{asked}");
    assert_eq!(result.get("summary"), None, "{asked}");
    let day = std::fs::read_to_string(root.path().join(notices::DAY_FILE)).unwrap();
    assert!(day.contains("\"count\":91"), "{day}");

    put_day_count(root.path(), notices::DAY_LIMIT);
    let late = notify(&state, asking(LEAD, "And then?")).await;
    let result = &late["result"];
    assert_eq!(result["status"], "kept", "{late}");
    assert_eq!(result["desktop"]["reason"], "computer_limit", "{late}");
    assert_eq!(result["summary"]["pending"], true, "{late}");
    let limit = &result["computerLimit"];
    assert_eq!(limit["limit"], "day", "{late}");
    assert_eq!(limit["most"], 100, "{late}");
    assert_eq!(limit.get("forQuestions"), None, "{late}");
}

/// A command's notice is shown as before and kept nowhere, so nothing of
/// the workspace is written for it. Its text keeps today's limit; an
/// agent's may be as long as a message, and what alerts and the feed carry
/// is its beginning, with what looks like a secret taken out there and in
/// what is kept. An app that has alerts turned off leaves it kept, unalerted.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn only_an_agents_notice_is_kept_and_its_alert_carries_the_beginning() {
    let (_root, state) = hosting().await;
    seed_native_owner(&state, LEAD, "lead-session", WORKSPACE).await;

    let command = notify(
        &state,
        json!({ "schemaVersion": 1, "text": "from a script" }),
    )
    .await;
    let result = &command["result"];
    assert_eq!(result["kept"], Value::Null, "{command}");
    assert_eq!(result["notKept"], "not_an_agent");
    assert!(result["notice"].as_str().unwrap().starts_with("n."));
    let place = state.home.join("team").join("personal");
    assert!(!place.exists(), "{}", place.display());
    let too_long = notify(
        &state,
        json!({ "schemaVersion": 1, "text": "x".repeat(281) }),
    )
    .await;
    assert_eq!(too_long["error"]["details"]["reason"], "too_long");
    let past_a_message = notify(&state, from(LEAD, &"x".repeat(16 * 1024 + 1))).await;
    assert_eq!(past_a_message["error"]["details"]["reason"], "too_long");

    let secret = format!("sk-{}", "a1B2c3D4".repeat(4));
    let said = format!("{} the key is {secret} and more", "word ".repeat(100));
    let (subscriber, mut events) = state.phone_hub.notices.join().unwrap();
    let app = tokio::spawn({
        let state = Arc::clone(&state);
        async move {
            let event = events.recv().await.unwrap();
            let receipt = json!({
                "schemaVersion": 1,
                "notice": event.id,
                "subscriber": subscriber,
                "desktop": { "status": "disabled" },
            });
            request_over_test_connection(state, notices::RECEIPT, "phone_hub.v1", receipt).await;
            event
        }
    });
    let answer = notify(&state, from(LEAD, &said)).await;
    let event = app.await.unwrap();
    let result = &answer["result"];
    assert_eq!(result["status"], "kept", "{answer}");
    assert_eq!(result["desktop"], json!({ "status": "disabled" }));
    assert_eq!(event.id, result["notice"].as_str().unwrap());
    assert!(event.text.chars().count() <= 280, "{}", event.text);
    assert!(event.text.ends_with('…'), "{}", event.text);
    assert!(!event.text.contains(&secret));
    // An app the feed does not reach is given the same.
    assert_eq!(result["shown"], event.text.as_str());
    let kept = event.kept.expect("the feed says where it is kept");
    assert_eq!(json!(kept.conversation), result["kept"]["conversation"]);
    let messages = timeline(&state, &result["kept"]["conversation"]).await;
    let body = messages[0]["body"].as_str().unwrap();
    assert!(body.contains(" the key is "), "{body}");
    assert!(!body.contains(&secret), "{body}");
}

/// While the person's workspace can't be had, an agent's notice is not
/// kept. One longer than an alert carries is then shown nowhere rather than
/// in part, and costs nothing: neither the agent's budget nor this
/// computer's day. A short one is shown as before.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn a_notice_that_could_not_be_kept_is_shown_whole_or_not_at_all() {
    let (root, state) = backend().await;
    let state = Arc::new(state);
    seed_native_owner(&state, LEAD, "lead-session", WORKSPACE).await;
    let long = "word ".repeat(100);
    let tries = (0..4).map(|_| notify(&state, from(LEAD, &long)));
    for answer in futures_util::future::join_all(tries).await {
        let result = &answer["result"];
        assert_eq!(result["status"], "not_delivered", "{answer}");
        assert_eq!(result["kept"], Value::Null, "{answer}");
        assert_eq!(result["notKept"], "store_unavailable", "{answer}");
        assert_eq!(result["desktop"]["reason"], "not_kept", "{answer}");
        assert_eq!(result["phone"]["reason"], "not_kept", "{answer}");
    }
    // Four charged would have spent the three it may send at once.
    let short = notify(&state, from(LEAD, "the build is green")).await;
    let result = &short["result"];
    assert_eq!(result["kept"], Value::Null, "{short}");
    assert_ne!(result["status"], "rate_limited", "{short}");
    assert_eq!(result["shown"], "the build is green");
    let day = std::fs::read_to_string(root.path().join(notices::DAY_FILE)).unwrap();
    assert!(day.contains("\"count\":1"), "{day}");
}

/// The person writes to an agent first with one request, which this backend
/// answers from its own records: the same conversation each time, and the
/// one the agent's notices are kept in. An agent it does not run is refused.
/// Once the agent is removed, the list still names it, by the name it last
/// had, and says it is gone.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn the_person_opens_an_agents_conversation_which_stays_once_it_is_gone() {
    let (_root, state) = hosting().await;
    let (chat, _) = chat_coordinator(&state).await;
    let agent = chat.binding.agent_id.to_string();
    let open = |agent: &str| json!({ "schemaVersion": 1, "agentId": agent });

    let opened = personal(&state, "team.personal_open", open(&agent))
        .await
        .unwrap();
    let conversation = opened["conversation"].clone();
    assert!(conversation.is_string(), "{opened}");
    assert!(opened["principal"].is_string(), "{opened}");
    let again = personal(&state, "team.personal_open", open(&agent))
        .await
        .unwrap();
    assert_eq!(again, opened);
    for unknown in ["agent-elsewhere", "Not:An:Agent"] {
        let refused = personal(&state, "team.personal_open", open(unknown)).await;
        assert_eq!(code(refused), "team_agent_unknown", "{unknown}");
    }
    // Opened, and nothing said yet: it is not listed.
    assert_eq!(recent(&state).await["items"], json!([]));

    let answer = notify(&state, from(&agent, "Which one?")).await;
    assert_eq!(answer["result"]["kept"]["conversation"], conversation);
    let page = recent(&state).await;
    let party = &page["items"][0]["with"][0];
    assert_eq!(party["agentId"], agent.as_str(), "{page}");
    assert_eq!(party["name"], "Chat coordinator");
    assert_eq!(party["here"], true);

    remove(&state, &chat).await;
    let page = recent(&state).await;
    let party = &page["items"][0]["with"][0];
    assert_eq!(party["here"], false, "{page}");
    assert_eq!(party["name"], "Chat coordinator", "its last name stays");
    assert_eq!(party["provider"], "codex", "so does what it ran on");
    assert_eq!(party["project"], "Fixture project");
    let refused = personal(&state, "team.personal_open", open(&agent)).await;
    assert_eq!(code(refused), "team_agent_unknown");
}

/// The list names an agent as the desktop shows it (#3088): by the title of
/// its seat in the sidebar the screen published, which holds a name a person
/// gave it there, never the name it was started with. With no seat, by its
/// record. Once it is gone, the name it was shown by last stays.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn the_list_names_an_agent_as_the_desktop_shows_it() {
    use dure_hub_protocol::catalog::SessionPresentation;
    use dure_phone_hub::layout::{SessionPlacement, SidebarLayout};

    let (_root, state) = hosting().await;
    let (chat, _) = chat_coordinator(&state).await;
    let agent = chat.binding.agent_id.to_string();
    let party = async || recent(&state).await["items"][0]["with"][0].clone();
    notify(&state, from(&agent, "Ready.")).await;
    assert_eq!(party().await["name"], "Chat coordinator", "by its record");

    let seat = SessionPlacement {
        desktop: "Workspace".into(),
        project: "dure".into(),
        title: "Login fix".into(),
        order: 0,
        branch: None,
        presentation: Some(SessionPresentation {
            agent_id: Some(agent.clone()),
            ..SessionPresentation::default()
        }),
    };
    let kept = state.phone_hub.kept_layout().await.expect("the hub hosts");
    kept.publish(SidebarLayout {
        placements: [(agent.clone(), seat)].into(),
        desktop_order: vec!["Workspace".into()],
        ..SidebarLayout::default()
    });
    assert_eq!(
        party().await["name"],
        "Login fix",
        "as the sidebar shows it"
    );

    notify(&state, from(&agent, "Done.")).await;
    kept.publish(SidebarLayout::default());
    remove(&state, &chat).await;
    let gone = party().await;
    assert_eq!(gone["here"], false, "{gone}");
    assert_eq!(gone["name"], "Login fix", "its last name stays");
}

/// Stops and removes the agent of `chat`, as a person's removal does.
async fn remove(state: &ServiceState, chat: &ChatConversation) {
    let close = chat.stop(state).await;
    let intent = state
        .store
        .agent_runtime_close(&close)
        .await
        .unwrap()
        .unwrap()
        .intent;
    let plan = dure_app::AgentRuntimeRemovalPlanV1 {
        checkout: None,
        managed_roots: Vec::new(),
    };
    state
        .store
        .admit_agent_runtime_removal(&intent, &plan)
        .await
        .unwrap();
}

/// An agent sends its person files as `dure notify --file` does: it
/// uploads each for its person, naming no conversation, and its notice
/// names them. The backend finds the uploader as it finds a notice's
/// sender. A file another agent uploaded is never carried: the notice is
/// then not kept, and its words alone are shown nowhere.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn an_agents_notice_carries_the_files_it_uploaded() {
    use super::team_personal_files_tests::{PLAN, upload};

    let (_root, state) = hosting().await;
    seed_native_owner(&state, LEAD, "lead-session", WORKSPACE).await;
    let plan = upload(&state, Some(LEAD), None, "plan.png", PLAN).await;
    let notes = upload(&state, Some(LEAD), None, "notes.md", b"# Notes\n").await;

    let mut body = from(LEAD, "The plan and my notes");
    body["attachments"] = json!([plan, notes]);
    let answer = notify(&state, body).await;
    let result = &answer["result"];
    assert_eq!(result["status"], "kept", "{answer}");
    let conversation = result["kept"]["conversation"].clone();
    let messages = timeline(&state, &conversation).await;
    let files = messages[0]["attachments"].as_array().unwrap();
    let named: Vec<_> = files.iter().map(|file| &file["name"]).collect();
    assert_eq!(named, [&json!("plan.png"), &json!("notes.md")], "{answer}");
    assert_eq!(files[0]["mediaType"], "image/png");
    assert_eq!(files[1]["mediaType"], "text/plain");
    assert_eq!(files[1]["bytes"], 8);

    seed_native_owner(&state, "other-agent", "other-session", "other-workspace").await;
    let theirs = upload(&state, Some("other-agent"), None, "theirs.png", PLAN).await;
    let mut body = from(LEAD, "their plan");
    body["attachments"] = json!([theirs]);
    let unkept = notify(&state, body).await;
    let unkept = &unkept["result"];
    assert_eq!(unkept["notKept"], "refused", "{unkept}");
    assert_eq!(unkept["status"], "not_delivered", "{unkept}");
    assert_eq!(unkept["desktop"]["reason"], "not_kept", "{unkept}");
    // Nor one the person uploaded in their conversation: a message carries
    // only its author's own.
    let direct = serde_json::from_value(conversation.clone()).unwrap();
    let persons = upload(&state, None, Some(&direct), "mine.png", PLAN).await;
    let mut body = from(LEAD, "my plan");
    body["attachments"] = json!([persons]);
    let unkept = notify(&state, body).await;
    assert_eq!(unkept["result"]["notKept"], "refused", "{unkept}");

    // While its words would wait, its files are not taken either.
    for said in ["two", "three"] {
        let answer = notify(&state, from(LEAD, said)).await;
        assert!(answer["result"]["kept"].is_object(), "{answer}");
    }
    let waits = json!({
        "schemaVersion": 1,
        "do": "begin",
        "name": "plan.png",
        "clientId": "u-waits",
        "bytes": PLAN.len(),
        "sha256": "0".repeat(64),
        "agent": { "agentId": LEAD },
    });
    let refused = personal(&state, "team.personal_upload", waits).await;
    assert_eq!(code(refused), "team_upload_rate_limited");

    // Only an agent uploads for its person, and only an agent's notice
    // carries files, at most ten.
    let nobody = json!({
        "schemaVersion": 1,
        "do": "begin",
        "name": "plan.png",
        "clientId": "u-nobody",
        "bytes": PLAN.len(),
        "sha256": "0".repeat(64),
    });
    let refused = personal(&state, "team.personal_upload", nobody).await;
    assert_eq!(code(refused), "team_agent_unknown");
    let unsigned = json!({ "schemaVersion": 1, "text": "from a script", "attachments": [plan] });
    let refused = notify(&state, unsigned).await;
    assert_eq!(
        refused["error"]["details"]["reason"], "attachments",
        "{refused}"
    );
    let mut eleven = from(LEAD, "too many");
    eleven["attachments"] = json!(vec![plan; 11]);
    let refused = notify(&state, eleven).await;
    assert_eq!(
        refused["error"]["details"]["reason"], "attachments",
        "{refused}"
    );
    let messages = timeline(&state, &conversation).await;
    assert_eq!(messages.len(), 3, "nothing more is kept");
}

/// An agent's notice asks its person with choices (#2843): its message is
/// the question, open, in the agent's words. A question the host refuses is
/// kept nowhere and shown nowhere, and the receipt says why. Only an agent's
/// notice, which is kept, asks.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn an_agents_notice_asks_and_a_question_it_cannot_ask_shows_nothing() {
    let (_root, state) = hosting().await;
    seed_native_owner(&state, LEAD, "lead-session", WORKSPACE).await;
    let choice = choice();
    let answer = notify(&state, asking(LEAD, "Which way?")).await;
    let kept = &answer["result"]["kept"];
    assert_ne!(*kept, Value::Null, "{answer}");
    let messages = timeline(&state, &kept["conversation"]).await;
    let asked = messages
        .iter()
        .find(|message| message["seq"] == kept["seq"]);
    let asked = asked.expect("the question is kept");
    assert_eq!(asked["body"], "Which way?");
    assert_eq!(asked["ask"]["state"], "open", "{asked}");
    assert_eq!(asked["ask"]["response"], choice["response"]);
    // A receipt names a refusal only when the host refused the message.
    assert_eq!(answer["result"].get("refusal"), None, "{answer}");
    let plain = notify(&state, from(LEAD, "Plain words")).await;
    assert_ne!(plain["result"]["kept"], Value::Null, "{plain}");
    assert_eq!(plain["result"].get("refusal"), None, "{plain}");
    let messages = timeline(&state, &kept["conversation"]).await;

    // The host's own rules for a question decide: a single choice, and a
    // secret, which only `dure secret run` asks for.
    let single = json!({
        "response": {
            "kind": "select",
            "options": [{ "id": "1", "label": "Only this" }],
            "minSelections": 1,
            "maxSelections": 1,
        },
    });
    let secret = json!({
        "response": {
            "kind": "secret",
            "label": "Deploy key",
            "name": "DEPLOY_KEY",
            "command": "./deploy.sh --key \"$DEPLOY_KEY\"",
            "folder": "/work/site",
        },
    });
    for (ask, why) in [
        (single, "not_2_to_6_options"),
        (secret, "by_dure_secret_run"),
    ] {
        let mut asking = from(LEAD, "Which way?");
        asking["ask"] = ask;
        let refused = notify(&state, asking).await;
        let result = &refused["result"];
        assert_eq!(result["kept"], Value::Null, "{refused}");
        assert_eq!(result["notKept"], "refused");
        let refusal = json!({ "refused": "invalid_ask", "why": why });
        assert_eq!(result["refusal"], refusal);
        assert_eq!(result["desktop"]["reason"], "not_kept");
        assert_eq!(result["phone"]["reason"], "not_kept");
        let after = timeline(&state, &kept["conversation"]).await;
        assert_eq!(after.len(), messages.len(), "nothing more is kept");
    }

    let mut command = json!({ "schemaVersion": 1, "text": "Which way?" });
    command["ask"] = choice;
    let not_an_agent = notify(&state, command).await;
    assert_eq!(
        not_an_agent["error"]["details"]["reason"], "ask",
        "{not_an_agent}"
    );
}

/// What the person decided for a project holds back a question asked there
/// until its agent read it (#2846). The backend names the project, from
/// where the agent runs, and the agent names the newest decision it read.
/// Nothing is held for an agent that names none, as one from before does,
/// nor for a question that asks leave.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn a_question_waits_until_its_agent_read_what_the_person_decided() {
    let (root, state) = hosting().await;
    seed_native_owner(&state, LEAD, "lead-session", WORKSPACE).await;
    seed_native_agent(&state, "older-agent", "older-session", WORKSPACE, None).await;
    // Where the agents run: a folder outside Git is its own project.
    let folder = root.path().join("site");
    std::fs::create_dir(&folder).unwrap();
    runs_in(&state, &folder).await;
    let project = dunce::canonicalize(&folder).unwrap();
    let choice = json!({
        "response": {
            "kind": "select",
            "options": [{ "id": "1", "label": "Start fresh" }, { "id": "2", "label": "Keep going" }],
            "minSelections": 1,
            "maxSelections": 1,
        },
        "project": "/somewhere/else/.git",
    });
    let asking = |read: Option<u64>, ask: &Value| {
        let mut asking = from(LEAD, "Which way?");
        asking["ask"] = ask.clone();
        if let Some(read) = read {
            asking["decisionsRead"] = json!(read);
        }
        asking
    };
    let first = notify(&state, asking(Some(0), &choice)).await;
    let kept = first["result"]["kept"].clone();
    assert_ne!(kept, Value::Null, "nothing was decided yet: {first}");
    let conversation = kept["conversation"].clone();
    let messages = timeline(&state, &conversation).await;
    let asked = messages
        .iter()
        .find(|message| message["seq"] == kept["seq"]);
    let named = &asked.expect("the question is kept")["ask"]["project"];
    assert_eq!(
        *named,
        json!(project.to_string_lossy()),
        "the backend names it, not the request"
    );

    let answer = json!({
        "schemaVersion": 1,
        "command": {
            "do": "post", "conversation": conversation, "body": "", "clientId": "a-1",
            "answers": { "seq": kept["seq"], "value": { "kind": "select", "optionIds": ["1"] } },
        },
    });
    personal(&state, "team.personal_command", answer)
        .await
        .unwrap();
    let keep = json!({
        "schemaVersion": 1,
        "command": { "do": "keep_decision", "conversation": conversation, "seq": kept["seq"] },
    });
    let decided = personal(&state, "team.personal_command", keep)
        .await
        .unwrap();
    assert_eq!(decided["reply"], json!({ "reply": "decided", "number": 1 }));
    let before = timeline(&state, &conversation).await.len();

    let held = notify(&state, asking(Some(0), &choice)).await;
    let result = &held["result"];
    assert_eq!(result["status"], "held", "{held}");
    assert_eq!(result["held"]["newest"], 1);
    assert_eq!(result["held"]["since"], 0);
    let decision = &result["held"]["decisions"][0];
    assert_eq!(decision["question"], "Which way?");
    assert_eq!(decision["answer"], "Start fresh");
    assert_eq!(
        timeline(&state, &conversation).await.len(),
        before,
        "nothing is kept"
    );

    let read = notify(&state, asking(Some(1), &choice)).await;
    assert_ne!(read["result"]["kept"], Value::Null, "it read them: {read}");
    let mut leave = choice.clone();
    leave["permission"] = json!(true);
    let permission = notify(&state, asking(Some(0), &leave)).await;
    assert_ne!(permission["result"]["kept"], Value::Null, "{permission}");

    // An agent from before names nothing it read, and its question goes.
    let mut older = from("older-agent", "Which way?");
    older["ask"] = choice.clone();
    let older = notify(&state, older).await;
    assert_ne!(older["result"]["kept"], Value::Null, "{older}");

    // An agent's own post names no project: only this backend does.
    let own = json!({
        "schemaVersion": 1,
        "command": {
            "do": "post", "conversation": conversation, "body": "And now?", "clientId": "own-1",
            "ask": choice,
        },
        "agent": { "agentId": LEAD },
    });
    let posted = personal(&state, "team.personal_command", own)
        .await
        .unwrap();
    let seq = posted["reply"]["seq"].clone();
    let messages = timeline(&state, &conversation).await;
    let own = messages.iter().find(|message| message["seq"] == seq);
    assert_eq!(own.expect("posted")["ask"].get("project"), None);
}

/// Has the agents seeded by `seed_native_owner` run in `folder`.
async fn runs_in(state: &ServiceState, folder: &Path) {
    state
        .store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: WorkspaceIdV1::new("lookup-workspace").unwrap(),
            project_id: ProjectIdV1::new("lookup-project").unwrap(),
            root_path: folder.to_string_lossy().into_owned(),
            base_commit_sha: None,
            created_at_ms: 1,
            updated_at_ms: 2,
        })
        .await
        .unwrap();
}

/// A question's project (#2846) is the Git directory its repository's
/// worktrees share, also for an agent in a folder deep inside it. A folder
/// whose name the host can't keep names none, and its question goes out as
/// ever.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn a_question_s_project_is_its_repository_and_one_without_a_name_goes_out() {
    let (root, state) = hosting().await;
    seed_native_owner(&state, LEAD, "lead-session", WORKSPACE).await;
    let repository = root.path().join("mono");
    let inside = repository.join("apps").join("web");
    std::fs::create_dir_all(&inside).unwrap();
    run_git(&repository, &["init", "--initial-branch=main"]);
    let unnamed = root.path().join("notes\u{a0}");
    std::fs::create_dir(&unnamed).unwrap();
    let choice = json!({
        "response": {
            "kind": "select",
            "options": [{ "id": "1", "label": "Squash" }, { "id": "2", "label": "Merge" }],
            "minSelections": 1,
            "maxSelections": 1,
        },
    });
    let mut asking = from(LEAD, "Squash or merge?");
    asking["ask"] = choice;
    asking["decisionsRead"] = json!(0);
    let git = dunce::canonicalize(repository.join(".git")).unwrap();
    for (folder, project) in [
        (&inside, json!(git.to_string_lossy())),
        (&unnamed, Value::Null),
    ] {
        runs_in(&state, folder).await;
        let answer = notify(&state, asking.clone()).await;
        let kept = &answer["result"]["kept"];
        assert_ne!(*kept, Value::Null, "{answer}");
        let messages = timeline(&state, &kept["conversation"]).await;
        let asked = messages
            .iter()
            .find(|message| message["seq"] == kept["seq"]);
        let ask = &asked.expect("the question is kept")["ask"];
        assert_eq!(
            ask.get("project").cloned().unwrap_or(Value::Null),
            project,
            "{ask}"
        );
    }
}

/// An agent's notice exposes per-step backend timings, keeps steady-state
/// follow-up notices in the same conversation, and caps the desktop-receipt
/// wait when the backend response budget is already spent so a kept message
/// never times out the CLI (#3042).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn an_agents_notice_reports_step_timings_and_caps_desktop_wait_on_spent_budget() {
    let (_root, state) = hosting().await;
    seed_native_owner(&state, LEAD, "lead-session", WORKSPACE).await;

    let first = notify(&state, from(LEAD, "First update")).await;
    let first_result = &first["result"];
    assert_ne!(first_result["kept"], Value::Null, "{first}");
    for step in ["resolve", "keep", "admit", "alert", "total"] {
        assert!(
            first_result["timingsMs"][step].as_u64().is_some(),
            "missing timingsMs.{step}: {first}"
        );
    }

    // Second notice hits the single-transaction fast path and updates the
    // kept conversation without creating a second DM.
    let second = notify(&state, from(LEAD, "Second update")).await;
    let second_result = &second["result"];
    assert_eq!(
        second_result["kept"]["conversation"], first_result["kept"]["conversation"],
        "{second}"
    );
    assert_eq!(second_result["kept"]["seq"], json!(2), "{second}");
    assert!(second_result["timingsMs"]["keep"].as_u64().is_some());

    // With a silent subscribed desktop app and zero remaining response
    // budget, the kept notice still delivers the feed event and answers
    // promptly instead of blocking for the full 3 s RECEIPT_WAIT.
    let (_subscriber, mut events) = state.phone_hub.notices.join().unwrap();
    state
        .phone_hub
        .notices
        .cap_response_budget(std::time::Duration::ZERO);
    let started = std::time::Instant::now();
    let third = notify(&state, from(LEAD, "Third update")).await;
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "kept notice waited too long ({elapsed:?}): {third}"
    );
    let third_result = &third["result"];
    assert_eq!(third_result["status"], "kept", "{third}");
    assert_eq!(third_result["desktop"]["status"], "unconfirmed", "{third}");
    assert_eq!(third_result["kept"]["seq"], json!(3), "{third}");
    let pushed = events
        .recv()
        .await
        .expect("desktop feed must still receive the event");
    assert_eq!(pushed.text, "Third update");
}

/// A question that says what its agent goes on with passes once its time
/// came with no answer (#2843): the route passes it, and its agent is told
/// once, in its own words. The person may still choose on its card.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn a_question_whose_time_came_passes_and_its_agent_is_told_once() {
    use crate::phone_hub::personal_route::{Route, Runtimes, pass};
    use dure_app::AgentQueuedTurnStore as _;
    let (_root, state) = hosting().await;
    let (chat, commands) = super::child_result_delivery_tests::chat_agent(
        &state,
        "timed-agent",
        "Timed agent",
        "timed-conversation",
        "timed-interaction",
    )
    .await;
    let by_ms = crate::team::system_clock()() + 60 * 60 * 1_000;
    let mut asking = from("timed-agent", "Which day?");
    asking["ask"] = json!({
        "response": {
            "kind": "select",
            "options": [{ "id": "1", "label": "Monday" }, { "id": "2", "label": "Tuesday" }],
            "minSelections": 1,
            "maxSelections": 1,
        },
        "otherwise": "I'll take Monday",
        "byMs": by_ms,
    });
    let answer = notify(&state, asking).await;
    let kept = answer["result"]["kept"].clone();
    assert!(kept["seq"].is_u64(), "{answer}");
    let ask = async || {
        let messages = timeline(&state, &kept["conversation"]).await;
        let asked = messages.into_iter().find(|it| it["seq"] == kept["seq"]);
        asked.expect("the question")["ask"].clone()
    };
    // What the agent was given: a turn of its own, a step of the one
    // running, or the turn that waits for it.
    let heard = async || {
        let session = &chat.binding.interaction_session_id;
        let queued = state.store.read_queued_agent_turns(session, 0).await;
        let queued = queued.unwrap().inputs.into_iter().map(|it| it.preview);
        let given = commands.inputs().into_iter().chain(commands.steered());
        given.chain(queued).collect::<Vec<_>>()
    };
    let told = async || {
        let heard = heard().await.into_iter();
        let told = heard.filter(|it| it.contains("did not answer your question"));
        told.collect::<Vec<_>>()
    };
    let opened = crate::phone_hub::personal_ops::opened_at_home(&state).await;
    // The test moves the workspace's clock: the machine's speed decides nothing.
    let before = opened.clone().with_reply_time(by_ms - 1);
    let come = opened.with_reply_time(by_ms);
    let mut route = Route::default();
    pass(&state, &before, &mut route, &Runtimes).await.unwrap();
    assert_eq!(ask().await["state"], "open");
    assert!(told().await.is_empty());

    pass(&state, &come, &mut route, &Runtimes).await.unwrap();
    let passed = ask().await;
    assert_eq!(passed["state"], "passed", "{passed}");
    assert_eq!(passed["otherwise"], "I'll take Monday");
    for _ in 0..400 {
        if !told().await.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let lines = told().await;
    let [line] = lines.as_slice() else {
        panic!("told once: {lines:?}; it heard {:?}", heard().await);
    };
    assert!(line.contains("I'll take Monday"), "{line}");
    assert!(line.contains(&format!("message {}", kept["seq"])), "{line}");
    pass(&state, &come, &mut route, &Runtimes).await.unwrap();
    assert_eq!(told().await.len(), 1, "told once");

    let choose = json!({
        "schemaVersion": 1,
        "command": {
            "do": "post", "conversation": kept["conversation"], "body": "", "clientId": "late-1",
            "answers": { "seq": kept["seq"], "value": { "kind": "select", "optionIds": ["2"] } },
        },
    });
    personal(&state, "team.personal_command", choose)
        .await
        .unwrap();
    assert_eq!(ask().await["state"], "answered");
}

/// A question whose agent can't be told when its time comes, as while it
/// launches, stays open and is looked at again a minute later; it passes
/// once its agent can hear it (#2843).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(flavor = "multi_thread")]
async fn a_question_whose_agent_cannot_hear_it_yet_waits_and_is_looked_at_again() {
    use crate::agent_inbox::AgentInbox;
    use crate::child_result_delivery::ChildParent;
    use crate::phone_hub::personal_passed::pass_due;
    let (_root, state) = hosting().await;
    seed_native_owner(&state, LEAD, "lead-session", WORKSPACE).await;
    let by_ms = crate::team::system_clock()() + 60 * 60 * 1_000;
    let mut asking = from(LEAD, "Which way?");
    asking["ask"] = json!({
        "response": {
            "kind": "select",
            "options": [{ "id": "1", "label": "Start fresh" }, { "id": "2", "label": "Keep going" }],
            "minSelections": 1,
            "maxSelections": 1,
        },
        "otherwise": "I'll keep going",
        "byMs": by_ms,
    });
    let answer = notify(&state, asking).await;
    let kept = answer["result"]["kept"].clone();
    assert!(kept["seq"].is_u64(), "{answer}");
    let state_of = async || {
        let messages = timeline(&state, &kept["conversation"]).await;
        let asked = messages.into_iter().find(|it| it["seq"] == kept["seq"]);
        asked.expect("the question")["ask"]["state"].clone()
    };
    let agent = dure_app::AgentIdV1::new(LEAD).unwrap();
    let recipient = ChildParent::Agent {
        agent_id: agent.clone(),
        session: None,
    };
    let launching = state.agent_operations.acquire(&agent).await;
    assert!(
        AgentInbox::of(&state, &recipient).await.is_err(),
        "an agent that launches can't hear it yet"
    );
    let opened = crate::phone_hub::personal_ops::opened_at_home(&state)
        .await
        .with_reply_time(by_ms);
    let home = dure_team::id::HomeId::new(state.scope_id.as_str()).unwrap();
    let mut refused = std::collections::BTreeSet::new();
    let looked = crate::team::system_clock()();
    let passing = pass_due(&state, &opened, &home, 64, &mut refused)
        .await
        .unwrap();
    let now = crate::team::system_clock()();
    assert!(!passing.moved);
    let again = passing.next_ms.expect("it is looked at again");
    assert!(
        (looked + 60_000..=now + 60_000).contains(&again),
        "{again} from {looked} to {now}"
    );
    assert_eq!(state_of().await, "open");

    drop(launching);
    assert!(AgentInbox::of(&state, &recipient).await.is_ok());
    let passing = pass_due(&state, &opened, &home, 64, &mut refused)
        .await
        .unwrap();
    assert!(passing.moved);
    assert_eq!(passing.next_ms, None, "nothing more waits");
    assert_eq!(state_of().await, "passed");
}
