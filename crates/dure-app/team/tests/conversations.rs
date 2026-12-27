//! The host role: conversations, threads and messages.

mod support;

use dure_team::conversation::{ConversationKind, Range, Visibility};
use dure_team::host::{Answer, Command, Query, Refusal, Reply};
use dure_team::id::{ClientId, KeystoreClass, RelationId, ResourceId, ResourceKind, RoleName};
use dure_team::policy::{
    Condition, DenyReason, MAX_LIST_PASSED, PolicyFacts, RelationRow, SetRef, Subject,
};
use dure_team::principal::Standing;
use dure_team::resource::{ResourceRef, Scope};
use support::world::{
    HARBOR, NOW, World, conversation, member_row, org, principal, put_on_device, take_down,
};

fn messages(world: &World, person: &str, query: Query) -> (Vec<u64>, bool) {
    match world.ask(person, query) {
        Ok(Answer::Messages(page)) => (
            page.messages.iter().map(|message| message.seq).collect(),
            page.more,
        ),
        other => panic!("a page of messages: {other:?}"),
    }
}

fn timeline(id: &str, range: Range, limit: usize) -> Query {
    Query::Timeline {
        conversation: conversation(id),
        range,
        limit,
    }
}

/// A conversation's messages, replies among them.
fn every(id: &str, range: Range, limit: usize) -> Query {
    Query::Messages {
        conversation: conversation(id),
        range,
        limit,
    }
}

fn readable(world: &World, person: &str) -> Vec<String> {
    match world.ask(
        person,
        Query::Conversations {
            after: None,
            limit: 50,
        },
    ) {
        Ok(Answer::Conversations { items, .. }) => items
            .iter()
            .map(|listed| listed.conversation.id.to_string())
            .collect(),
        other => panic!("a list of conversations: {other:?}"),
    }
}

