//! `dure notify --replaces` (#4573): an agent sends its person a file again
//! as a newer version of one it sent before.

use super::kept_notice_tests::{hosting, notify, personal, recent, timeline};
use super::native_session_lookup_tests::seed_native_owner;
use super::team_personal_files_tests::{PLAN, upload_as};
use super::*;

const LEAD: &str = "lead-agent";

/// A backend whose agent [`LEAD`] sends files.
async fn with_lead() -> (TempDir, Arc<ServiceState>) {
    let (root, state) = hosting().await;
    seed_native_owner(&state, LEAD, "lead-session", "lead-workspace").await;
    (root, state)
}

/// The agent sends `plan.png`, uploaded under the client id `id`: what the
/// backend answers.
async fn send_plan(state: &Arc<ServiceState>, id: &str, replaces: Option<&Value>) -> Value {
    let file = upload_as(state, Some(LEAD), None, "plan.png", PLAN, id).await;
    let mut body = json!({
        "schemaVersion": 1,
        "text": format!("The plan, {id}"),
        "sender": { "agentId": LEAD },
        "attachments": [file],
    });
    if let Some(replaces) = replaces {
        body["replaces"] = replaces.clone();
    }
    notify(state, body).await
}

/// A newer version is quiet and spends none of this computer's alerts, until
/// the person wrote after the version it replaces: then it answers them. It
/// replaces the newest one whichever is named, and counts as one unread.
#[tokio::test(flavor = "multi_thread")]
async fn a_newer_version_is_quiet_unless_it_answers_the_person() {
    let (root, state) = with_lead().await;
    let first = send_plan(&state, "one", None).await;
    let first = &first["result"]["kept"];
    let count = || std::fs::read_to_string(root.path().join(crate::phone_hub::notices::DAY_FILE));
    let spent = count().unwrap();

    let second = send_plan(&state, "two", Some(&first["seq"])).await;
    let result = &second["result"];
    assert_eq!(result["status"], "kept", "{second}");
    assert_eq!(result["kept"]["replaced"], first["seq"], "{second}");
    let quiet = json!({ "status": "not_sent", "reason": "replaces" });
    assert_eq!(result["desktop"], quiet, "{second}");
    assert_eq!(result["phone"], quiet, "{second}");
    assert_eq!(count().unwrap(), spent, "no alert of the day is spent");
    assert_eq!(recent(&state).await["items"][0]["unread"], 1);

    let words = json!({
        "schemaVersion": 1,
        "command": {
            "do": "post", "conversation": first["conversation"], "body": "Move the legend",
            "mentions": [], "clientId": "c-legend",
        },
    });
    let said = personal(&state, "team.personal_command", words)
        .await
        .unwrap();
    assert_eq!(said["reply"]["reply"], "posted", "{said}");
    let third = send_plan(&state, "three", Some(&first["seq"])).await;
    let result = &third["result"];
    assert_eq!(
        result["kept"]["replaced"], second["result"]["kept"]["seq"],
        "{third}"
    );
    assert_eq!(result["desktop"]["reason"], "no_app", "{third}");
}

/// Without `--replaces` nothing folds by a file's name: the receipt only
/// says which message carried it before.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_of_the_same_name_is_told_of_and_replaces_nothing() {
    let (_root, state) = with_lead().await;
    let first = send_plan(&state, "one", None).await;
    let first = &first["result"]["kept"];
    assert_eq!(first.get("sameName"), None, "{first}");
    let second = send_plan(&state, "two", None).await;
    let kept = &second["result"]["kept"];
    assert_eq!(
        kept["sameName"],
        json!({ "seq": first["seq"], "name": "plan.png" }),
        "{second}"
    );
    assert_eq!(kept.get("replaced"), None, "{second}");
    assert_eq!(recent(&state).await["items"][0]["unread"], 2);

    // A question is replaced by nothing: the file before it is meant.
    let file = upload_as(&state, Some(LEAD), None, "plan.png", PLAN, "asks").await;
    let question = json!({
        "do": "post", "conversation": first["conversation"], "body": "This one?",
        "mentions": [], "attachments": [file], "clientId": "c-asks", "ask": {},
    });
    let asked = json!({
        "schemaVersion": 1, "agent": { "agentId": LEAD }, "command": question,
    });
    let asked = personal(&state, "team.personal_command", asked)
        .await
        .unwrap();
    assert_eq!(asked["reply"]["reply"], "posted", "{asked}");
    let third = send_plan(&state, "three", None).await;
    assert_eq!(
        third["result"]["kept"]["sameName"]["seq"], kept["seq"],
        "{third}"
    );
}

