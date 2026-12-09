use dure_team::conversation::ConversationKind;
use dure_team::host::{Answer, Listed, MessagePage};
use serde_json::{json, Value};

use super::super::test_host::*;
use super::*;

/// The host's answer `document`, as a call ends with it.
fn answered(document: Answer) -> Value {
    json!({ "frame": "answer", "document": serde_json::to_value(document).unwrap() })
}

fn listing(conversations: &[&Conversation]) -> Value {
    answered(Answer::Conversations {
        items: conversations
            .iter()
            .map(|conversation| Listed {
                conversation: (*conversation).clone(),
                last_read_seq: 0,
                unread: 0,
                mentions: 0,
                notifications: None,
                retention: None,
            })
            .collect(),
        next: None,
        valid_until_ms: None,
    })
}

fn page(messages: Vec<Message>) -> Value {
    answered(Answer::Messages(MessagePage {
        messages,
        more: true,
        following: None,
    }))
}

/// What each call asked the host, by its `read`.
fn asked(host: &TestHost) -> Vec<String> {
    host.seen()
        .iter()
        .map(|seen| {
            let frame: Value = serde_json::from_slice(&seen.frames[0]).unwrap();
            frame["document"]["read"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

#[test]
fn a_timeline_shows_what_its_authors_signed_and_agents_and_counts_the_rest() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let general = conversation(ConversationKind::Channel);
    let posted = signed(
        &organization,
        &general,
        organization.head(),
        1,
        "hello",
        None,
    );
    let agents = agents(&general, 2, "on it");
    let mut changed = signed(&organization, &general, organization.head(), 3, "yes", None);
    changed.body = "no".into();
    host.then(opens(
        2,
        page(vec![posted.clone(), agents.clone(), changed]),
    ));
    host.then(opens(3, listing(&[&general])));

    let read = client
        .timeline(&organization.member.kept, &general.id, Range::Latest, 50)
        .unwrap()
        .document;
    assert_eq!(read.checked.dropped, 1);
    assert!(matches!(
        read.checked.shown.as_slice(),
        [Shown::Signed { message: first, .. }, Shown::Agent { message: second }]
            if *first == posted && *second == agents
    ));
    assert!(read.more);
    assert_eq!(asked(&host)[1..], ["timeline", "conversations"]);
}

#[test]
fn a_conversation_the_host_listed_is_not_asked_for_again() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let general = conversation(ConversationKind::Channel);
    let kept = &organization.member.kept;
    host.then(opens(2, listing(&[&general])));
    let listed = client.conversations(kept, None, 50).unwrap().document;
    assert_eq!(listed.items.len(), 1);

    let posted = signed(
        &organization,
        &general,
        organization.head(),
        1,
        "hello",
        None,
    );
    host.then(opens(3, page(vec![posted])));
    let read = client
        .timeline(kept, &general.id, Range::Latest, 50)
        .unwrap();
    assert_eq!(read.document.checked.shown.len(), 1);
    assert_eq!(asked(&host)[1..], ["conversations", "timeline"]);
}

#[test]
fn in_a_conversation_the_host_does_not_list_nothing_is_shown() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let general = conversation(ConversationKind::Channel);
    let posted = signed(
        &organization,
        &general,
        organization.head(),
        1,
        "hello",
        None,
    );
    host.then(opens(2, page(vec![posted])));
    host.then(opens(3, listing(&[])));

    let read = client
        .timeline(&organization.member.kept, &general.id, Range::Latest, 50)
        .unwrap()
        .document;
    assert_eq!(read.checked.shown, []);
    assert_eq!(read.checked.dropped, 1);
}

#[test]
fn a_threads_replies_are_shown_under_their_root_which_is_checked_first() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let kept = &organization.member.kept;
    let general = conversation(ConversationKind::Channel);
    host.then(opens(2, listing(&[&general])));
    client.conversations(kept, None, 50).unwrap();

    let root = signed(
        &organization,
        &general,
        organization.head(),
        4,
        "a question",
        None,
    );
    let reply = signed(
        &organization,
        &general,
        organization.head(),
        5,
        "an answer",
        Some(&root),
    );
    host.then(opens(3, page(vec![reply.clone()])));
    // The root, as the timeline has it.
    host.then(opens(4, page(vec![root.clone()])));
    let read = client
        .thread(kept, &general.id, 4, Range::Latest, 50)
        .unwrap()
        .document;
    assert!(matches!(
        read.checked.shown.as_slice(),
        [Shown::Signed { message, .. }] if *message == reply
    ));
    let roots: Vec<Value> = host.seen()[3..]
        .iter()
        .map(|seen| serde_json::from_slice::<Value>(&seen.frames[0]).unwrap()["document"].clone())
        .collect();
    assert_eq!(
        roots,
        [
            json!({ "read": "timeline", "conversation": "general", "range": { "after": 3 }, "limit": 1 })
        ]
    );
}

#[test]
fn under_a_root_that_does_not_hold_or_is_another_message_no_reply_is_shown() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let kept = &organization.member.kept;
    let general = conversation(ConversationKind::Channel);
    host.then(opens(2, listing(&[&general])));
    client.conversations(kept, None, 50).unwrap();
    let root = signed(
        &organization,
        &general,
        organization.head(),
        4,
        "a question",
        None,
    );
    let reply = signed(
        &organization,
        &general,
        organization.head(),
        5,
        "an answer",
        Some(&root),
    );

    let mut changed = root.clone();
    changed.body = "another question".into();
    let next_one = signed(
        &organization,
        &general,
        organization.head(),
        6,
        "later",
        None,
    );
    for (uses, served) in [(3, vec![changed]), (5, vec![next_one]), (7, Vec::new())] {
        host.then(opens(uses, page(vec![reply.clone()])));
        host.then(opens(uses + 1, page(served)));
        let read = client
            .thread(kept, &general.id, 4, Range::Latest, 50)
            .unwrap()
            .document;
        assert_eq!(read.checked.shown, []);
        assert_eq!(read.checked.dropped, 1);
    }
}

#[test]
fn the_conversations_kept_for_an_organization_are_bounded() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let kept = &organization.member.kept;
    let many: Vec<Conversation> = (0..MAX_CONVERSATIONS + 10)
        .map(|n| {
            let mut conversation = conversation(ConversationKind::Channel);
            conversation.id = ResourceId::new(format!("c-{n}")).unwrap();
            conversation
        })
        .collect();
    client.keep_conversations(kept, &many);
    let known = lock(&client.home.conversations)[kept.id()].len();
    assert_eq!(known, MAX_CONVERSATIONS);
    assert!(client
        .kept_conversation(kept, &many[MAX_CONVERSATIONS + 9].id)
        .is_some());
}