#[test]
fn an_open_channel_is_read_by_the_organization_and_a_private_one_by_its_members() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.channel("prn-mina", "plans", Visibility::Private);

    assert_eq!(readable(&world, "prn-mina"), ["general", "plans"]);
    // A member and a viewer of the organization read the open channel
    // without joining, and see nothing of the private one.
    assert_eq!(readable(&world, "prn-theo"), ["general"]);
    assert_eq!(readable(&world, "prn-vera"), ["general"]);
    assert_eq!(
        world.ask("prn-theo", timeline("plans", Range::Latest, 10)),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    // A thread is read where its conversation is.
    let thread = Query::Thread {
        conversation: conversation("plans"),
        root: 1,
        range: Range::Latest,
        limit: 10,
    };
    assert_eq!(
        world.ask("prn-theo", thread),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    // So are its messages with their replies.
    assert_eq!(
        world.ask("prn-theo", every("plans", Range::Latest, 10)),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );

    // Reading is not posting: a member joins first, and a viewer cannot.
    let unjoined = world.message("general", None, "hello", &[]);
    assert_eq!(
        world.run("prn-theo", unjoined),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    world.join("prn-theo", "general");
    // Joining again writes nothing.
    let written = world.host.written();
    world.join("prn-theo", "general");
    assert_eq!(world.host.written(), written);
    world.post("prn-theo", "general", None, "hello", &[]);
    assert_eq!(
        world.run(
            "prn-vera",
            Command::Join {
                conversation: conversation("general")
            }
        ),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    assert_eq!(
        world.run(
            "prn-theo",
            Command::Join {
                conversation: conversation("plans")
            }
        ),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
}

#[test]
fn a_channel_needs_a_free_name_and_someone_who_may_create_it() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    let create = |name: &str, client: &str| Command::CreateChannel {
        name: name.to_string(),
        visibility: Visibility::Private,
        client_id: ClientId::new(client).expect("valid"),
    };

    assert_eq!(
        world.run("prn-theo", create("general", "c-a")),
        Err(Refusal::NameTaken)
    );
    assert_eq!(
        world.run("prn-theo", create("  ", "c-b")),
        Err(Refusal::InvalidName("empty".into()))
    );
    assert_eq!(
        world.run("prn-theo", create("two\nlines", "c-c")),
        Err(Refusal::InvalidName("not_one_line".into()))
    );
    assert_eq!(
        world.run("prn-vera", create("viewers", "c-d")),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    // A visibility this build does not know is not made into one it does.
    let written = world.host.written();
    let newer = Command::CreateChannel {
        name: "elsewhere".to_string(),
        visibility: Visibility::Unknown,
        client_id: ClientId::new("c-f").expect("valid"),
    };
    assert_eq!(world.run("prn-theo", newer), Err(Refusal::Unsupported));
    assert_eq!(world.host.written(), written);
    // The host gives a channel its id: nobody chooses one, so nobody
    // guesses one either.
    let Ok(Reply::Conversation { id }) = world.run("prn-theo", create("mine", "c-e")) else {
        panic!("a channel is made");
    };
    assert_ne!(id, conversation("mine"));
    assert_eq!(readable(&world, "prn-theo"), [id.as_str(), "general"]);
}

/// A channel's name shows everything it holds, as a person's does: nothing
/// that is never drawn, turns the reading direction or draws a blank.
#[test]
fn a_channel_is_named_with_what_shows() {
    let mut world = World::harbor();
    let create = |name: &str, client: &str| Command::CreateChannel {
        name: name.to_string(),
        visibility: Visibility::Open,
        client_id: ClientId::new(client).expect("valid"),
    };
    let written = world.host.written();
    for (unseen, client) in [
        ("gen\u{200b}eral", "c-zero-width"),
        ("gen\u{202e}eral", "c-bidi"),
        ("gen\u{2066}eral", "c-isolate"),
        ("\u{3164}", "c-filler"),
        ("\u{3164} \u{3164}", "c-fillers"),
        ("\u{2800}", "c-braille"),
        ("\u{200d}", "c-joiner"),
        ("\u{200c}\u{fe0f}", "c-joiners"),
        ("general\u{e0061}", "c-tag"),
    ] {
        assert_eq!(
            world.run("prn-theo", create(unseen, client)),
            Err(Refusal::InvalidName("invisible_character".into())),
            "{unseen:?}"
        );
    }
    assert_eq!(world.host.written(), written);
    // What some scripts and some emoji are written with is drawn with them.
    for (shown, client) in [
        ("\u{0645}\u{06cc}\u{200c}\u{0646}\u{0627}", "c-script"),
        ("ship \u{1f469}\u{200d}\u{1f4bb}", "c-emoji"),
        ("\u{d68c}\u{c758}", "c-hangul"),
    ] {
        assert!(
            matches!(
                world.run("prn-theo", create(shown, client)),
                Ok(Reply::Conversation { .. })
            ),
            "{shown:?}"
        );
    }
}

#[test]
fn asking_for_a_channel_twice_makes_it_once() {
    let mut world = World::harbor();
    let create = |name: &str, visibility: Visibility, client: &str| Command::CreateChannel {
        name: name.to_string(),
        visibility,
        client_id: ClientId::new(client).expect("valid"),
    };
    let Ok(Reply::Conversation { id }) =
        world.run("prn-theo", create("plans", Visibility::Private, "c-1"))
    else {
        panic!("a channel is made");
    };
    // The same request again names the channel it made, and writes
    // nothing. It is not told the name is taken: it took it.
    let written = world.host.written();
    assert_eq!(
        world.run("prn-theo", create("plans", Visibility::Private, "c-1")),
        Ok(Reply::Conversation { id: id.clone() })
    );
    assert_eq!(world.host.written(), written);
    // Under the same name for the request, anything else is a mistake.
    for other in [
        create("other", Visibility::Private, "c-1"),
        create("plans", Visibility::Open, "c-1"),
    ] {
        assert_eq!(
            world.run("prn-theo", other.clone()),
            Err(Refusal::ClientIdReused),
            "{other:?}"
        );
    }
    // A new request of Theo's finds the name taken.
    assert_eq!(
        world.run("prn-theo", create("plans", Visibility::Private, "c-2")),
        Err(Refusal::NameTaken)
    );
    assert_eq!(world.host.written(), written);
    // A client's name for its request is its own: Mina's of the same name is
    // another request. She sees no channel of that name, so it makes her one
    // (D0 11).
    let hers = world.run("prn-mina", create("plans", Visibility::Private, "c-1"));
    assert!(matches!(hers, Ok(Reply::Conversation { id: hers }) if hers != id));
    // Someone who may not create one learns nothing of what was made.
    assert_eq!(
        world.run("prn-vera", create("plans", Visibility::Private, "c-1")),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
}

#[test]
fn leaving_a_channel_ends_what_membership_gave() {
    let mut world = World::harbor();
    world.channel("prn-mina", "plans", Visibility::Private);
    let leave = Command::Leave {
        conversation: conversation("plans"),
    };

    assert_eq!(
        world.run("prn-theo", leave.clone()),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    assert_eq!(world.run("prn-mina", leave), Ok(Reply::Done));
    assert_eq!(readable(&world, "prn-mina"), Vec::<String>::new());
    // Nobody holds a row of their own there any more. Mina moderated as
    // the organization's owner without one: what is left is the channel's
    // own row that says owners who are members moderate, and it counts for
    // nobody who is not a member.
    let left: Vec<&RelationRow> = world
        .host
        .rows()
        .iter()
        .filter(|row| row.object.id == conversation("plans"))
        .collect();
    assert_eq!(left.len(), 1);
    assert!(matches!(left[0].subject, Subject::Set(_)));
    assert_eq!(left[0].role.as_str(), "conversation.moderator");
}

#[test]
fn a_direct_conversation_opens_once_between_two_who_share_a_conversation() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.channel("prn-mina", "plans", Visibility::Private);
    let open = |world: &mut World, person: &str, id: &str, with: &str, via: &str| {
        world.open_dm(person, id, &principal(with), via)
    };

    // Theo cannot read the private channel, so it is no shared place.
    assert_eq!(
        open(&mut world, "prn-theo", "dm-1", "prn-mina", "plans"),
        Err(Refusal::NotShared)
    );
    assert_eq!(
        open(&mut world, "prn-theo", "dm-1", "prn-zoe", "general"),
        Ok(Reply::Conversation {
            id: conversation("dm-1")
        })
    );
    // Opening it again, from either side and under another id, names the
    // one that exists.
    assert_eq!(
        open(&mut world, "prn-zoe", "dm-2", "prn-theo", "general"),
        Ok(Reply::Conversation {
            id: conversation("dm-1")
        })
    );
    assert_eq!(
        open(&mut world, "prn-theo", "dm-3", "prn-theo", "general"),
        Err(Refusal::NotAddressable)
    );
    // A viewer opens none.
    assert_eq!(
        open(&mut world, "prn-vera", "dm-4", "prn-theo", "general"),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );

    // Its two members read and write it. The organization's owner does
    // neither, and it is neither joined nor left.
    world.post("prn-zoe", "dm-1", None, "hi", &[]);
    assert_eq!(readable(&world, "prn-theo"), ["dm-1", "general"]);
    assert_eq!(readable(&world, "prn-mina"), ["general", "plans"]);
    assert_eq!(
        world.ask("prn-mina", timeline("dm-1", Range::Latest, 10)),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    // A direct conversation is neither joined nor left. Nobody is given
    // leave to join one, and its parties are told what it is. Mina, who is
    // no party, is told nothing of it: not that it is there.
    let join = Command::Join {
        conversation: conversation("dm-1"),
    };
    let leave = Command::Leave {
        conversation: conversation("dm-1"),
    };
    let denied = Err(Refusal::Denied(DenyReason::NoGrant));
    assert_eq!(world.run("prn-theo", join.clone()), denied);
    assert_eq!(
        world.run("prn-theo", leave.clone()),
        Err(Refusal::NotAChannel)
    );
    for (command, nowhere) in [
        (
            join,
            Command::Join {
                conversation: conversation("nowhere"),
            },
        ),
        (
            leave,
            Command::Leave {
                conversation: conversation("nowhere"),
            },
        ),
    ] {
        assert_eq!(world.run("prn-mina", command), denied);
        assert_eq!(world.run("prn-mina", nowhere), denied);
    }
    match world.ask(
        "prn-theo",
        Query::Conversations {
            after: None,
            limit: 1,
        },
    ) {
        Ok(Answer::Conversations { items, next, .. }) => {
            assert_eq!(items[0].conversation.kind, ConversationKind::Dm);
            assert_eq!(next, Some(conversation("dm-1")));
        }
        other => panic!("a first page: {other:?}"),
    }
}

#[test]
fn a_direct_conversation_is_found_by_its_two_parties_and_no_other_way() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.join("prn-theo", "general");
    let open = |world: &mut World, person: &str, id: &str, with: &str| {
        world.open_dm(person, id, &principal(with), "general")
    };
    let opened = |id: &str| {
        Ok(Reply::Conversation {
            id: conversation(id),
        })
    };
    assert_eq!(
        open(&mut world, "prn-theo", "dm-theo-zoe", "prn-zoe"),
        opened("dm-theo-zoe")
    );
    // A record no command writes: Mina holds a row in their conversation.
    let stray = support::world::member_row("r-stray", "prn-mina", "dm-theo-zoe");
    world.host.policy_facts().add_row(stray);

    // It is not her conversation with either of them: each of hers is new.
    assert_eq!(
        open(&mut world, "prn-mina", "dm-mina-theo", "prn-theo"),
        opened("dm-mina-theo")
    );
    assert_eq!(
        open(&mut world, "prn-mina", "dm-mina-zoe", "prn-zoe"),
        opened("dm-mina-zoe")
    );
    // And theirs is still the one they have, from either side.
    assert_eq!(
        open(&mut world, "prn-zoe", "dm-again", "prn-theo"),
        opened("dm-theo-zoe")
    );
    match world.ask(
        "prn-theo",
        Query::Conversations {
            after: None,
            limit: 50,
        },
    ) {
        Ok(Answer::Conversations { items, .. }) => {
            let theirs = items
                .iter()
                .find(|found| found.conversation.id == conversation("dm-theo-zoe"));
            let parties = theirs
                .and_then(|found| found.conversation.parties.clone())
                .expect("two parties");
            assert_eq!(parties, [principal("prn-theo"), principal("prn-zoe")]);
        }
        other => panic!("Theo's conversations: {other:?}"),
    }
}

#[test]
fn a_direct_conversation_with_an_agent_is_never_one_between_two_people() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.join("prn-theo", "general");
    let lead = world.register("prn-mina", "lead", None);
    world.seat("prn-mina", "general", &lead).expect("seated");
    let open = |world: &mut World, person: &str, id: &str, with: &dure_team::id::PrincipalId| {
        world.open_dm(person, id, with, "general")
    };
    let opened = |id: &str| {
        Ok(Reply::Conversation {
            id: conversation(id),
        })
    };
    assert_eq!(
        open(&mut world, "prn-mina", "dm-people", &principal("prn-theo")),
        opened("dm-people")
    );
    // A record no command writes: her lead holds a seat in it.
    let stray = support::world::row_on("r-stray", &lead, "agent.seat", "dm-people");
    world.host.policy_facts().add_row(stray);

    // Her conversation with her lead is its own, and the lead is a party
    // of that one only.
    assert_eq!(
        open(&mut world, "prn-mina", "dm-lead", &lead),
        opened("dm-lead")
    );
    let parties = |world: &World, id: &str| {
        use dure_team::host::HostFacts;
        world
            .host
            .conversation(&conversation(id))
            .and_then(|found| found.parties)
    };
    let pair = dure_team::conversation::dm_parties;
    assert_eq!(
        parties(&world, "dm-lead"),
        Some(pair(&principal("prn-mina"), &lead))
    );
    assert_eq!(
        parties(&world, "dm-people"),
        Some(pair(&principal("prn-mina"), &principal("prn-theo")))
    );
    // And opening either again finds the same one.
    assert_eq!(
        open(&mut world, "prn-mina", "dm-again", &lead),
        opened("dm-lead")
    );
    assert_eq!(
        open(&mut world, "prn-theo", "dm-again", &principal("prn-mina")),
        opened("dm-people")
    );
}

#[test]
fn nobody_is_seated_in_a_direct_conversation() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.join("prn-theo", "general");
    let lead = world.register("prn-mina", "lead", None);
    let reviewer = world.register("prn-mina", "reviewer", None);
    let bot = world.register("prn-theo", "bot", None);
    world.seat("prn-mina", "general", &lead).expect("seated");
    let open = |world: &mut World, person: &str, id: &str, with: &dure_team::id::PrincipalId| {
        world.open_dm(person, id, with, "general")
    };
    open(&mut world, "prn-theo", "dm-people", &principal("prn-zoe")).expect("opened");
    open(&mut world, "prn-mina", "dm-lead", &lead).expect("opened");

    // Between two people: neither brings an agent in.
    assert_eq!(
        world.seat("prn-theo", "dm-people", &bot),
        Err(Refusal::NotAChannel)
    );
    // Between an owner and her agent: no second agent joins.
    assert_eq!(
        world.seat("prn-mina", "dm-lead", &reviewer),
        Err(Refusal::NotAChannel)
    );
    // Nor is its agent taken out of it: it keeps its two parties.
    let unseat = |id: &str| Command::UnseatAgent {
        conversation: conversation(id),
        agent: lead.clone(),
    };
    assert_eq!(
        world.run("prn-mina", unseat("dm-lead")),
        Err(Refusal::NotAChannel)
    );
    // Where an agent has no seat there is nothing to take, and its owner
    // is told nothing of the place: a direct conversation of other people
    // and one that does not exist are answered alike.
    let written = world.host.written();
    for id in ["dm-people", "nowhere"] {
        assert_eq!(world.run("prn-mina", unseat(id)), Ok(Reply::Done), "{id}");
    }
    assert_eq!(world.host.written(), written);
}

#[test]
fn messages_keep_their_order_and_a_reply_belongs_to_its_top_level_message() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.join("prn-theo", "general");

    let first = world.post("prn-mina", "general", None, "one", &[]);
    let second = world.post("prn-theo", "general", None, "two", &[]);
    let reply = world.post("prn-mina", "general", Some(first), "reply to one", &[]);
    // A reply to a reply joins the same thread.
    let nested = world.post(
        "prn-theo",
        "general",
        Some(reply),
        "reply to the reply",
        &[],
    );
    let third = world.post("prn-mina", "general", None, "three", &[]);
    assert_eq!([first, second, reply, nested, third], [1, 2, 3, 4, 5]);

    // The timeline holds top-level messages; a thread holds its replies.
    assert_eq!(
        messages(&world, "prn-vera", timeline("general", Range::Latest, 10)),
        (vec![1, 2, 5], false)
    );
    let thread = Query::Thread {
        conversation: conversation("general"),
        root: first,
        range: Range::Latest,
        limit: 10,
    };
    assert_eq!(messages(&world, "prn-vera", thread), (vec![3, 4], false));
    match world.ask("prn-vera", timeline("general", Range::Before(2), 10)) {
        Ok(Answer::Messages(page)) => assert_eq!(page.messages[0].replies, 2),
        other => panic!("the first message: {other:?}"),
    }
    let missing = world.message("general", Some(99), "to nothing", &[]);
    assert_eq!(world.run("prn-mina", missing), Err(Refusal::UnknownMessage));
}

/// A conversation's messages with their replies are read where its timeline
/// is, by the same leave: a member reads both, replies and all, and someone
/// who left the private channel or was never in it is refused both alike.
#[test]
fn whoever_may_not_read_a_timeline_reads_none_of_its_replies_either() {
    let mut world = World::harbor();
    world.channel("prn-mina", "plans", Visibility::Private);
    let add = Command::AddMember {
        conversation: conversation("plans"),
        person: principal("prn-theo"),
    };
    world.run("prn-mina", add).expect("added");
    let root = world.post("prn-mina", "plans", None, "the plan", &[]);
    let theo = principal("prn-theo");
    world.post("prn-mina", "plans", Some(root), "@theo a reply", &[&theo]);
    world.post("prn-theo", "plans", Some(root), "another reply", &[]);
    let thread = Query::Thread {
        conversation: conversation("plans"),
        root,
        range: Range::Latest,
        limit: 10,
    };
    let reads = [
        timeline("plans", Range::Latest, 10),
        thread,
        every("plans", Range::Latest, 10),
        every("plans", Range::After(root), 10),
    ];
    let answered = |world: &World, person: &str| -> Vec<Result<Vec<u64>, Refusal>> {
        reads
            .iter()
            .map(|query| match world.ask(person, query.clone()) {
                Ok(Answer::Messages(page)) => {
                    Ok(page.messages.iter().map(|message| message.seq).collect())
                }
                Ok(other) => panic!("a page of messages: {other:?}"),
                Err(refusal) => Err(refusal),
            })
            .collect()
    };
    assert_eq!(
        answered(&world, "prn-theo"),
        [
            Ok(vec![1]),
            Ok(vec![2, 3]),
            Ok(vec![1, 2, 3]),
            Ok(vec![2, 3])
        ]
    );
    let leave = Command::Leave {
        conversation: conversation("plans"),
    };
    assert_eq!(world.run("prn-theo", leave), Ok(Reply::Done));
    let denied = Err(Refusal::Denied(DenyReason::NoGrant));
    for gone in ["prn-theo", "prn-vera"] {
        assert_eq!(answered(&world, gone), vec![denied.clone(); 4], "{gone}");
    }
}

/// What came after a number is read in one page wherever it came, in a
/// thread too: the newest, or those before or after a number, as a
/// timeline is read.
#[test]
fn a_conversations_messages_are_read_with_their_replies_in_order() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.join("prn-theo", "general");
    let first = world.post("prn-mina", "general", None, "one", &[]);
    world.post("prn-theo", "general", None, "two", &[]);
    world.post("prn-mina", "general", Some(first), "reply to one", &[]);
    world.post("prn-mina", "general", None, "three", &[]);
    world.post("prn-theo", "general", Some(first), "another reply", &[]);

    let read = |range, limit| messages(&world, "prn-vera", every("general", range, limit));
    assert_eq!(read(Range::Latest, 10), (vec![1, 2, 3, 4, 5], false));
    assert_eq!(read(Range::Latest, 2), (vec![4, 5], true));
    assert_eq!(read(Range::After(2), 10), (vec![3, 4, 5], false));
    assert_eq!(read(Range::After(2), 1), (vec![3], true));
    assert_eq!(read(Range::Before(4), 10), (vec![1, 2, 3], false));
    assert_eq!(
        world.ask("prn-vera", every("general", Range::Unknown, 10)),
        Err(Refusal::Unsupported)
    );
}

#[test]
fn a_conversation_is_read_a_page_at_a_time_in_either_direction() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    for number in 1..=7 {
        world.post(
            "prn-mina",
            "general",
            None,
            &format!("message {number}"),
            &[],
        );
    }

    assert_eq!(
        messages(&world, "prn-mina", timeline("general", Range::Latest, 3)),
        (vec![5, 6, 7], true)
    );
    assert_eq!(
        messages(&world, "prn-mina", timeline("general", Range::Before(5), 3)),
        (vec![2, 3, 4], true)
    );
    assert_eq!(
        messages(&world, "prn-mina", timeline("general", Range::Before(2), 3)),
        (vec![1], false)
    );
    assert_eq!(
        messages(&world, "prn-mina", timeline("general", Range::After(4), 2)),
        (vec![5, 6], true)
    );
    assert_eq!(
        messages(&world, "prn-mina", timeline("general", Range::After(6), 2)),
        (vec![7], false)
    );
    assert_eq!(
        messages(&world, "prn-mina", timeline("general", Range::After(7), 2)),
        (vec![], false)
    );
    // A page is never larger than the most a page may hold.
    let (all, more) = messages(
        &world,
        "prn-mina",
        timeline("general", Range::Latest, usize::MAX),
    );
    assert_eq!((all.len(), more), (7, false));
}

