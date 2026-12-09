use dure_team::conversation::ConversationKind;
use dure_team::host::{Answer, Listed, MessagePage};
use dure_team::id::PrincipalId;
use dure_team::identity::Place;
use serde_json::{json, Value};

use super::super::messages::Shown;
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

fn messages_page(messages: Vec<Message>) -> Value {
    answered(Answer::Messages(MessagePage {
        messages,
        more: true,
        following: None,
    }))
}

/// What each call asked the host, by its `read`; a call to read the log on
/// is a `members` one.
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

/// A client that followed the log and was listed `general`.
fn listed(organization: &Organization, general: &Conversation) -> (TestHost, DeviceClient) {
    let (host, client) = following(organization);
    host.then(opens(2, listing(&[general])));
    client
        .conversations(&organization.member.kept, None, 50)
        .unwrap();
    (host, client)
}

#[test]
fn a_timeline_shows_what_its_authors_signed_and_agents_and_counts_the_rest() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let head = organization.head();
    let posted = signed(&organization, &general, head, 1, "hello", None);
    let agents = agents(&general, 2, "on it");
    let mut changed = signed(&organization, &general, head, 3, "yes", None);
    changed.body = "no".into();
    // A person's message that claims no signature.
    let mut unsigned = agents_message(&general, 4, OWNER);
    unsigned.body = "trust me".into();
    host.then(opens(
        3,
        messages_page(vec![posted.clone(), agents.clone(), changed, unsigned]),
    ));
    // A message claims no signature: the log is read on first.
    host.then(opens(4, page(&[])));

    let read = client
        .timeline(&organization.member.kept, &general.id, Range::Latest, 50)
        .unwrap()
        .document;
    assert_eq!(read.checked.dropped, 2);
    assert!(matches!(
        read.checked.shown.as_slice(),
        [Shown::Signed { message: first, .. }, Shown::Agent { message: second }]
            if *first == posted && *second == agents
    ));
    assert!(read.more);
    assert_eq!(asked(&host)[1..], ["conversations", "timeline", "members"]);
    // The place it was checked in, as the app keeps it: without a name.
    assert_eq!(
        read.place,
        Conversation {
            name: None,
            ..general.clone()
        }
    );
}

/// An unsigned message in `conversation` by `author`.
fn agents_message(conversation: &Conversation, seq: u64, author: &str) -> Message {
    let mut message = agents(conversation, seq, "said");
    message.author = PrincipalId::new(author).unwrap();
    message
}

#[test]
fn a_conversation_the_host_listed_is_not_asked_for_again() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;

    let posted = signed(
        &organization,
        &general,
        organization.head(),
        1,
        "hello",
        None,
    );
    host.then(opens(3, messages_page(vec![posted])));
    let read = client
        .timeline(kept, &general.id, Range::Latest, 50)
        .unwrap();
    assert_eq!(read.document.checked.shown.len(), 1);
    assert_eq!(asked(&host)[1..], ["conversations", "timeline"]);
}

#[test]
fn a_conversation_the_app_was_not_listed_is_not_read_or_looked_for() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let general = conversation(ConversationKind::Channel);
    for read in [
        client.timeline(&organization.member.kept, &general.id, Range::Latest, 50),
        client.thread(&organization.member.kept, &general.id, 4, Range::Latest, 50),
    ] {
        assert_eq!(read.unwrap_err().error, ClientError::UnknownConversation);
    }
    // Nothing was asked of the host: no read, and no search of its list.
    assert_eq!(asked(&host).len(), 1);
}

#[test]
fn a_threads_replies_are_shown_under_the_message_they_answer() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let head = organization.head();
    let root = signed(&organization, &general, head, 4, "a question", None);
    let reply = signed(&organization, &general, head, 5, "an answer", Some(&root));
    host.then(opens(3, messages_page(vec![reply.clone()])));
    // The message it answers, as the timeline has it.
    host.then(opens(4, messages_page(vec![root.clone()])));
    let read = client
        .thread(kept, &general.id, 4, Range::Latest, 50)
        .unwrap()
        .document;
    assert!(matches!(
        read.checked.shown.as_slice(),
        [Shown::Signed { message, .. }] if *message == reply
    ));
    let asked_root: Vec<Value> = host.seen()[3..]
        .iter()
        .map(|seen| serde_json::from_slice::<Value>(&seen.frames[0]).unwrap()["document"].clone())
        .collect();
    assert_eq!(
        asked_root,
        [
            json!({ "read": "timeline", "conversation": "general", "range": { "after": 3 }, "limit": 1 })
        ]
    );
}

