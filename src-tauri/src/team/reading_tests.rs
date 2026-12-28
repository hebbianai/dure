use dure_team::conversation::ConversationKind;
use dure_team::host::Event;
use dure_team::id::PrincipalId;
use dure_team::identity::Place;
use serde_json::{json, Value};

use super::super::messages::Shown;
use super::super::test_host::*;
use super::*;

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
    // The place it was checked in, as the app keeps it, with the name the
    // host lists it by.
    assert_eq!(read.place, general);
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
    let members = client.channel_members(&organization.member.kept, &general.id, None, 50);
    assert_eq!(members.unwrap_err().error, ClientError::UnknownConversation);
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
fn a_conversations_messages_show_with_each_reply_checked_under_its_root() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let head = organization.head();
    let root = signed(&organization, &general, head, 4, "a question", None);
    let reply = signed(&organization, &general, head, 5, "an answer", Some(&root));
    let later = signed(&organization, &general, head, 6, "later", None);
    let lost = signed(&organization, &general, head, 2, "gone", None);
    let orphan = signed(&organization, &general, head, 7, "to it", Some(&lost));
    // A reply to a message the page holds: that one is its root.
    let under_later = signed(&organization, &general, head, 8, "re", Some(&later));
    host.then(opens(
        3,
        messages_page(vec![reply.clone(), later.clone(), orphan, under_later]),
    ));
    // Each other root, as the timeline has it, once for its replies, by
    // number: the message at 2 is no longer there.
    host.then(opens(4, messages_page(Vec::new())));
    host.then(opens(5, messages_page(vec![root.clone()])));
    let read = client
        .all_messages(kept, &general.id, Range::Latest, 50)
        .unwrap()
        .document;
    assert_eq!(numbers(&read), [5, 6, 8]);
    assert_eq!((read.checked.dropped, read.checked.missing), (1, Some(7)));
    assert_eq!(read.root, None);
    assert!(read.more);
    let documents: Vec<Value> = host.seen()[2..]
        .iter()
        .map(|seen| serde_json::from_slice::<Value>(&seen.frames[0]).unwrap())
        .collect();
    assert_eq!(
        documents[0]["requires"],
        json!(["messages.read.v1", "signatures.v1"])
    );
    assert_eq!(
        documents[0]["document"],
        json!({ "read": "messages", "conversation": "general", "range": "latest", "limit": 50 })
    );
    let roots: Vec<&Value> = documents[1..].iter().map(|each| &each["document"]["range"]).collect();
    assert_eq!(roots, [&json!({ "after": 1 }), &json!({ "after": 3 })]);
}

#[test]
fn a_host_that_offers_no_read_of_all_messages_says_so() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let missing = json!({ "refused": "feature_missing", "why": { "feature": "messages.read.v1" } });
    host.then(refused(
        3,
        json!({ "frame": "refused", "document": missing.clone() }),
    ));
    let failed = client
        .all_messages(&organization.member.kept, &general.id, Range::Latest, 50)
        .unwrap_err();
    assert_eq!(failed.error, ClientError::Refused(missing));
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
    client.keep_conversations(kept, &many).unwrap();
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

/// A window is told where the newest message is missing that the check let
/// nothing of show. One past what a page holds is missing nowhere: it is
/// still there to read.
#[test]
fn the_newest_message_left_out_is_named_by_its_number() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let at = |seq, as_signed: bool| {
        let mut message = signed(
            &organization,
            &general,
            organization.head(),
            seq,
            "yes",
            None,
        );
        if !as_signed {
            message.body = "no".into();
        }
        message
    };
    let read = |hello, served: Vec<Message>, limit| {
        host.then(opens(hello, messages_page(served)));
        let read = client
            .timeline(kept, &general.id, Range::Latest, limit)
            .unwrap();
        let checked = read.document.checked;
        (checked.shown.len(), checked.dropped, checked.missing)
    };
    let served = vec![at(4, true), at(5, false), at(6, false), at(7, true)];
    assert_eq!(read(3, served, 50), (2, 2, Some(6)));
    assert_eq!(read(4, vec![at(4, true), at(7, true)], 1), (1, 1, None));
}