#[test]
fn sending_a_message_twice_posts_it_once() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.channel("prn-mina", "plans", Visibility::Private);
    let post = |id: &str, client: &str| Command::Post {
        conversation: conversation(id),
        thread: None,
        body: "once".to_string(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: ClientId::new(client).expect("valid"),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };

    assert_eq!(
        world.run("prn-mina", post("general", "c-a")),
        Ok(Reply::Posted {
            seq: 1,
            not_delivered: Vec::new(),
        })
    );
    assert_eq!(
        world.run("prn-mina", post("general", "c-a")),
        Ok(Reply::Posted {
            seq: 1,
            not_delivered: Vec::new(),
        })
    );
    assert_eq!(
        world.run("prn-mina", post("plans", "c-a")),
        Err(Refusal::ClientIdReused)
    );
    assert_eq!(
        world.run("prn-mina", post("general", "c-b")),
        Ok(Reply::Posted {
            seq: 2,
            not_delivered: Vec::new(),
        })
    );
    // A client id is its author's: someone else's use of the same one is
    // another message.
    world.join("prn-theo", "general");
    assert_eq!(
        world.run("prn-theo", post("general", "c-a")),
        Ok(Reply::Posted {
            seq: 3,
            not_delivered: Vec::new(),
        })
    );
}

