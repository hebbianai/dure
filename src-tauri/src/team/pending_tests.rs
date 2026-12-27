use dure_team::conversation::{ConversationKind, Message};
use dure_team::host::Command;
use dure_team::id::{ClientId, PrincipalId};
use serde_json::{json, Value};

use super::super::messages::{Shown, Target};
use super::super::record::tests::stopping_at;
use super::super::test_host::*;
use super::*;
use dure_hub_client::HubClientError;

fn post(client: &str, body: &str) -> Command {
    Command::Post {
        conversation: dure_team::id::ResourceId::new("general").unwrap(),
        thread: None,
        body: body.into(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: ClientId::new(client).unwrap(),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    }
}

fn edit(seq: u64, body: &str) -> Command {
    Command::Edit {
        conversation: dure_team::id::ResourceId::new("general").unwrap(),
        seq,
        body: body.into(),
        signed: None,
    }
}

fn theos(seq: u64) -> Target {
    Target {
        author: PrincipalId::new(THEO).unwrap(),
        client_id: ClientId::new(format!("c-{seq}")).unwrap(),
    }
}

/// The host takes the call, then it ends with no answer.
fn no_answer(uses: u64) -> Step {
    Step {
        signs: true,
        opened: open(uses),
        ended: Err(HubClientError::ConnectionLost),
    }
}

fn posted(uses: u64, seq: u64) -> Step {
    opens(
        uses,
        json!({ "frame": "reply", "document": { "reply": "posted", "seq": seq, "notDelivered": [] } }),
    )
}

fn edited(uses: u64) -> Step {
    opens(
        uses,
        json!({ "frame": "reply", "document": { "reply": "edited", "revision": 1 } }),
    )
}

/// The command frame of the last call.
fn last_frame(host: &TestHost) -> Vec<u8> {
    host.seen().last().unwrap().frames[0].clone()
}

fn not_sent(result: Result<(Answered<Reply>, Option<Use>), Failed>) -> bool {
    matches!(
        result,
        Err(Failed {
            error: ClientError::NotSent(_),
            ..
        })
    )
}

fn pending_files(organization: &Organization) -> String {
    let organizations = &organization.member.organizations;
    let id = organization.member.kept.id();
    ["pending", "pending-journal"]
        .iter()
        .filter_map(|ending| {
            std::fs::read_to_string(organizations.directory().join(format!("{id}.{ending}"))).ok()
        })
        .collect()
}

#[test]
fn a_change_with_no_answer_is_kept_and_sent_again_as_the_same_bytes() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.then(no_answer(3));
    assert!(not_sent(client.send_change(
        kept,
        post("c-new", "hello"),
        None,
        None,
        5
    )));
    let first = last_frame(&host);
    assert_eq!(client.all_unsent(kept).unwrap().len(), 1);
    // Tried again later: the same bytes, not a post signed anew.
    host.then(posted(4, 1));
    let (answered, _) = client
        .send_change(kept, post("c-new", "hello"), None, None, 99)
        .unwrap();
    assert_eq!(
        answered.document,
        serde_json::from_value(json!({ "reply": "posted", "seq": 1, "notDelivered": [] })).unwrap()
    );
    assert_eq!(last_frame(&host), first);
    assert!(client.all_unsent(kept).unwrap().is_empty());
}

#[test]
fn a_change_kept_unsent_is_sent_again_as_it_went_after_a_restart() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.then(no_answer(3));
    assert!(not_sent(client.send_change(
        kept,
        post("c-new", "hello"),
        None,
        None,
        5
    )));
    let first = last_frame(&host);
    // The app starts again, and the person tries again.
    super::super::client::quit(&organization.member.organizations);
    let (host, again) = listed(&organization, &general);
    host.then(posted(5, 1));
    again
        .send_change(kept, post("c-new", "hello"), None, None, 99)
        .unwrap();
    assert_eq!(last_frame(&host), first);
}

