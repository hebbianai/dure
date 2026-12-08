//! The host role: conversations, threads and messages.

mod support;

use dure_team::conversation::{ConversationKind, Range, Visibility};
use dure_team::host::{Answer, Command, Query, Refusal, Reply};
use dure_team::id::ClientId;
use dure_team::policy::DenyReason;
use support::world::{World, conversation, principal};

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
fn a_channel_needs_a_free_id_a_free_name_and_someone_who_may_create_it() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    let create = |id: &str, name: &str| Command::CreateChannel {
        id: conversation(id),
        name: name.to_string(),
        visibility: Visibility::Private,
    };

    assert_eq!(
        world.run("prn-theo", create("general", "other")),
        Err(Refusal::IdTaken)
    );
    assert_eq!(
        world.run("prn-theo", create("other", "general")),
        Err(Refusal::NameTaken)
    );
    assert_eq!(
        world.run("prn-theo", create("blank", "  ")),
        Err(Refusal::InvalidName("empty"))
    );
    assert_eq!(
        world.run("prn-theo", create("lines", "two\nlines")),
        Err(Refusal::InvalidName("not_one_line"))
    );
    assert_eq!(
        world.run("prn-vera", create("viewers", "viewers")),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    assert_eq!(
        world.run("prn-theo", create("mine", "mine")),
        Ok(Reply::Conversation {
            id: conversation("mine")
        })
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
    // Mina was its moderator as the organization's owner: that row left
    // with her membership, since it counts only beside it.
    let seat = conversation("plans");
    assert!(world.host.rows().iter().all(|row| row.object.id != seat));
}

#[test]
fn a_direct_conversation_opens_once_between_two_who_share_a_conversation() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.channel("prn-mina", "plans", Visibility::Private);
    let open = |id: &str, with: &str, via: &str| Command::OpenDm {
        id: conversation(id),
        with: principal(with),
        via: conversation(via),
    };

    // Theo cannot read the private channel, so it is no shared place.
    assert_eq!(
        world.run("prn-theo", open("dm-1", "prn-mina", "plans")),
        Err(Refusal::NotShared)
    );
    assert_eq!(
        world.run("prn-theo", open("dm-1", "prn-zoe", "general")),
        Ok(Reply::Conversation {
            id: conversation("dm-1")
        })
    );
    // Opening it again, from either side and under another id, names the
    // one that exists.
    assert_eq!(
        world.run("prn-zoe", open("dm-2", "prn-theo", "general")),
        Ok(Reply::Conversation {
            id: conversation("dm-1")
        })
    );
    assert_eq!(
        world.run("prn-theo", open("dm-3", "prn-theo", "general")),
        Err(Refusal::NotAddressable)
    );
    // A viewer opens none.
    assert_eq!(
        world.run("prn-vera", open("dm-4", "prn-theo", "general")),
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
    let open = |id: &str, with: &str| Command::OpenDm {
        id: conversation(id),
        with: principal(with),
        via: conversation("general"),
    };
    let opened = |id: &str| {
        Ok(Reply::Conversation {
            id: conversation(id),
        })
    };
    assert_eq!(
        world.run("prn-theo", open("dm-theo-zoe", "prn-zoe")),
        opened("dm-theo-zoe")
    );
    // A record no command writes: Mina holds a row in their conversation.
    let stray = support::world::member_row("r-stray", "prn-mina", "dm-theo-zoe");
    world.host.policy_facts().add_row(stray);

    // It is not her conversation with either of them: each of hers is new.
    assert_eq!(
        world.run("prn-mina", open("dm-mina-theo", "prn-theo")),
        opened("dm-mina-theo")
    );
    assert_eq!(
        world.run("prn-mina", open("dm-mina-zoe", "prn-zoe")),
        opened("dm-mina-zoe")
    );
    // And theirs is still the one they have, from either side.
    assert_eq!(
        world.run("prn-zoe", open("dm-again", "prn-theo")),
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
    let open = |id: &str, with: &dure_team::id::PrincipalId| Command::OpenDm {
        id: conversation(id),
        with: with.clone(),
        via: conversation("general"),
    };
    let opened = |id: &str| {
        Ok(Reply::Conversation {
            id: conversation(id),
        })
    };
    assert_eq!(
        world.run("prn-mina", open("dm-people", &principal("prn-theo"))),
        opened("dm-people")
    );
    // A record no command writes: her lead holds a seat in it.
    let stray = support::world::row_on("r-stray", &lead, "agent.seat", "dm-people");
    world.host.policy_facts().add_row(stray);

    // Her conversation with her lead is its own, and the lead is a party
    // of that one only.
    assert_eq!(
        world.run("prn-mina", open("dm-lead", &lead)),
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
        world.run("prn-mina", open("dm-again", &lead)),
        opened("dm-lead")
    );
    assert_eq!(
        world.run("prn-theo", open("dm-again", &principal("prn-mina"))),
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
    let open = |id: &str, with: &dure_team::id::PrincipalId| Command::OpenDm {
        id: conversation(id),
        with: with.clone(),
        via: conversation("general"),
    };
    world
        .run("prn-theo", open("dm-people", &principal("prn-zoe")))
        .expect("opened");
    world
        .run("prn-mina", open("dm-lead", &lead))
        .expect("opened");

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
            Err(Refusal::InvalidBody(reason))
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
    };
    let delete = Command::Delete {
        conversation: general.clone(),
        seq,
    };
    let moderate = Command::Moderate {
        conversation: general.clone(),
        seq,
    };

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
    let moderate = Command::Moderate {
        conversation: conversation("theos"),
        seq,
    };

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
            Command::Moderate {
                conversation: conversation("theos"),
                seq: other
            }
        ),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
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
    let open = Command::OpenDm {
        id: conversation("dm-lead"),
        with: lead.clone(),
        via: conversation("general"),
    };
    assert_eq!(world.run("prn-mina", open), Err(Refusal::NotShared));
    world.seat("prn-mina", "general", &lead).expect("seated");
    let open = |opener: &str| {
        let command = Command::OpenDm {
            id: conversation("dm-lead"),
            with: lead.clone(),
            via: conversation("general"),
        };
        (opener.to_string(), command)
    };
    // Only its owner writes to an agent directly.
    world.join("prn-theo", "general");
    let (theo, command) = open("prn-theo");
    assert_eq!(
        world.run(&theo, command),
        Err(Refusal::Denied(DenyReason::Reserved))
    );
    let (mina, command) = open("prn-mina");
    assert_eq!(
        world.run(&mina, command),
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
            },
            Command::Delete {
                conversation: conversation.clone(),
                seq,
            },
            Command::Moderate {
                conversation: conversation.clone(),
                seq,
            },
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
    let open = Command::OpenDm {
        id: conversation("dm-mina-zoe"),
        with: principal("prn-zoe"),
        via: conversation("general"),
    };
    world.run("prn-mina", open).expect("opened");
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