#[test]
fn a_message_body_is_text_of_a_bounded_size() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    for (body, reason) in [
        (" \n ".to_string(), "empty"),
        ("x".repeat(16 * 1024 + 1), "too_long"),
        ("bell\u{7}".to_string(), "control_character"),
    ] {
        let command = world.message("general", None, &body, &[]);
        assert_eq!(
            world.run("prn-mina", command),
            Err(Refusal::InvalidBody(reason.into()))
        );
    }
    world.post("prn-mina", "general", None, "two\nlines\tand a tab", &[]);
}

#[test]
fn only_its_author_edits_a_message_and_only_its_author_or_a_moderator_removes_it() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.join("prn-theo", "general");
    world.join("prn-zoe", "general");
    let seq = world.post("prn-theo", "general", None, "draft", &[]);
    let general = conversation("general");
    let edit = |body: &str| Command::Edit {
        conversation: general.clone(),
        seq,
        body: body.to_string(),
        signed: None,
    };
    let delete = Command::Delete {
        conversation: general.clone(),
        seq,
        signed: None,
    };
    let moderate = take_down(&world.host, &general, seq);

    assert_eq!(
        world.run("prn-zoe", edit("mine now")),
        Err(Refusal::Denied(DenyReason::NotAuthor))
    );
    assert_eq!(
        world.run("prn-zoe", delete.clone()),
        Err(Refusal::Denied(DenyReason::NotAuthor))
    );
    assert_eq!(
        world.run("prn-zoe", moderate.clone()),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    assert_eq!(world.run("prn-theo", edit("final")), Ok(Reply::Done));
    match world.ask("prn-zoe", timeline("general", Range::Latest, 1)) {
        Ok(Answer::Messages(page)) => {
            assert_eq!(page.messages[0].body, "final");
            assert_eq!(page.messages[0].edited_at_ms, Some(support::world::NOW));
        }
        other => panic!("the edited message: {other:?}"),
    }

    // Mina is a member and the organization's owner: she moderates here.
    assert_eq!(world.run("prn-mina", moderate), Ok(Reply::Done));
    // Its author is told it is gone. So is anyone who reads here.
    for person in ["prn-theo", "prn-zoe"] {
        assert_eq!(
            world.run(person, edit("again")),
            Err(Refusal::UnknownMessage),
            "{person}"
        );
    }
    // A removed message keeps its place and loses its text.
    match world.ask("prn-zoe", timeline("general", Range::Latest, 1)) {
        Ok(Answer::Messages(page)) => {
            assert_eq!(
                (page.messages[0].seq, page.messages[0].body.as_str()),
                (seq, "")
            );
            assert!(page.messages[0].deleted_at_ms.is_some());
        }
        other => panic!("the removed message: {other:?}"),
    }
    assert_eq!(
        world.run("prn-theo", edit("again")),
        Err(Refusal::UnknownMessage)
    );
    assert_eq!(world.run("prn-theo", delete), Err(Refusal::UnknownMessage));
    // The next message still takes the next number.
    assert_eq!(
        world.post("prn-theo", "general", None, "after", &[]),
        seq + 1
    );
}