#[test]
fn a_restart_in_the_middle_of_sending_again_sends_the_same_bytes_or_nothing() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.then(no_answer(3));
    assert!(not_sent(client.send_change(
        kept,
        post("c-new", "hello"),
        None,
        None,
        5
    )));
    let first = last_frame(&host);
    // Sent again and answered, and the app stopped while it noted that.
    host.then(posted(4, 1));
    assert!(stopping_at("held saved", || {
        let _ = client.send_change(kept, post("c-new", "hello"), None, None, 99);
    }));
    assert_eq!(last_frame(&host), first);
    super::super::client::quit(&organization.member.organizations);
    let (host, again) = listed(&organization, &general);
    // What it noted is read: the change is no longer kept.
    assert!(again.all_unsent(kept).unwrap().is_empty());

    // Stopped before anything of the answer was noted: still kept, and
    // sent again as it went.
    host.then(no_answer(5));
    assert!(not_sent(again.send_change(
        kept,
        post("c-other", "again"),
        None,
        None,
        7
    )));
    let other = last_frame(&host);
    host.then(posted(6, 2));
    assert!(stopping_at("sealed", || {
        let _ = again.send_change(kept, post("c-other", "again"), None, None, 99);
    }));
    super::super::client::quit(&organization.member.organizations);
    let (host, third) = listed(&organization, &general);
    let kept_now = third.all_unsent(kept).unwrap();
    if !kept_now.is_empty() {
        host.then(posted(7, 2));
        third
            .send_change(kept, post("c-other", "again"), None, None, 120)
            .unwrap();
        assert_eq!(last_frame(&host), other);
    }
}

#[test]
fn a_post_sent_again_and_refused_keeps_its_client_id_used() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.then(no_answer(3));
    assert!(not_sent(client.send_change(
        kept,
        post("c-new", "hello"),
        None,
        None,
        5
    )));
    let first = last_frame(&host);
    host.then(refused(
        4,
        json!({ "frame": "refused", "document": { "refused": "not_allowed" } }),
    ));
    let failed = client
        .send_change(kept, post("c-new", "hello"), None, None, 99)
        .unwrap_err();
    assert!(matches!(failed.error, ClientError::Refused(_)));
    assert_eq!(last_frame(&host), first);
    assert!(client.all_unsent(kept).unwrap().is_empty());
    // The first may be held: that client id is not signed anew.
    let failed = client
        .send_change(kept, post("c-new", "hello"), None, None, 120)
        .unwrap_err();
    assert_eq!(failed.error, ClientError::ClientIdUsed);
    assert!(host.seen().is_empty());
}

#[test]
fn a_new_edit_waits_for_the_one_kept_and_is_signed_once_it_is_answered() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let own = signed(
        &organization,
        &general,
        organization.head(),
        6,
        "this",
        None,
    );
    // An edit with no answer.
    host.then(opens(3, messages_page(vec![own.clone()])));
    host.then(no_answer(4));
    assert!(not_sent(client.send_change(
        kept,
        edit(6, "now this"),
        None,
        Some(&theos(6)),
        9
    )));
    let first = last_frame(&host);
    // Another edit while it is kept: the kept one goes again first, and
    // with no answer again, the new one is not made.
    host.then(no_answer(5));
    let failed = client
        .send_change(kept, edit(6, "now that"), None, Some(&theos(6)), 10)
        .unwrap_err();
    assert!(matches!(failed.error, ClientError::EarlierNotSent(_)));
    let seen = host.seen();
    assert_eq!(seen.len(), 1, "only the kept edit went");
    assert_eq!(seen[0].frames[0], first);
    // Posting other messages goes on.
    host.then(posted(6, 7));
    client
        .send_change(kept, post("c-other", "meanwhile"), None, None, 11)
        .unwrap();
    host.seen();
    // Answered this time: the new edit is signed at the next revision.
    host.then(edited(7));
    // The message as the host now holds it: the kept edit, as signed.
    let kept_edit: Value = serde_json::from_slice(&first).unwrap();
    let document = &kept_edit["document"];
    let edited_at_ms = document["editedAtMs"].as_u64().unwrap();
    let mut revised = own;
    revised.body = "now this".into();
    revised.edited_at_ms = Some(edited_at_ms as i64);
    revised.signed = Some(dure_team::conversation::SignedAs {
        log: serde_json::from_value(document["log"].clone()).unwrap(),
        signature: dure_team::identity::MessageSignature {
            version: dure_team::identity::Version {
                by: kept.joined().device.clone(),
                revision: 1,
                edited_at_ms: Some(edited_at_ms),
                deleted_at_ms: None,
            },
            value: serde_json::from_value(document["signature"].clone()).unwrap(),
        },
    });
    host.then(opens(8, messages_page(vec![revised])));
    host.then(edited(9));
    client
        .send_change(kept, edit(6, "now that"), None, Some(&theos(6)), 12)
        .unwrap();
    let seen = host.seen();
    assert_eq!(
        seen.len(),
        3,
        "the kept edit, the message read, the new edit"
    );
    assert_eq!(seen[0].frames[0], first);
    let new: Value = serde_json::from_slice(&seen[2].frames[0]).unwrap();
    assert_eq!(new["document"]["body"], "now that");
    assert_eq!(new["document"]["revision"], 2);
    assert!(client.all_unsent(kept).unwrap().is_empty());
}