/// An open client counts what is unread from the messages it is told of. A
/// newer version leaves one fewer, so the watch has it read the list again,
/// unless it says that it reads versions: it then knows from the message.
#[tokio::test(flavor = "multi_thread")]
async fn a_watcher_reads_its_counts_again_after_a_newer_version() {
    let (_root, state) = with_lead().await;
    let watch = async |cursor: Option<&Value>| {
        let mut body = json!({ "schemaVersion": 1, "limit": 50 });
        if let Some(cursor) = cursor {
            body["cursor"] = cursor.clone();
        }
        let told = personal(&state, "team.personal_watch", body).await.unwrap();
        told["answer"]["with"].clone()
    };
    let first = send_plan(&state, "one", None).await;
    let start = watch(None).await;
    send_plan(&state, "two", None).await;
    let plain = watch(Some(&start["cursor"])).await;
    assert_eq!(plain["gap"], false, "{plain}");
    let replaces = &first["result"]["kept"]["seq"];
    send_plan(&state, "three", Some(replaces)).await;
    let told = watch(Some(&plain["cursor"])).await;
    assert_eq!(told["gap"], true, "{told}");
    let body = json!({
        "schemaVersion": 1, "limit": 50, "cursor": plain["cursor"],
        "reads": ["messages.replace.v1"],
    });
    let told = personal(&state, "team.personal_watch", body).await.unwrap();
    let told = &told["answer"]["with"];
    assert_eq!(told["gap"], false, "{told}");
    let sent = &told["events"][0]["replaces"];
    assert_eq!(sent["first"], first["result"]["kept"]["seq"], "{told}");
}

/// Only a client that says it reads versions is sent which message replaces
/// which. Any other, as an older app or phone, gets the messages it knows.
#[tokio::test(flavor = "multi_thread")]
async fn only_a_reader_of_versions_is_sent_them() {
    let (_root, state) = with_lead().await;
    let first = send_plan(&state, "one", None).await;
    let first = &first["result"]["kept"];
    send_plan(&state, "two", Some(&first["seq"])).await;

    let older = timeline(&state, &first["conversation"]).await;
    assert_eq!(older.len(), 2);
    for message in &older {
        assert_eq!(message.get("replaces"), None, "{message}");
        assert_eq!(message.get("replacedBy"), None, "{message}");
    }

    let status = personal(&state, "team.status", json!({ "schemaVersion": 1 }))
        .await
        .unwrap();
    let features = status["personal"]["features"].as_array().unwrap();
    assert!(features.contains(&json!("messages.replace.v1")), "{status}");
    let asked = json!({
        "schemaVersion": 1,
        "query": {
            "read": "timeline", "conversation": first["conversation"], "range": "latest", "limit": 50,
        },
        "reads": ["messages.replace.v1"],
    });
    let read = personal(&state, "team.personal_query", asked)
        .await
        .unwrap();
    let messages = read["answer"]["with"]["messages"].as_array().unwrap();
    assert_eq!(messages[0]["replacedBy"], messages[1]["seq"], "{read}");
    assert_eq!(
        messages[1]["replaces"],
        json!({ "seq": first["seq"], "first": first["seq"], "earlier": 1 }),
        "{read}"
    );
}

/// A final response is never folded away, whichever way the agent sends the
/// newer version: with `dure notify` or as a post of its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_final_response_is_replaced_on_neither_path() {
    let (_root, state) = with_lead().await;
    let first = send_plan(&state, "one", None).await;
    let conversation = &first["result"]["kept"]["conversation"];
    let post = async |client_id: &str, file: &str, replaces: Option<&Value>| {
        let file = upload_as(&state, Some(LEAD), None, "plan.png", PLAN, file).await;
        let mut body = json!({
            "schemaVersion": 1,
            "agent": { "agentId": LEAD },
            "command": {
                "do": "post", "conversation": conversation, "body": "The plan",
                "mentions": [], "attachments": [file], "clientId": client_id,
            },
        });
        if let Some(replaces) = replaces {
            body["command"]["replaces"] = replaces.clone();
        }
        personal(&state, "team.personal_command", body)
            .await
            .unwrap()
    };
    // Named as this backend names a final response.
    let response = post(&format!("reply-{}-1", "a".repeat(64)), "two", None).await;
    let response = &response["reply"]["seq"];
    assert!(response.is_u64(), "{response}");

    let refusal = json!({ "refused": "invalid_replacement", "why": "a_response" });
    let posted = post("c-three", "three", Some(response)).await;
    assert_eq!(posted["refused"], refusal, "{posted}");
    let notified = send_plan(&state, "four", Some(response)).await;
    assert_eq!(notified["result"]["refusal"], refusal, "{notified}");
    // The same post replaces a message that is none.
    let first = &first["result"]["kept"]["seq"];
    let posted = post("c-five", "five", Some(first)).await;
    assert_eq!(posted["reply"]["reply"], "posted", "{posted}");
}

/// What cannot be replaced shows the person nothing, and the receipt says
/// why. A request that sends no file replaces nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_version_of_what_cannot_be_replaced_shows_nothing() {
    let (_root, state) = with_lead().await;
    let words = json!({ "schemaVersion": 1, "text": "words", "sender": { "agentId": LEAD } });
    let said = notify(&state, words.clone()).await;
    let refused = send_plan(&state, "one", Some(&said["result"]["kept"]["seq"])).await;
    let result = &refused["result"];
    assert_eq!(result["notKept"], "refused", "{refused}");
    assert_eq!(
        result["refusal"],
        json!({ "refused": "invalid_replacement", "why": "carries_no_file" }),
        "{refused}"
    );
    assert_eq!(result["desktop"]["reason"], "not_kept", "{refused}");

    let mut bare = words;
    bare["replaces"] = json!(1);
    let bare = notify(&state, bare).await;
    assert_eq!(bare["error"]["details"]["reason"], "replaces", "{bare}");
}