#[test]
fn the_organization_s_owner_moderates_only_where_she_is_a_member() {
    let mut world = World::harbor();
    world.channel("prn-theo", "theos", Visibility::Open);
    let seq = world.post("prn-theo", "theos", None, "mine", &[]);
    let moderate = take_down(&world.host, &conversation("theos"), seq);

    assert_eq!(
        world.run("prn-mina", moderate.clone()),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    world.join("prn-mina", "theos");
    assert_eq!(world.run("prn-mina", moderate), Ok(Reply::Done));
    // Theo created the channel and is no moderator of it: the organization
    // gives him no such standing.
    let other = world.post("prn-mina", "theos", None, "hers", &[]);
    assert_eq!(
        world.run(
            "prn-theo",
            take_down(&world.host, &conversation("theos"), other)
        ),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
}

#[test]
fn who_moderates_is_read_from_the_organization_when_it_is_asked() {
    let mut world = World::harbor();
    world.channel("prn-theo", "theos", Visibility::Open);
    world.join("prn-zoe", "theos");
    world.join("prn-mina", "theos");
    for body in ["one", "two", "three"] {
        world.post("prn-zoe", "theos", None, body, &[]);
    }
    let moderate = |world: &World, seq: u64| take_down(&world.host, &conversation("theos"), seq);
    let denied = Err(Refusal::Denied(DenyReason::NoGrant));
    let on_harbor = |role: &str, person: &str| RelationRow {
        id: RelationId::new(format!("r-{person}-{role}")).expect("valid"),
        subject: Subject::Principal {
            id: principal(person),
        },
        role: RoleName::new(role).expect("valid"),
        object: ResourceRef::new(
            Scope::Organization(org(HARBOR)),
            ResourceKind::new("organization").expect("valid"),
            ResourceId::of_organization(&org(HARBOR)),
        ),
        condition: Condition::default(),
    };

    // Theo is a member of his own channel and owns nothing: no moderator.
    assert_eq!(world.run("prn-theo", moderate(&world, 1)), denied);
    // He is made an owner of Harbor. Nothing is written on the channel,
    // and he moderates where he is a member.
    let rows = world.host.rows().len();
    world
        .host
        .policy_facts()
        .add_row(on_harbor("organization.owner", "prn-theo"));
    assert_eq!(world.run("prn-theo", moderate(&world, 1)), Ok(Reply::Done));
    assert_eq!(world.host.rows().len(), rows + 1);
    // Mina joined after the channel was made, and moderates there too. She
    // stops when she stops owning Harbor, and nothing of the channel's
    // changes for that either.
    assert_eq!(world.run("prn-mina", moderate(&world, 2)), Ok(Reply::Done));
    let hers = RelationId::new("r-prn-mina-organization.owner").expect("valid");
    world.host.policy_facts().remove_row(&hers);
    assert_eq!(world.run("prn-mina", moderate(&world, 3)), denied);
    assert_eq!(world.run("prn-theo", moderate(&world, 3)), Ok(Reply::Done));
}

/// Someone's place in a direct conversation is theirs by what they are in the
/// organization, and not by what their device can confirm.
#[test]
fn a_member_written_to_is_one_there_whatever_keeps_their_keys() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.join("prn-theo", "general");
    put_on_device(&mut world.host, "prn-zoe", KeystoreClass::OS_UNBOUND);
    world
        .open_dm("prn-theo", "dm-theo-zoe", &principal("prn-zoe"), "general")
        .expect("opened");
    world.post("prn-zoe", "dm-theo-zoe", None, "hello", &[]);
}

#[test]
fn someone_who_only_views_the_organization_gains_nothing_by_being_written_to() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.join("prn-theo", "general");
    // Vera views Harbor and reads the open channel. Theo writes to her.
    assert_eq!(
        world.open_dm(
            "prn-theo",
            "dm-theo-vera",
            &principal("prn-vera"),
            "general"
        ),
        Ok(Reply::Conversation {
            id: conversation("dm-theo-vera")
        })
    );
    world.post("prn-theo", "dm-theo-vera", None, "a word?", &[]);
    // She reads it, and is alerted by it.
    assert_eq!(readable(&world, "prn-vera"), ["dm-theo-vera", "general"]);
    let read = world.ask("prn-vera", timeline("dm-theo-vera", Range::Latest, 10));
    assert!(matches!(read, Ok(Answer::Messages(_))), "{read:?}");
    assert_eq!(world.host.alerts().len(), 1);
    assert_eq!(world.host.alerts()[0].principal, principal("prn-vera"));
    // And does there nothing a member does: she neither answers, reacts
    // nor adds a file.
    let denied = Err(Refusal::Denied(DenyReason::NoGrant));
    let answer = world.message("dm-theo-vera", None, "yes?", &[]);
    assert_eq!(world.run("prn-vera", answer), denied);
    let react = Command::React {
        conversation: conversation("dm-theo-vera"),
        seq: 1,
        emoji: "👍".to_string(),
        on: true,
    };
    assert_eq!(world.run("prn-vera", react), denied);
    // A member written to is a member there, as before.
    world
        .open_dm("prn-theo", "dm-theo-zoe", &principal("prn-zoe"), "general")
        .expect("opened");
    world.post("prn-zoe", "dm-theo-zoe", None, "hello", &[]);

    // Vera is made a member of Harbor. Her place in what was opened while
    // she only viewed it is the organization's to give: opened again, by
    // either of them, it is hers as a member's.
    let member = RelationRow {
        id: RelationId::new("r-org-vera-member").expect("valid"),
        subject: Subject::Principal {
            id: principal("prn-vera"),
        },
        role: RoleName::new("organization.member").expect("valid"),
        object: ResourceRef::new(
            Scope::Organization(org(HARBOR)),
            ResourceKind::new("organization").expect("valid"),
            ResourceId::new(HARBOR).expect("valid"),
        ),
        condition: Condition::default(),
    };
    world.host.policy_facts().add_row(member);
    let answer = world.message("dm-theo-vera", None, "yes?", &[]);
    assert_eq!(world.run("prn-vera", answer.clone()), denied);
    let again = world.open_dm("prn-vera", "unused", &principal("prn-theo"), "general");
    assert_eq!(
        again,
        Ok(Reply::Conversation {
            id: conversation("dm-theo-vera")
        })
    );
    assert!(matches!(
        world.run("prn-vera", answer),
        Ok(Reply::Posted { .. })
    ));
    // Opening it once more writes nothing: she has the place she should.
    let written = world.host.written();
    world
        .open_dm("prn-theo", "unused", &principal("prn-vera"), "general")
        .expect("opened");
    assert_eq!(world.host.written(), written);
    // And when she no longer takes part, she reads only again.
    world
        .host
        .policy_facts()
        .remove_row(&RelationId::new("r-org-vera-member").expect("valid"));
    world
        .open_dm("prn-theo", "unused", &principal("prn-vera"), "general")
        .expect("opened");
    let more = world.message("dm-theo-vera", None, "and now?", &[]);
    assert_eq!(world.run("prn-vera", more), denied);
    let read = world.ask("prn-vera", timeline("dm-theo-vera", Range::Latest, 10));
    assert!(matches!(read, Ok(Answer::Messages(_))), "{read:?}");
}