#[test]
fn a_post_whose_client_id_the_memory_holds_is_not_signed() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let earlier = signed(&organization, &general, organization.head(), 1, "hi", None);
    client
        .check_messages(kept, &general, vec![earlier], None)
        .unwrap();
    host.seen();
    let failed = client
        .send_change(kept, post("c-1", "another"), None, None, 5)
        .unwrap_err();
    assert_eq!(failed.error, ClientError::ClientIdUsed);
    assert!(host.seen().is_empty(), "nothing was sent");
}

#[test]
fn past_the_bound_a_change_is_refused_and_none_kept_is_let_go_of() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    for n in 0..MAX_PENDING as u64 {
        host.then(no_answer(3 + n));
        assert!(not_sent(client.send_change(
            kept,
            post(&format!("c-new-{n}"), "hello"),
            None,
            None,
            5
        )));
    }
    host.seen();
    let failed = client
        .send_change(kept, post("c-one-more", "hello"), None, None, 5)
        .unwrap_err();
    assert_eq!(failed.error, ClientError::TooManyUnsent(MAX_PENDING));
    assert!(host.seen().is_empty(), "nothing was sent");
    assert_eq!(client.all_unsent(kept).unwrap().len(), MAX_PENDING);
}

#[test]
fn what_a_kept_change_says_is_not_in_clear() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.then(no_answer(3));
    assert!(not_sent(client.send_change(
        kept,
        post("c-secret", "a secret plan"),
        None,
        None,
        5
    )));
    let files = pending_files(&organization);
    assert!(!files.is_empty());
    for clear in ["secret", "c-secret", THEO] {
        assert!(!files.contains(clear), "{clear} in {files}");
    }
}

#[test]
fn clearing_the_memory_leaves_the_changes_kept_unsent() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.then(no_answer(3));
    assert!(not_sent(client.send_change(
        kept,
        post("c-new", "hello"),
        None,
        None,
        5
    )));
    // The memory's files go; the kept change does not.
    let organizations = &organization.member.organizations;
    let id = kept.id();
    for ending in ["held", "journal"] {
        let _ = std::fs::remove_file(organizations.directory().join(format!("{id}.{ending}")));
    }
    assert_eq!(client.all_unsent(kept).unwrap().len(), 1);
}

#[test]
fn a_kept_change_moved_to_another_message_does_not_open() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.then(no_answer(3));
    assert!(not_sent(client.send_change(
        kept,
        post("c-new", "hello"),
        None,
        None,
        5
    )));
    let pending = client.pending(kept).unwrap();
    let mut pending = lock(&pending);
    pending.load(&client.organizations, kept).unwrap();
    let (unsents, key) = pending.holding().unwrap();
    let (name, sealed) = unsents.changes.iter().next().unwrap();
    assert!(opened(key, name, sealed).is_some());
    assert!(opened(key, "another", sealed).is_none());
}