/// A host that lists the open channel as a private conversation does not make
/// it one in the window: the person would write there what is meant for one.
#[test]
fn a_place_this_app_holds_is_listed_as_held_whatever_the_host_lists() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let mut now_a_dm = conversation(ConversationKind::Dm);
    now_a_dm.id = general.id.clone();
    now_a_dm.last_seq = general.last_seq + 9;
    let mut design = conversation(ConversationKind::Channel);
    design.id = ResourceId::new("design").unwrap();
    host.then(opens(3, listing(&[&now_a_dm, &design])));
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert_eq!(read.conflicting, [told_as(&now_a_dm)]);
    // How far its messages go is the host's to say of any conversation: what
    // is marked read there reaches the newest.
    let as_held = Conversation {
        last_seq: now_a_dm.last_seq,
        ..general.clone()
    };
    let places: Vec<_> = read.items.iter().map(|item| &item.conversation).collect();
    assert_eq!(places, [&as_held, &design]);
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

#[test]
fn a_watch_page_shows_its_checked_messages_and_its_other_events_in_order() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let head = organization.head();
    let root = signed(&organization, &general, head, 4, "a question", None);
    let reply = signed(&organization, &general, head, 5, "an answer", Some(&root));
    let posted = signed(&organization, &general, head, 6, "hello", None);
    let mut changed = signed(&organization, &general, head, 7, "yes", None);
    changed.body = "no".into();
    let agents = agents(&general, 8, "on it");
    let purged = Event::Purged {
        conversation: general.id.clone(),
        through: 2,
    };
    // The log read on for the agent's message at the top, then the reply's
    // root.
    host.then(opens(3, page(&[])));
    host.then(opens(4, messages_page(vec![root])));

    let shown = client
        .check_events(
            kept,
            vec![
                Event::Posted(posted.clone()),
                purged.clone(),
                Event::Edited(changed),
                Event::Posted(reply.clone()),
                Event::Posted(agents.clone()),
            ],
            &WatchStop::default(),
        )
        .unwrap();
    assert_eq!(shown.dropped, 1);
    assert_eq!(
        shown.missing,
        [Missing {
            conversation: general.id.clone(),
            thread: None,
            seq: 7,
        }]
    );
    assert!(matches!(
        shown.events.as_slice(),
        [
            ShownEvent::Message { change: Change::Posted, shown: Shown::Signed { message: first, .. }, .. },
            ShownEvent::Other(other),
            ShownEvent::Message { change: Change::Posted, shown: Shown::Signed { message: second, .. }, .. },
            ShownEvent::Message { change: Change::Posted, shown: Shown::Agent { message: third }, .. },
        ] if *first == posted && *other == purged && *second == reply && *third == agents
    ));
}

#[test]
fn a_conversation_a_watch_page_tells_of_is_known_from_then_on() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let kept = &organization.member.kept;
    let mut design = conversation(ConversationKind::Channel);
    design.id = ResourceId::new("design").unwrap();
    let posted = signed(
        &organization,
        &design,
        organization.head(),
        1,
        "hello",
        None,
    );
    let shown = client
        .check_events(
            kept,
            vec![Event::Conversation(design.clone()), Event::Posted(posted)],
            &WatchStop::default(),
        )
        .unwrap();
    assert_eq!(shown.dropped, 0);
    assert_eq!(shown.events.len(), 2);
    // Nothing was asked of the host: the page said what the conversation is.
    assert_eq!(host.seen().len(), 1);

    // In a conversation the host does not list, and under a root not there,
    // nothing is shown.
    let mut elsewhere = signed(&organization, &design, organization.head(), 2, "x", None);
    elsewhere.conversation = ResourceId::new("nowhere").unwrap();
    let root = signed(&organization, &design, organization.head(), 3, "q", None);
    let reply = signed(
        &organization,
        &design,
        organization.head(),
        4,
        "a",
        Some(&root),
    );
    host.then(opens(2, messages_page(Vec::new())));
    let shown = client
        .check_events(
            kept,
            vec![Event::Posted(elsewhere), Event::Posted(reply)],
            &WatchStop::default(),
        )
        .unwrap();
    assert_eq!(shown.events, []);
    assert_eq!(shown.dropped, 2);
}