#[test]
fn a_list_of_conversations_names_nothing_its_reader_may_not_list() {
    let mut world = World::harbor();
    // In the order of their ids: a private channel, an open one, a private
    // one, an open one.
    world.channel("prn-mina", "a-private", Visibility::Private);
    world.channel("prn-mina", "b-open", Visibility::Open);
    world.channel("prn-mina", "c-private", Visibility::Private);
    world.channel("prn-mina", "d-open", Visibility::Open);
    world.join("prn-zoe", "b-open");
    // Zoe was in one of the private ones for a while: that row has run
    // out, and is still stored.
    let lapsed = RelationRow {
        condition: Condition {
            expires_at_ms: Some(support::world::NOW - 1),
            ..Condition::default()
        },
        ..support::world::member_row("r-c-zoe", "prn-zoe", "c-private")
    };
    world.host.policy_facts().add_row(lapsed);
    let bot = world.register("prn-theo", "bot", None);
    let _ = bot;

    // Read a page at a time, each page says where the next begins. That
    // is always a conversation its reader was just listed: never one that
    // was passed over, which would tell them it is there.
    let paged = |world: &World, caller: &dure_team::host::Caller| {
        let mut listed = Vec::new();
        let mut after = None;
        for _ in 0..10 {
            let query = Query::Conversations { after, limit: 1 };
            let Ok(Answer::Conversations { items, next, .. }) =
                world.host.ask(&world.policy, caller, &query)
            else {
                panic!("a page of conversations");
            };
            listed.extend(items.iter().map(|item| item.conversation.id.to_string()));
            if let Some(next) = &next {
                assert!(
                    listed.contains(&next.to_string()),
                    "the next page starts at {next}, which was not listed"
                );
            }
            after = next;
            if after.is_none() {
                return listed;
            }
        }
        panic!("a list that never ends");
    };
    assert_eq!(
        paged(&world, &support::world::caller("prn-zoe")),
        ["b-open", "d-open"]
    );
    assert_eq!(
        paged(&world, &support::world::caller("prn-mina")),
        ["a-private", "b-open", "c-private", "d-open"]
    );
    // Someone who is nobody in Harbor, and an agent seated nowhere, are
    // listed nothing and told of nothing.
    assert!(paged(&world, &support::world::caller("prn-ines")).is_empty());
    let as_bot = dure_team::host::Caller {
        acting: Some(dure_team::host::Acting {
            agent: world.theo_principal("bot"),
            for_delivery: None,
        }),
        ..support::world::caller_at("prn-theo", "home-theo")
    };
    assert!(paged(&world, &as_bot).is_empty());
}