#[test]
fn trying_all_again_sends_each_as_it_went_and_stops_at_the_first_with_no_answer() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.seen();
    for (n, client_id) in ["c-a", "c-b", "c-c"].into_iter().enumerate() {
        host.then(no_answer(3 + n as u64));
        assert!(not_sent(client.send_change(
            kept,
            post(client_id, "hello"),
            None,
            None,
            5
        )));
    }
    let sent: Vec<Vec<u8>> = host
        .seen()
        .iter()
        .map(|seen| seen.frames[0].clone())
        .collect();
    // The first is answered, the second refused, the third gets no answer.
    host.then(posted(6, 1));
    host.then(refused(
        7,
        json!({ "frame": "refused", "document": { "refused": "not_allowed" } }),
    ));
    host.then(no_answer(8));
    let again = client.send_all_again(kept, &[]).unwrap();
    assert_eq!(
        again,
        Again {
            answered: 1,
            refused: vec![(
                ClientId::new("c-b").unwrap(),
                json!({ "refused": "not_allowed" }),
            )],
            unsent: 1,
        }
    );
    let resent: Vec<Vec<u8>> = host
        .seen()
        .iter()
        .map(|seen| seen.frames[0].clone())
        .collect();
    assert_eq!(resent, sent);
    let left = client.all_unsent(kept).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].message.as_str(), "c-c");

    // With no answer at the first, the rest are not tried, and stay.
    host.then(no_answer(9));
    host.then(no_answer(10));
    let calls_before = host.seen().len();
    assert_eq!(calls_before, 0);
    let again = client.send_all_again(kept, &[]).unwrap();
    assert_eq!(again.unsent, 1);
    assert_eq!(host.seen().len(), 1);
}

/// What is kept for a conversation the window holds closed is not sent with
/// the rest, nor counted among what the host did not answer.
#[test]
fn trying_all_again_leaves_out_the_conversations_named() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.then(no_answer(3));
    assert!(not_sent(client.send_change(
        kept,
        post("c-a", "hello"),
        None,
        None,
        5
    )));
    host.seen();
    let again = client
        .send_all_again(kept, std::slice::from_ref(&general.id))
        .unwrap();
    assert_eq!(again, Again::default());
    assert!(host.seen().is_empty());
    assert_eq!(client.all_unsent(kept).unwrap().len(), 1);
    host.then(posted(4, 1));
    let other = dure_team::id::ResourceId::new("design").unwrap();
    assert_eq!(client.send_all_again(kept, &[other]).unwrap().answered, 1);
}

#[test]
fn trying_one_again_sends_only_it_as_it_went() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.seen();
    for (n, client_id) in ["c-a", "c-b"].into_iter().enumerate() {
        host.then(no_answer(3 + n as u64));
        assert!(not_sent(client.send_change(
            kept,
            post(client_id, "hello"),
            None,
            None,
            5
        )));
    }
    let sent: Vec<Vec<u8>> = host
        .seen()
        .iter()
        .map(|seen| seen.frames[0].clone())
        .collect();
    // The second alone, the same bytes, answered: only the first stays.
    host.then(posted(5, 1));
    let replied = client
        .try_again(kept, &ClientId::new("c-b").unwrap())
        .unwrap();
    assert!(replied.is_some());
    let resent: Vec<Vec<u8>> = host
        .seen()
        .iter()
        .map(|seen| seen.frames[0].clone())
        .collect();
    assert_eq!(resent, [sent[1].clone()]);
    let left = client.all_unsent(kept).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].message.as_str(), "c-a");
    // Nothing kept for it: nothing is sent.
    assert!(client
        .try_again(kept, &ClientId::new("c-b").unwrap())
        .unwrap()
        .is_none());
    assert!(host.seen().is_empty());
}

#[test]
fn trying_the_same_edit_again_only_sends_it_again() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let own = signed(
        &organization,
        &general,
        organization.head(),
        6,
        "this",
        None,
    );
    host.then(opens(3, messages_page(vec![own])));
    host.then(no_answer(4));
    assert!(not_sent(client.send_change(
        kept,
        edit(6, "now this"),
        None,
        Some(&theos(6)),
        9
    )));
    let first = last_frame(&host);
    // The person tries the same edit again: it goes as it went, and nothing
    // is signed at the next revision.
    host.then(edited(5));
    client
        .send_change(kept, edit(6, "now this"), None, Some(&theos(6)), 30)
        .unwrap();
    let seen = host.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].frames[0], first);
    assert!(client.all_unsent(kept).unwrap().is_empty());
}