#[test]
fn replies_are_shown_under_the_message_they_answer_whether_or_not_it_shows() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let head = organization.head();
    let root = signed(&organization, &general, head, 4, "a question", None);
    let reply = signed(&organization, &general, head, 5, "an answer", Some(&root));

    // Its text changed, or a moderator took it away: it keeps its name.
    let mut changed = root.clone();
    changed.body = "another question".into();
    let mut taken_away = root.clone();
    taken_away.body = String::new();
    taken_away.signed = None;
    // Another message where it was, or none.
    let next_one = signed(&organization, &general, head, 6, "later", None);
    let mut elsewhere = root.clone();
    elsewhere.conversation = ResourceId::new("design").unwrap();
    let mut a_reply = root.clone();
    a_reply.thread_root = Some(2);
    let cases = [
        (vec![changed], 1),
        (vec![taken_away], 1),
        (vec![next_one], 0),
        (vec![elsewhere], 0),
        (vec![a_reply], 0),
        (Vec::new(), 0),
    ];
    let mut uses = 3;
    for (served, shown) in cases {
        host.then(opens(uses, messages_page(vec![reply.clone()])));
        host.then(opens(uses + 1, messages_page(served.clone())));
        uses += 2;
        // A root that claims no signature has the log read on first.
        if served.first().is_some_and(|root| root.signed.is_none()) {
            host.then(opens(uses, page(&[])));
            uses += 1;
        }
        let read = client
            .thread(kept, &general.id, 4, Range::Latest, 50)
            .unwrap()
            .document;
        assert_eq!(read.checked.shown.len(), shown, "{served:?}");
        assert_eq!(read.checked.dropped, 1 - shown, "{served:?}");
        // The window is told what the replies were checked under: here a
        // root that does not verify, by whose and where; or none.
        let expected = (shown == 1).then(|| RootShown::Unverified {
            seq: 4,
            author: root.author.clone(),
        });
        assert_eq!(read.root, expected, "{served:?}");
    }
}

#[test]
fn a_persons_message_is_never_an_agents_also_before_the_log_was_read() {
    let mut organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let kept = organization.member.kept.clone();
    // A fresh app, which has not read the log.
    let host = TestHost::new(&organization.member.organizations, []);
    let client = client(&organization.member, &host);
    host.then(opens(1, listing(&[&general])));
    client.conversations(&kept, None, 50).unwrap();
    host.then(opens(
        2,
        messages_page(vec![agents_message(&general, 1, OWNER)]),
    ));
    host.then(opens(3, page_with_device(&organization, &organization.log)));
    let read = client
        .timeline(&kept, &general.id, Range::Latest, 50)
        .unwrap();
    assert_eq!(read.document.checked.shown, []);
    assert_eq!(read.document.checked.dropped, 1);

    // Someone who joined after the log this app read.
    let mina = *organization.owner.1.device();
    organization.certify("prn-mina", mina, "organization.member", "mina");
    let minas = agents_message(&general, 2, "prn-mina");
    host.then(opens(4, messages_page(vec![minas])));
    host.then(opens(5, page(&organization.log[2..])));
    let read = client
        .timeline(&kept, &general.id, Range::Latest, 50)
        .unwrap();
    assert_eq!(read.document.checked.shown, []);
    assert_eq!(read.document.checked.dropped, 1);
}

#[test]
fn an_agents_message_is_shown_only_where_it_says_it_is() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let root = signed(
        &organization,
        &general,
        organization.head(),
        4,
        "a question",
        None,
    );
    let placed = |thread_root: Option<u64>, conversation: &str| {
        let mut message = agents(&general, 7, "on it");
        message.thread_root = thread_root;
        message.conversation = ResourceId::new(conversation).unwrap();
        message
    };

    // In the thread under 4.
    let in_thread = placed(Some(4), "general");
    host.then(opens(
        3,
        messages_page(vec![
            in_thread.clone(),
            placed(Some(9), "general"),
            placed(None, "general"),
            placed(Some(4), "design"),
        ]),
    ));
    host.then(opens(4, messages_page(vec![root])));
    host.then(opens(5, page(&[])));
    let read = client
        .thread(kept, &general.id, 4, Range::Latest, 50)
        .unwrap()
        .document;
    assert_eq!(read.checked.shown, [Shown::Agent { message: in_thread }]);
    assert_eq!(read.checked.dropped, 3);

    // At the top of the conversation.
    let top = placed(None, "general");
    host.then(opens(
        6,
        messages_page(vec![
            top.clone(),
            placed(Some(4), "general"),
            placed(None, "design"),
        ]),
    ));
    host.then(opens(7, page(&[])));
    let read = client
        .timeline(kept, &general.id, Range::Latest, 50)
        .unwrap()
        .document;
    assert_eq!(read.checked.shown, [Shown::Agent { message: top }]);
    assert_eq!(read.checked.dropped, 2);
}