/// Someone with `count` channels behind them, before the open one `z-last`:
/// places of theirs there that ran out.
fn behind(count: usize) -> World {
    let mut world = World::harbor();
    world.channel("prn-mina", "z-last", Visibility::Open);
    world.post("prn-mina", "z-last", None, "the plan", &[]);
    for nth in 0..count {
        let id = format!("c{nth:04}");
        let mut lapsed = member_row(&format!("r-{id}"), "prn-zoe", &id);
        lapsed.condition.expires_at_ms = Some(NOW);
        world.host.policy_facts().add_row(lapsed);
    }
    world
}

/// A list passes over only so many places its reader has no more. Where it
/// stopped is nothing they may be told, so it ends there. A search goes on:
/// what it looks at is its own.
#[test]
fn a_search_goes_on_where_a_list_has_to_end() {
    let search = Query::Search {
        text: "plan".to_string(),
        kinds: Vec::new(),
        conversation: None,
        before: None,
        limit: 10,
    };
    let found = |world: &World| match world.ask("prn-zoe", search.clone()) {
        Ok(Answer::Found(hits)) => (hits.hits.len(), hits.complete),
        other => panic!("found: {other:?}"),
    };
    for (count, listed, finds) in [
        (MAX_LIST_PASSED - 1, true, (1, true)),
        (MAX_LIST_PASSED, false, (1, true)),
        // As far as one search looks, and it says that this was not all.
        (4 * MAX_LIST_PASSED, false, (0, false)),
    ] {
        let world = behind(count);
        let lists = readable(&world, "prn-zoe");
        assert_eq!(lists == ["z-last"], listed, "{count}: {lists:?}");
        assert!(listed || lists.is_empty());
        assert_eq!(found(&world), finds, "{count}");
    }
}

/// The owners of an organization may moderate in every channel they are in.
/// That alone lists none to them, so it uses up nothing of what a list passes
/// over.
#[test]
fn a_channel_is_not_looked_at_for_who_could_moderate_in_it() {
    let mut world = World::harbor();
    for nth in 0..MAX_LIST_PASSED {
        let id = conversation(&format!("c{nth:04}"));
        let mut set = member_row(&format!("r-{nth}"), "prn-mina", id.as_str());
        set.role = RoleName::new("conversation.moderator").expect("valid");
        set.subject = Subject::Set(SetRef {
            object: ResourceRef::new(
                Scope::Organization(org(HARBOR)),
                ResourceKind::new("organization").expect("valid"),
                ResourceId::new(HARBOR).expect("valid"),
            ),
            role: RoleName::new("organization.owner").expect("valid"),
        });
        world.host.policy_facts().add_row(set);
    }
    world.channel("prn-mina", "z-last", Visibility::Private);
    assert_eq!(readable(&world, "prn-mina"), ["z-last"]);
}