#[test]
fn a_watch_page_reads_the_log_once_and_shows_what_messages_say_of_themselves() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let mut design = conversation(ConversationKind::Channel);
    design.id = ResourceId::new("design").unwrap();
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let posted = signed(&organization, &general, organization.head(), 1, "hi", None);
    host.then(opens(3, page(&[])));
    let shown = client
        .check_events(
            kept,
            vec![
                Event::Conversation(design.clone()),
                Event::Posted(agents(&general, 2, "on it")),
                Event::Posted(agents(&design, 3, "on it too")),
                // A message never deleted, told as deleted.
                Event::Deleted(posted.clone()),
            ],
            &WatchStop::default(),
        )
        .unwrap();
    assert_eq!(shown.dropped, 0);
    assert_eq!(asked(&host)[2..], ["members"]);
    assert!(matches!(
        shown.events.last(),
        Some(ShownEvent::Message {
            change: Change::Posted,
            ..
        })
    ));
}

#[test]
fn a_reply_in_a_watch_page_is_shown_only_under_the_message_it_answers() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let root = signed(&organization, &general, organization.head(), 4, "q", None);
    let reply = signed(
        &organization,
        &general,
        organization.head(),
        5,
        "a",
        Some(&root),
    );
    let mut another = signed(
        &organization,
        &general,
        organization.head(),
        4,
        "else",
        None,
    );
    another.client_id = dure_team::id::ClientId::new("c-other").unwrap();
    host.then(opens(3, messages_page(vec![another])));
    let shown = client
        .check_events(kept, vec![Event::Posted(reply)], &WatchStop::default())
        .unwrap();
    assert_eq!(shown.events, []);
    assert_eq!(shown.dropped, 1);
}

#[test]
fn a_watch_page_looks_for_no_conversation_and_asks_nothing_once_stopped() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let kept = &organization.member.kept;
    let elsewhere = |n: usize| {
        let mut conversation = conversation(ConversationKind::Channel);
        conversation.id = ResourceId::new(format!("c-{n}")).unwrap();
        Event::Posted(signed(
            &organization,
            &conversation,
            organization.head(),
            1,
            "x",
            None,
        ))
    };
    // Conversations the app was not listed: given up on, and the page is
    // incomplete. The host's list is not searched.
    let shown = client
        .check_events(kept, (0..6).map(elsewhere).collect(), &WatchStop::default())
        .unwrap();
    assert_eq!(shown.dropped, 6);
    assert!(shown.incomplete);
    assert_eq!(asked(&host).len(), 1, "only the log, when it was followed");

    // Stopped: a reply's root is not asked for.
    let general = conversation(ConversationKind::Channel);
    client.keep_conversations(kept, [&general]).unwrap();
    let root = signed(&organization, &general, organization.head(), 4, "q", None);
    let reply = signed(
        &organization,
        &general,
        organization.head(),
        5,
        "a",
        Some(&root),
    );
    let stop = WatchStop::default();
    stop.stop();
    let shown = client
        .check_events(kept, vec![Event::Posted(reply)], &stop)
        .unwrap();
    assert_eq!(shown.dropped, 1);
    assert!(shown.incomplete);
    assert_eq!(host.seen().len(), 0, "nothing more was asked");
}

#[test]
fn a_watch_page_that_fails_still_tells_that_the_key_was_used_elsewhere() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let head = organization.head();
    let first = signed(&organization, &general, head, 4, "q", None);
    let second = signed(&organization, &general, head, 6, "r", None);
    let to_first = signed(&organization, &general, head, 5, "a", Some(&first));
    let to_second = signed(&organization, &general, head, 7, "b", Some(&second));
    // The first root is served with uses this app did not make; the second
    // is refused.
    host.then(opens(9, messages_page(vec![first])));
    host.then(refused(
        10,
        json!({ "refused": "busy", "why": { "retryAfterMs": 5 } }),
    ));
    let failed = client
        .check_events(
            kept,
            vec![Event::Posted(to_first), Event::Posted(to_second)],
            &WatchStop::default(),
        )
        .unwrap_err();
    assert_eq!(failed.key_use, Some(Use::Elsewhere));
}