#[test]
fn one_change_at_a_time_is_made_to_a_message() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = organization.member.kept.clone();
    host.seen();
    host.then(posted(3, 1));
    // Another change to the message holds its turn.
    let turn = client.changing(&kept, &ClientId::new("c-new").unwrap());
    let held = lock(&turn);
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| {
            let sent = client.send_change(&kept, post("c-new", "hello"), None, None, 5);
            done.store(true, std::sync::atomic::Ordering::SeqCst);
            sent
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        // It waits its turn: nothing was signed or sent.
        assert!(!done.load(std::sync::atomic::Ordering::SeqCst));
        assert!(host.seen().is_empty());
        drop(held);
        waiting.join().unwrap().unwrap();
    });
    assert_eq!(host.seen().len(), 1);
}

/// The message a post or an edit made, as a host serves it once it holds
/// it: from the bytes that went, over `before` for an edit.
fn served(
    organization: &Organization,
    frame: &[u8],
    seq: u64,
    before: Option<&Message>,
) -> Message {
    let sent: Value = serde_json::from_slice(frame).unwrap();
    let document = &sent["document"];
    let joined = organization.member.kept.joined();
    let general = conversation(ConversationKind::Channel);
    let mut message = match before {
        Some(before) => before.clone(),
        None => {
            let mut message = signed(organization, &general, organization.head(), seq, "x", None);
            message.client_id = ClientId::new(document["clientId"].as_str().unwrap()).unwrap();
            message.sent_at_ms = document["sentAtMs"].as_u64();
            message
        }
    };
    message.body = document["body"].as_str().unwrap_or_default().into();
    let revision = document["revision"].as_u64().unwrap_or(0);
    let edited_at_ms = document["editedAtMs"].as_u64();
    message.edited_at_ms = document["editedAtMs"].as_i64();
    message.signed = Some(dure_team::conversation::SignedAs {
        log: serde_json::from_value(document["log"].clone()).unwrap(),
        signature: dure_team::identity::MessageSignature {
            version: dure_team::identity::Version {
                by: joined.device.clone(),
                revision,
                edited_at_ms,
                deleted_at_ms: None,
            },
            value: serde_json::from_value(document["signature"].clone()).unwrap(),
        },
    });
    message
}

fn mine<'a>(organization: &'a Organization, client_id: &'a ClientId) -> Mine<'a> {
    Mine {
        principal: &organization.member.kept.joined().principal,
        client_id,
    }
}

#[test]
fn an_answered_edit_then_a_host_serving_the_old_revision_is_refused() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let first = signed(
        &organization,
        &general,
        organization.head(),
        6,
        "this",
        None,
    );
    host.then(opens(3, messages_page(vec![first.clone()])));
    host.then(edited(4));
    client
        .send_change(kept, edit(6, "now this"), None, Some(&theos(6)), 9)
        .unwrap();
    let edit_frame = last_frame(&host);
    // The host serves the message as it was before the edit it answered.
    host.then(opens(5, messages_page(vec![first.clone()])));
    let failed = client
        .send_change(kept, edit(6, "now that"), None, Some(&theos(6)), 10)
        .unwrap_err();
    assert_eq!(failed.error, ClientError::Unsignable);
    assert_eq!(host.seen().len(), 1, "only the message was read");
    // Once the memory holds the edit, the floor goes, and the next edit is
    // signed over it.
    let now = served(&organization, &edit_frame, 6, Some(&first));
    client
        .check_messages(kept, &general, vec![now.clone()], None)
        .unwrap();
    let client_id = ClientId::new("c-6").unwrap();
    assert_eq!(
        client
            .floor(kept, &mine(&organization, &client_id))
            .unwrap(),
        None
    );
    host.then(opens(6, messages_page(vec![now])));
    host.then(edited(7));
    client
        .send_change(kept, edit(6, "now that"), None, Some(&theos(6)), 11)
        .unwrap();
    let new: Value = serde_json::from_slice(&last_frame(&host)).unwrap();
    assert_eq!(new["document"]["revision"], 2);
}