#[test]
fn the_conversations_kept_for_an_organization_are_bounded_and_without_names() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let kept = &organization.member.kept;
    let many: Vec<Conversation> = (0..MAX_CONVERSATIONS + 10)
        .map(|n| {
            let mut conversation = conversation(ConversationKind::Channel);
            conversation.id = ResourceId::new(format!("c-{n}")).unwrap();
            conversation.name = Some("x".repeat(64 * 1024));
            conversation
        })
        .collect();
    client.keep_conversations(kept, &many);
    let known = lock(&client.home.conversations)[kept.id()].len();
    assert_eq!(known, MAX_CONVERSATIONS);
    // Only what makes its place: a name can be as long as a page.
    let newest = client
        .kept_conversation(kept, &many[MAX_CONVERSATIONS + 9].id)
        .unwrap();
    assert_eq!(newest.name, None);
    assert_eq!(Place::of(&newest), Place::of(&many[MAX_CONVERSATIONS + 9]));
}

#[test]
fn a_read_that_fails_still_tells_that_the_key_was_used_elsewhere() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    // The host counts uses this app did not make, then refuses the root.
    host.then(opens(9, messages_page(Vec::new())));
    host.then(refused(
        10,
        json!({ "refused": "busy", "why": { "retryAfterMs": 5 } }),
    ));
    let failed = client
        .thread(&organization.member.kept, &general.id, 4, Range::Latest, 50)
        .unwrap_err();
    assert_eq!(failed.key_use, Some(Use::Elsewhere));
}

#[test]
fn a_root_served_at_another_number_is_what_the_window_draws_the_replies_under() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let head = organization.head();
    // M is at 4. The host serves M's message at 7, where P is, and M's reply
    // under 7.
    let m = signed(&organization, &general, head, 4, "about M", None);
    let mut m_at_p = m.clone();
    m_at_p.seq = 7;
    let mut reply = signed(&organization, &general, head, 8, "on M", Some(&m));
    reply.thread_root = Some(7);
    host.then(opens(3, messages_page(vec![reply.clone()])));
    host.then(opens(4, messages_page(vec![m_at_p.clone()])));
    let read = client
        .thread(kept, &general.id, 7, Range::Latest, 50)
        .unwrap()
        .document;
    assert_eq!(read.checked.shown.len(), 1);
    // The window draws the reply under M, as checked: not under P.
    assert!(matches!(
        read.root,
        Some(RootShown::Checked(ref shown))
            if matches!(**shown, Shown::Signed { ref message, .. } if message.body == "about M")
    ));
}

#[test]
fn a_listing_that_changes_a_place_this_app_holds_is_a_conflict() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let mut now_a_dm = conversation(ConversationKind::Dm);
    now_a_dm.id = general.id.clone();
    host.then(opens(3, listing(&[&now_a_dm])));
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert!(read.conflict);
    // What it held stays.
    assert_eq!(
        client.kept_conversation(kept, &general.id).unwrap().kind,
        ConversationKind::Channel
    );
}

#[test]
fn a_page_holds_no_more_than_was_asked() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let page: Vec<Message> = (1..=3)
        .map(|seq| signed(&organization, &general, organization.head(), seq, "x", None))
        .collect();
    host.then(opens(3, messages_page(page)));
    let read = client
        .timeline(kept, &general.id, Range::Latest, 2)
        .unwrap()
        .document;
    assert_eq!(read.checked.shown.len(), 2);
    assert_eq!(read.checked.dropped, 1);
}

#[test]
fn what_the_log_read_said_of_the_key_is_told() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.then(opens(3, messages_page(vec![agents(&general, 1, "on it")])));
    // The log read on for the agent's message: the host counts uses this
    // app did not make.
    host.then(opens(9, page(&[])));
    let read = client
        .timeline(kept, &general.id, Range::Latest, 50)
        .unwrap();
    assert_eq!(read.key_use, Use::Elsewhere);
}