/// Opening a conversation again gives nobody a place they lost with their
/// place in the organization, and tells nobody that they came.
#[test]
fn opening_a_direct_conversation_again_brings_back_nobody_who_is_gone() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    for person in ["prn-theo", "prn-zoe"] {
        world.join(person, "general");
    }
    let open = Command::OpenDm {
        with: principal("prn-zoe"),
        via: Some(conversation("general")),
    };
    let Ok(Reply::Conversation { id }) = world.run("prn-theo", open.clone()) else {
        panic!("opened");
    };
    let zoe = principal("prn-zoe");
    let mut facts = world.host.principal(&zoe).expect("a person");
    facts.standing = Standing::Removed;
    world.host.policy_facts().add_principal(zoe.clone(), facts);
    let (written, rows) = (world.host.written(), world.host.rows().to_vec());
    assert_eq!(world.run("prn-theo", open), Ok(Reply::Conversation { id }));
    assert_eq!(world.host.written(), written);
    assert_eq!(world.host.rows(), rows);
}

#[test]
fn a_client_is_told_what_its_caller_may_do_on_a_resource() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    let granted = |world: &World, person: &str| {
        let resource = support::resource("org-harbor/conversation/general");
        match world.ask(person, Query::Granted { resource }) {
            Ok(Answer::Granted(actions)) => {
                actions.iter().map(ToString::to_string).collect::<Vec<_>>()
            }
            other => panic!("what is granted: {other:?}"),
        }
    };

    let viewer = granted(&world, "prn-vera");
    assert!(viewer.contains(&"conversation.read".to_string()));
    assert!(!viewer.contains(&"message.post".to_string()));
    assert!(!viewer.contains(&"conversation.join".to_string()));
    let member = granted(&world, "prn-theo");
    assert!(member.contains(&"conversation.join".to_string()));
    assert!(!member.contains(&"message.post".to_string()));
    assert!(granted(&world, "prn-mina").contains(&"message.post".to_string()));
}

#[test]
fn a_command_writes_no_row_that_could_not_exist() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    let lead = world.register("prn-mina", "lead", None);
    // A direct conversation with an agent seats it; with a person, makes
    // them a member. An agent is never made a member.
    assert_eq!(
        world.open_dm("prn-mina", "dm-lead", &lead, "general"),
        Err(Refusal::NotShared)
    );
    world.seat("prn-mina", "general", &lead).expect("seated");
    // Only its owner writes to an agent directly.
    world.join("prn-theo", "general");
    assert_eq!(
        world.open_dm("prn-theo", "dm-lead", &lead, "general"),
        Err(Refusal::Denied(DenyReason::Reserved))
    );
    assert_eq!(
        world.open_dm("prn-mina", "dm-lead", &lead, "general"),
        Ok(Reply::Conversation {
            id: conversation("dm-lead")
        })
    );
    for row in world.host.rows() {
        assert_eq!(
            dure_team::policy::check_row(&world.policy, &world.host, row),
            Ok(()),
            "{}",
            row.id
        );
    }
}

#[test]
fn whoever_may_not_read_a_conversation_learns_nothing_of_its_messages() {
    let mut world = World::harbor();
    world.channel("prn-mina", "plans", Visibility::Private);
    let kept = world.post("prn-mina", "plans", None, "the plan", &[]);
    let gone = world.post("prn-mina", "plans", None, "a slip", &[]);
    world
        .run(
            "prn-mina",
            Command::Delete {
                conversation: conversation("plans"),
                seq: gone,
                signed: None,
            },
        )
        .expect("deleted");
    let written = world.host.written();

    // Theo is not in the private channel. A message that is there, one
    // that was deleted, one that never was and a conversation that does
    // not exist are refused him alike, whatever he asks to do with them.
    let denied = Err(Refusal::Denied(DenyReason::NoGrant));
    for (id, seq) in [
        ("plans", kept),
        ("plans", gone),
        ("plans", 99),
        ("nowhere", 1),
    ] {
        let conversation = conversation(id);
        let commands = [
            Command::Edit {
                conversation: conversation.clone(),
                seq,
                body: "mine now".to_string(),
                signed: None,
            },
            Command::Delete {
                conversation: conversation.clone(),
                seq,
                signed: None,
            },
            take_down(&world.host, &conversation, seq),
            world.message(id, Some(seq), "a reply", &[]),
            world.message(id, None, "a message", &[]),
        ];
        for command in commands {
            assert_eq!(
                world.run("prn-theo", command.clone()),
                denied,
                "{command:?}"
            );
        }
    }
    assert_eq!(world.host.written(), written);
    // Mina, who reads there, is told which of them are not there.
    for seq in [gone, 99] {
        let edit = Command::Edit {
            conversation: conversation("plans"),
            seq,
            body: "again".to_string(),
            signed: None,
        };
        assert_eq!(world.run("prn-mina", edit), Err(Refusal::UnknownMessage));
    }
}

#[test]
fn seating_and_unseating_ask_before_they_look() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.channel("prn-mina", "plans", Visibility::Private);
    world.join("prn-theo", "general");
    world.join("prn-zoe", "general");
    world
        .open_dm("prn-mina", "dm-mina-zoe", &principal("prn-zoe"), "general")
        .expect("opened");
    let bot = world.register("prn-theo", "bot", None);
    let lead = world.register("prn-mina", "lead", None);
    let written = world.host.written();

    // Theo seats his bot where he has no leave to: a private channel he
    // is not in, a direct conversation of two other people, and a
    // conversation that does not exist. Each is refused him alike. Told
    // apart, they would say what is there and what kind of thing it is.
    let denied = Err(Refusal::Denied(DenyReason::NoGrant));
    for id in ["plans", "dm-mina-zoe", "nowhere"] {
        assert_eq!(world.seat("prn-theo", id, &bot), denied, "{id}");
    }
    // Taking an agent out asks whose agent it is before the seat is
    // looked for. Mina's lead has no seat anywhere, and Theo is told he
    // may not, not that there was nothing to do.
    for id in ["general", "plans", "dm-mina-zoe", "nowhere"] {
        let unseat = Command::UnseatAgent {
            conversation: conversation(id),
            agent: lead.clone(),
        };
        assert_eq!(
            world.run("prn-theo", unseat),
            Err(Refusal::Denied(DenyReason::Reserved)),
            "{id}"
        );
    }
    assert_eq!(world.host.written(), written);
}