#[test]
fn a_refusal_that_says_nothing_of_a_change_keeps_it() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.then(no_answer(3));
    assert!(not_sent(client.send_change(
        kept,
        post("c-new", "hello"),
        None,
        None,
        5
    )));
    for (n, refusal) in ["busy", "limited", "frozen", "disk_low"]
        .into_iter()
        .enumerate()
    {
        host.then(refused(
            4 + n as u64,
            json!({ "frame": "refused", "document": { "refused": refusal } }),
        ));
        assert!(
            not_sent(client.send_change(kept, post("c-new", "hello"), None, None, 9)),
            "{refusal}"
        );
        assert_eq!(client.all_unsent(kept).unwrap().len(), 1, "{refusal}");
    }
    // Trying all again stops there too.
    host.then(refused(
        8,
        json!({ "frame": "refused", "document": { "refused": "busy" } }),
    ));
    assert_eq!(client.send_all_again(kept, &[]).unwrap().unsent, 1);
}

#[test]
fn being_removed_stops_trying_all_again_with_that() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.then(no_answer(3));
    assert!(not_sent(client.send_change(
        kept,
        post("c-new", "hello"),
        None,
        None,
        5
    )));
    let removal = organization.next(organization.removal_of(THEO, organization.theo()));
    host.then(refused(4, revoked(removal, Vec::new())));
    let failed = client.send_all_again(kept, &[]).unwrap_err();
    assert!(
        matches!(&failed.error, ClientError::Refused(document) if document["refused"] == "revoked")
    );
}

#[test]
fn only_the_change_that_was_sent_is_cleared() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.then(no_answer(3));
    assert!(not_sent(client.send_change(
        kept,
        post("c-new", "hello"),
        None,
        None,
        5
    )));
    let client_id = ClientId::new("c-new").unwrap();
    let message = mine(&organization, &client_id);
    let device = organization.member.kept.joined().device.clone();
    let kept_now = client.unsent(kept, &message).unwrap().unwrap();
    // An answer to an older sending of it settles nothing kept now.
    client
        .cleared(kept, &message, &device, kept_now.at + 1, None)
        .unwrap();
    assert!(client.unsent(kept, &message).unwrap().is_some());
    client
        .cleared(kept, &message, &device, kept_now.at, None)
        .unwrap();
    assert!(client.unsent(kept, &message).unwrap().is_none());
}

#[test]
fn nothing_is_signed_while_the_unsent_changes_or_the_memory_do_not_hold() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.then(no_answer(3));
    assert!(not_sent(client.send_change(
        kept,
        post("c-new", "hello"),
        None,
        None,
        5
    )));
    let directory = organization.member.organizations.directory().to_owned();
    let id = kept.id().to_owned();
    // The unsent changes taken away: nothing to a message is signed.
    std::fs::remove_file(directory.join(format!("{id}.pending-journal"))).unwrap();
    host.seen();
    let failed = client
        .send_change(kept, post("c-other", "hello"), None, None, 9)
        .unwrap_err();
    assert_eq!(failed.error, ClientError::UnsentBroken);
    assert!(host.seen().is_empty());
}

#[test]
fn a_post_is_not_signed_while_the_memory_does_not_hold() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let earlier = signed(&organization, &general, organization.head(), 1, "hi", None);
    client
        .check_messages(kept, &general, vec![earlier], None)
        .unwrap();
    let directory = organization.member.organizations.directory().to_owned();
    std::fs::remove_file(directory.join(format!("{}.journal", kept.id()))).unwrap();
    host.seen();
    let failed = client
        .send_change(kept, post("c-other", "hello"), None, None, 9)
        .unwrap_err();
    assert_eq!(failed.error, ClientError::Unsignable);
    assert!(host.seen().is_empty());
}

#[test]
fn past_the_floors_bound_the_oldest_goes_and_nothing_is_locked_out() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    // More answered posts than floors kept, none of which the memory holds.
    for n in 0..=MAX_ANSWERED as u64 {
        host.then(posted(3 + n, n + 1));
        client
            .send_change(kept, post(&format!("c-{n}"), "hello"), None, None, 5)
            .unwrap();
    }
    // Posting goes on.
    host.then(posted(4 + MAX_ANSWERED as u64, 99));
    client
        .send_change(kept, post("c-more", "hello"), None, None, 5)
        .unwrap();
    // The oldest floor went: its client id is no longer kept used.
    let first = ClientId::new("c-0").unwrap();
    assert_eq!(
        client.floor(kept, &mine(&organization, &first)).unwrap(),
        None
    );
    let newest = ClientId::new("c-more").unwrap();
    assert_eq!(
        client.floor(kept, &mine(&organization, &newest)).unwrap(),
        Some(0)
    );
}