#[test]
fn a_reply_in_a_watch_page_comes_with_the_root_it_was_checked_under_and_its_place() {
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
    host.then(opens(3, messages_page(vec![m_at_p])));
    let shown = client
        .check_events(kept, vec![Event::Posted(reply)], &WatchStop::default())
        .unwrap();
    let [ShownEvent::Message { place, root, .. }] = shown.events.as_slice() else {
        panic!("one reply: {shown:?}");
    };
    assert_eq!(place.id, general.id);
    // The window draws the reply under M, as checked: not under P.
    assert!(matches!(
        root.as_deref(),
        Some(RootShown::Checked(shown))
            if matches!(**shown, Shown::Signed { ref message, .. } if message.body == "about M")
    ));
}

#[test]
fn the_conversation_used_longest_ago_goes_first() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let kept = &organization.member.kept;
    let numbered = |n: usize| {
        let mut conversation = conversation(ConversationKind::Channel);
        conversation.id = ResourceId::new(format!("c-{n}")).unwrap();
        conversation
    };
    let many: Vec<Conversation> = (0..MAX_CONVERSATIONS).map(numbered).collect();
    client.keep_conversations(kept, &many).unwrap();
    // The first one is shown again; the second is not.
    assert!(client.kept_conversation(kept, &many[0].id).is_some());
    client
        .keep_conversations(kept, [&numbered(MAX_CONVERSATIONS)])
        .unwrap();
    assert!(client.kept_conversation(kept, &many[0].id).is_some());
    assert!(client.kept_conversation(kept, &many[1].id).is_none());
}

#[test]
fn an_answer_is_cut_to_fifty_whatever_a_window_asks() {
    let mut items: Vec<u32> = (0..60).collect();
    assert_eq!(cut(&mut items, 200, Keep::Oldest), 10);
    assert_eq!(items.len(), dure_team::host::MAX_PAGE_ITEMS);
    assert_eq!(items.first(), Some(&0));
    let mut items: Vec<u32> = (0..60).collect();
    assert_eq!(cut(&mut items, 200, Keep::Newest), 10);
    assert_eq!((items.first(), items.last()), (Some(&10), Some(&59)));
    let mut items: Vec<u32> = (0..60).collect();
    assert_eq!(cut(&mut items, 20, Keep::Oldest), 40);
    assert_eq!(cut(&mut items, 0, Keep::Oldest), 19, "at least one is kept");
}

/// The numbers of what a page shows.
fn numbers(read: &MessagesRead) -> Vec<u64> {
    read.checked
        .shown
        .iter()
        .map(|shown| match shown {
            Shown::Signed { message, .. }
            | Shown::Agent { message }
            | Shown::Removed { message } => message.seq,
        })
        .collect()
}

#[test]
fn a_page_with_more_than_was_asked_keeps_the_end_its_range_reads_from() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let served: Vec<Message> = (1..=3)
        .map(|seq| signed(&organization, &general, organization.head(), seq, "x", None))
        .collect();
    for (range, kept_numbers) in [
        (Range::Latest, [2, 3]),
        (Range::Before(4), [2, 3]),
        (Range::After(0), [1, 2]),
    ] {
        // The host says there is no more, and sends one past what was asked.
        host.then(opens(
            3,
            answered(Answer::Messages(MessagePage {
                messages: served.clone(),
                agent_deliveries: (1..=3)
                    .map(|seq| dure_team::host::AgentDelivery {
                        seq,
                        previously_taken: false,
                        retraction_taken: None,
                    })
                    .collect(),
                receipts: Vec::new(),
                progress: None,
                more: false,
                following: None,
            })),
        ));
        let read = client
            .timeline(kept, &general.id, range, 2)
            .unwrap()
            .document;
        assert_eq!(numbers(&read), kept_numbers, "{range:?}");
        assert_eq!(
            read.agent_deliveries
                .iter()
                .map(|d| d.seq)
                .collect::<Vec<_>>(),
            kept_numbers
        );
        assert_eq!(read.checked.dropped, 1);
        // What was let go of is still there to read.
        assert!(read.more, "{range:?}");
    }
}