#[test]
fn a_floor_goes_as_soon_as_the_memory_learns_its_message() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.then(posted(3, 1));
    client
        .send_change(kept, post("c-new", "hello"), None, None, 5)
        .unwrap();
    let frame = last_frame(&host);
    let client_id = ClientId::new("c-new").unwrap();
    let message = mine(&organization, &client_id);
    // The floor is there in the chain until the memory learns the post.
    let floored = |client: &DeviceClient| {
        client
            .with_pending(kept, |unsents, key| {
                Ok(unsents.answered.contains_key(&message.tag(key)))
            })
            .unwrap()
    };
    assert!(floored(&client));
    client
        .check_messages(
            kept,
            &general,
            vec![served(&organization, &frame, 1, None)],
            None,
        )
        .unwrap();
    assert!(!floored(&client));
}

#[test]
fn an_edit_of_a_post_from_another_device_clears_its_floor_when_the_memory_learns_it() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (_host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let joined = kept.joined();
    // The person's post from their other device, answered at revision 1 from
    // this one.
    let other_device = dure_team::id::DeviceId::new("mdev-other").unwrap();
    let client_id = ClientId::new("c-from-there").unwrap();
    let message = mine(&organization, &client_id);
    client
        .cleared(kept, &message, &other_device, 0, Some(1))
        .unwrap();
    assert_eq!(client.floor(kept, &message).unwrap(), Some(1));
    // The memory learns it, as posted from that device, at revision 1.
    let mut learned = signed(&organization, &general, organization.head(), 4, "x", None);
    learned.client_id = client_id.clone();
    learned.device = Some(other_device.clone());
    if let Some(signed) = learned.signed.as_mut() {
        signed.signature.version.revision = 1;
    }
    let shown = Shown::Signed {
        message: learned,
        author: dure_team::identity::PersonRef {
            principal: joined.principal.clone(),
            person_key: *organization.member.keys.person(),
        },
    };
    {
        let memory = client.memory(kept).unwrap();
        let mut memory = lock(&memory);
        memory.load(&client.organizations, kept).unwrap();
        let (held, key) = memory.holding().unwrap();
        assert!(held.admit_for_tests(key, shown));
        memory.save(&client.organizations, kept).unwrap();
    }
    // Looked at, the floor finds the memory holds that much, and goes.
    assert_eq!(client.floor(kept, &message).unwrap(), None);
}

#[test]
fn nothing_is_kept_over_a_floor_another_program_saved_meanwhile() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (_host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let joined = kept.joined();
    let client_id = ClientId::new("c-6").unwrap();
    let message = mine(&organization, &client_id);
    client
        .cleared(kept, &message, &joined.device, 0, Some(2))
        .unwrap();
    let attested = client
        .attest(kept, &[], &edit(6, "x"), &ClientId::new("dc-1").unwrap())
        .unwrap();
    let failed = client
        .keep_unsent(kept, &message, &joined.device, 2, &attested, false)
        .unwrap_err();
    assert_eq!(failed.error, ClientError::Unsignable);
    assert!(client
        .keep_unsent(kept, &message, &joined.device, 3, &attested, false)
        .is_ok());
}

#[test]
fn a_deletion_with_no_answer_is_sent_again_as_it_went() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let first = signed(
        &organization,
        &general,
        organization.head(),
        6,
        "this",
        None,
    );
    let delete = || Command::Delete {
        conversation: dure_team::id::ResourceId::new("general").unwrap(),
        seq: 6,
        signed: None,
    };
    host.then(opens(3, messages_page(vec![first])));
    host.then(no_answer(4));
    assert!(not_sent(client.send_change(
        kept,
        delete(),
        None,
        Some(&theos(6)),
        9
    )));
    let went = host.seen().pop().unwrap().frames;
    host.then(opens(
        5,
        json!({ "frame": "reply", "document": { "reply": "deleted", "revision": 1 } }),
    ));
    client
        .send_change(kept, delete(), None, Some(&theos(6)), 30)
        .unwrap();
    let seen = host.seen();
    assert_eq!(seen.len(), 1);
    // The same bytes, the attestation too.
    assert_eq!(seen[0].frames, went);
}

#[test]
fn another_post_under_a_kept_posts_client_id_is_not_signed() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.then(no_answer(3));
    assert!(not_sent(client.send_change(
        kept,
        post("c-new", "hello"),
        None,
        None,
        5
    )));
    host.seen();
    let failed = client
        .send_change(kept, post("c-new", "something else"), None, None, 9)
        .unwrap_err();
    assert_eq!(failed.error, ClientError::ClientIdUsed);
    assert!(host.seen().is_empty());
    assert_eq!(client.all_unsent(kept).unwrap().len(), 1);
}

#[test]
fn a_reset_of_a_tampered_memory_leaves_unsent_changes_and_floors_and_still_refuses_an_older_revision(
) {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    // An answered edit, with its floor, and a post not sent yet.
    let first = signed(
        &organization,
        &general,
        organization.head(),
        6,
        "this",
        None,
    );
    host.then(opens(3, messages_page(vec![first.clone()])));
    host.then(edited(4));
    client
        .send_change(kept, edit(6, "now this"), None, Some(&theos(6)), 9)
        .unwrap();
    host.then(no_answer(5));
    assert!(not_sent(client.send_change(
        kept,
        post("c-new", "hello"),
        None,
        None,
        10
    )));
    // The memory's files changed outside the app: it does not hold.
    let directory = organization.member.organizations.directory().to_owned();
    std::fs::remove_file(directory.join(format!("{}.journal", kept.id()))).unwrap();
    assert!(!client.memory_holds(kept).unwrap());
    client.reset_memory(kept).unwrap();
    assert!(client.memory_holds(kept).unwrap());
    // The unsent post and the edit's floor stay.
    assert_eq!(client.all_unsent(kept).unwrap().len(), 1);
    let client_id = ClientId::new("c-6").unwrap();
    assert_eq!(
        client
            .floor(kept, &mine(&organization, &client_id))
            .unwrap(),
        Some(1)
    );
    // A host serving the message as before the edit is still refused.
    host.seen();
    host.then(opens(6, messages_page(vec![first])));
    let failed = client
        .send_change(kept, edit(6, "now that"), None, Some(&theos(6)), 11)
        .unwrap_err();
    assert_eq!(failed.error, ClientError::Unsignable);
    assert_eq!(host.seen().len(), 1, "only the message was read");
}

#[test]
fn a_memory_that_holds_is_not_reset() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (_host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let failed = client.reset_memory(kept).unwrap_err();
    assert_eq!(failed.error, ClientError::MemoryHolds);
}

/// What a window is told of a post kept unsent, so that its words, and whom
/// it mentions, can go back to the person if the host refuses it later.
#[test]
fn a_kept_post_tells_its_words_and_whom_it_mentions() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.then(no_answer(3));
    let Command::Post {
        conversation,
        thread,
        body,
        attachments,
        client_id,
        signed,
        ..
    } = post("c-a", "hello @ada")
    else {
        unreachable!()
    };
    let command = Command::Post {
        conversation,
        thread,
        body,
        mentions: vec![PrincipalId::new(OWNER).unwrap()],
        attachments,
        client_id,
        ask: None,
        answers: None,
        replaces: None,
        signed,
    };
    assert!(not_sent(client.send_change(kept, command, None, None, 5)));
    let told: Vec<Value> = client
        .all_unsent(kept)
        .unwrap()
        .into_iter()
        .filter_map(super::super::commands::shown_unsent)
        .map(|shown| serde_json::to_value(shown).unwrap())
        .collect();
    assert_eq!(
        told,
        [json!({
            "conversation": "general",
            "change": "post",
            "message": "c-a",
            "body": "hello @ada",
            "mentions": [OWNER],
            "revision": 0,
        })]
    );
}