#[test]
fn a_window_asks_the_host_for_no_more_than_an_answer_holds() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.seen();
    let limit = |host: &TestHost| {
        let seen = host.seen();
        let frame: Value = serde_json::from_slice(&seen.last().unwrap().frames[0]).unwrap();
        frame["document"]["limit"].clone()
    };
    host.then(opens(3, messages_page(Vec::new())));
    client
        .timeline(kept, &general.id, Range::Latest, 200)
        .unwrap();
    assert_eq!(limit(&host), json!(dure_team::host::MAX_PAGE_ITEMS));
    host.then(opens(3, listing(&[&general])));
    client.conversations(kept, None, 200).unwrap();
    assert_eq!(limit(&host), json!(dure_team::host::MAX_PAGE_ITEMS));
}

#[test]
fn a_cut_list_of_conversations_goes_on_after_the_last_one_kept() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let named = |id: &str| {
        let mut conversation = conversation(ConversationKind::Channel);
        conversation.id = ResourceId::new(id).unwrap();
        conversation
    };
    let (design, release) = (named("design"), named("release"));
    host.then(opens(
        3,
        listing_on(&[&general, &design, &release], Some(release.id.clone())),
    ));
    let read = client.conversations(kept, None, 2).unwrap().document;
    assert_eq!(read.dropped, 1);
    // The host's next is past the one let go of: the next page starts after
    // the last one kept.
    assert_eq!(read.next, Some(design.id.clone()));
}

#[test]
fn a_conversation_keeps_the_name_the_host_lists_it_by_now_when_a_person_can_read_it() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let named = |name: &str| Conversation {
        name: Some(name.into()),
        ..general.clone()
    };
    // Renamed: the newest listing's name.
    host.then(opens(3, listing(&[&named("launch")])));
    client.conversations(kept, None, 50).unwrap();
    assert_eq!(
        client
            .kept_conversation(kept, &general.id)
            .unwrap()
            .name
            .as_deref(),
        Some("launch")
    );
    // One that hides what it holds is not kept.
    host.then(opens(4, listing(&[&named("spam\u{200b}")])));
    client.conversations(kept, None, 50).unwrap();
    assert_eq!(
        client.kept_conversation(kept, &general.id).unwrap().name,
        None
    );
    // A name as long as a page is not kept.
    host.then(opens(5, listing(&[&named(&"x".repeat(81))])));
    client.conversations(kept, None, 50).unwrap();
    assert_eq!(
        client.kept_conversation(kept, &general.id).unwrap().name,
        None
    );
}

/// What retention took away is kept as the newest listing says, and only
/// rises: below it, a thread's first message left empty is retention's
/// mark, never shown as removed.
#[test]
fn a_conversation_keeps_what_retention_took_as_far_as_any_listing_said() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let swept = |through: u64| Conversation {
        purged_through: through,
        ..general.clone()
    };
    host.then(opens(3, listing(&[&swept(5)])));
    client.conversations(kept, None, 50).unwrap();
    let held = || client.kept_conversation(kept, &general.id).unwrap();
    assert_eq!(held().purged_through, 5);
    // An older listing takes nothing back.
    host.then(opens(4, listing(&[&swept(2)])));
    client.conversations(kept, None, 50).unwrap();
    assert_eq!(held().purged_through, 5);
}

/// Who is in a conversation, as the host says, asked of a host that says
/// it, with no more than a page and the window's limit: a cut page goes on
/// after the last one kept.
#[test]
fn who_is_in_a_conversation_is_asked_with_its_feature_and_cut_to_the_limit() {
    use dure_team::host::{ChannelMember, ChannelMembersPage};
    use dure_team::id::RoleName;
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.seen();
    let member = |id: &str| ChannelMember {
        principal: PrincipalId::new(id).unwrap(),
        roles: vec![RoleName::new("conversation.member").unwrap()],
    };
    let served = ChannelMembersPage {
        members: vec![member("prn-mina"), member("prn-theo"), member("prn-zoe")],
        next: Some(PrincipalId::new("prn-zoe").unwrap()),
    };
    host.then(opens(3, answered(Answer::ChannelMembers(served.clone()))));
    let read = client
        .channel_members(kept, &general.id, None, 200)
        .unwrap()
        .document;
    assert_eq!(read, served);
    let seen = host.seen();
    let frame: Value = serde_json::from_slice(&seen.last().unwrap().frames[0]).unwrap();
    assert_eq!(frame["document"]["read"], json!("channel_members"));
    assert_eq!(frame["document"]["limit"], json!(MAX_PAGE_ITEMS));
    assert_eq!(frame["requires"], json!(["conversations.members.v1"]));

    host.then(opens(3, answered(Answer::ChannelMembers(served))));
    let read = client
        .channel_members(kept, &general.id, None, 2)
        .unwrap()
        .document;
    assert_eq!(read.members, [member("prn-mina"), member("prn-theo")]);
    assert_eq!(read.next, Some(PrincipalId::new("prn-theo").unwrap()));
}

/// A host's page of who is in a conversation that does not go on from where
/// it was asked is no answer: a window that pages on would ask for ever, or
/// list someone twice.
#[test]
fn a_page_of_members_that_does_not_go_on_is_no_answer() {
    use dure_team::host::{ChannelMember, ChannelMembersPage};
    use dure_team::id::RoleName;
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let id = |id: &str| PrincipalId::new(id).unwrap();
    let member = |principal: &str| ChannelMember {
        principal: id(principal),
        roles: vec![RoleName::new("conversation.member").unwrap()],
    };
    let page = |members: &[&str], next: Option<&str>| ChannelMembersPage {
        members: members.iter().map(|principal| member(principal)).collect(),
        next: next.map(id),
    };
    let mina = Some(id("prn-mina"));
    for (after, served) in [
        // Its next is where it was asked from.
        (mina.clone(), page(&[], Some("prn-mina"))),
        // Out of order.
        (None, page(&["prn-theo", "prn-mina"], None)),
        // Twice.
        (None, page(&["prn-mina", "prn-mina"], None)),
        // At or before where it was asked from.
        (mina.clone(), page(&["prn-mina"], None)),
        (Some(id("prn-theo")), page(&["prn-mina"], None)),
        // Its next before its last member.
        (None, page(&["prn-mina", "prn-theo"], Some("prn-mina"))),
    ] {
        host.then(opens(3, answered(Answer::ChannelMembers(served.clone()))));
        let read = client.channel_members(kept, &general.id, after.clone(), 50);
        assert_eq!(
            read.map(|read| read.document).unwrap_err().error,
            ClientError::Frame,
            "{after:?} {served:?}"
        );
    }
    // A page that goes on, with or without members, is one.
    for (after, served) in [
        (mina.clone(), page(&["prn-theo"], Some("prn-zoe"))),
        (mina.clone(), page(&[], Some("prn-theo"))),
        (None, page(&["prn-mina", "prn-theo"], Some("prn-theo"))),
        (None, page(&[], None)),
    ] {
        host.then(opens(3, answered(Answer::ChannelMembers(served.clone()))));
        let read = client
            .channel_members(kept, &general.id, after, 50)
            .unwrap();
        assert_eq!(read.document, served);
    }
}

/// An owner's take-down told by the watch: the host's deleted, empty and
/// unsigned message is shown as removed, a deletion the window replaces its
/// copy with.
#[test]
fn a_take_down_told_by_the_watch_is_shown_as_removed() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let mut taken = signed(
        &organization,
        &general,
        organization.head(),
        6,
        "spam",
        None,
    );
    taken.empty(1_700_000_000_000, None);
    // It claims no signature: the log is read on first.
    host.then(opens(3, page(&[])));
    let shown = client
        .check_events(kept, vec![Event::Deleted(taken)], &WatchStop::default())
        .unwrap();
    assert_eq!(shown.dropped, 0);
    assert!(matches!(
        shown.events.as_slice(),
        [ShownEvent::Message {
            change: Change::Deleted,
            shown: Shown::Removed { message },
            ..
        }] if message.seq == 6 && message.body.is_empty()
    ));
}
