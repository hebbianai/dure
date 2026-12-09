//! What a principal has read: one mark per conversation, on the host.

mod support;

use dure_team::conversation::Visibility;
use dure_team::host::{Answer, Command, Listed, MAX_MENTIONS_COUNTED, Query, Refusal, Reply};
use dure_team::memory::LinkRefusal;
use dure_team::policy::DenyReason;
use support::world::{NOW, World, agent, conversation, principal};

fn mark(id: &str, seq: u64) -> Command {
    Command::MarkRead {
        conversation: conversation(id),
        seq,
    }
}

/// How `person` lists one conversation: the mark, what is unread, and how
/// many of those name them.
fn unread(world: &World, person: &str, id: &str) -> (u64, u64, usize) {
    let listed: Listed = world
        .listed(person)
        .into_iter()
        .find(|listed| listed.conversation.id == conversation(id))
        .expect("listed");
    (listed.last_read_seq, listed.unread, listed.mentions)
}

fn general() -> World {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.channel("prn-mina", "plans", Visibility::Private);
    world.join("prn-theo", "general");
    world
}

#[test]
fn a_read_mark_moves_forward_and_never_past_the_newest_message() {
    let mut world = general();
    for body in ["one", "two", "three"] {
        world.post("prn-mina", "general", None, body, &[]);
    }
    assert_eq!(unread(&world, "prn-theo", "general"), (0, 3, 0));

    assert_eq!(world.run("prn-theo", mark("general", 2)), Ok(Reply::Done));
    assert_eq!(unread(&world, "prn-theo", "general"), (2, 1, 0));
    // An older mark, from a device that was behind, moves nothing and
    // writes nothing. Neither does the same mark again.
    let written = world.host.written();
    for seq in [1, 2, 0] {
        assert_eq!(world.run("prn-theo", mark("general", seq)), Ok(Reply::Done));
    }
    assert_eq!(world.host.written(), written);
    assert_eq!(unread(&world, "prn-theo", "general"), (2, 1, 0));

    // A mark past the newest message is the newest message.
    assert_eq!(world.run("prn-theo", mark("general", 99)), Ok(Reply::Done));
    assert_eq!(unread(&world, "prn-theo", "general"), (3, 0, 0));
    world.post("prn-mina", "general", None, "four", &[]);
    assert_eq!(unread(&world, "prn-theo", "general"), (3, 1, 0));

    // A mark is one principal's in one conversation. Zoe reads the open
    // channel without having joined it, and has her own.
    assert_eq!(unread(&world, "prn-zoe", "general"), (0, 4, 0));
    assert_eq!(world.run("prn-zoe", mark("general", 1)), Ok(Reply::Done));
    assert_eq!(unread(&world, "prn-zoe", "general"), (1, 3, 0));
    assert_eq!(unread(&world, "prn-theo", "general"), (3, 1, 0));
}

#[test]
fn whoever_may_not_read_a_conversation_marks_nothing_there() {
    let mut world = general();
    world.post("prn-mina", "plans", None, "private", &[]);
    let written = world.host.written();

    assert_eq!(
        world.run("prn-theo", mark("plans", 1)),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    // A conversation that does not exist is refused as one he may not
    // read: nothing says which it is.
    assert_eq!(
        world.run("prn-theo", mark("nowhere", 1)),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    assert_eq!(world.host.written(), written);
}

#[test]
fn mentions_are_counted_past_the_mark_and_not_for_what_was_deleted() {
    let mut world = general();
    let theo = principal("prn-theo");
    let zoe = principal("prn-zoe");
    world.post("prn-mina", "general", None, "Theo?", &[&theo]);
    world.post("prn-mina", "general", None, "Zoe?", &[&zoe]);
    let third = world.post("prn-mina", "general", None, "both of you", &[&theo, &zoe]);
    assert_eq!(unread(&world, "prn-theo", "general"), (0, 3, 2));
    assert_eq!(unread(&world, "prn-zoe", "general"), (0, 3, 2));
    assert_eq!(unread(&world, "prn-vera", "general"), (0, 3, 0));

    // Past the mark only.
    assert_eq!(world.run("prn-theo", mark("general", 1)), Ok(Reply::Done));
    assert_eq!(unread(&world, "prn-theo", "general"), (1, 2, 1));
    // A deleted message names nobody any more. It still has its place, so
    // it is still one message not read.
    let delete = Command::Delete {
        conversation: conversation("general"),
        seq: third,
        signed: None,
    };
    assert_eq!(world.run("prn-mina", delete), Ok(Reply::Done));
    assert_eq!(unread(&world, "prn-theo", "general"), (1, 2, 0));
    assert_eq!(unread(&world, "prn-zoe", "general"), (0, 3, 1));
}

#[test]
fn mentions_are_counted_up_to_a_bound() {
    let mut world = general();
    let theo = principal("prn-theo");
    for _ in 0..MAX_MENTIONS_COUNTED + 3 {
        world.post("prn-mina", "general", None, "Theo!", &[&theo]);
    }
    let all = u64::try_from(MAX_MENTIONS_COUNTED + 3).expect("fits");
    assert_eq!(
        unread(&world, "prn-theo", "general"),
        (0, all, MAX_MENTIONS_COUNTED)
    );
}

#[test]
fn posting_keeps_an_author_read_who_had_read_everything() {
    let mut world = general();
    // Theo had read everything there was: nothing. His own message is not
    // one he has yet to read.
    world.post("prn-theo", "general", None, "first", &[]);
    assert_eq!(unread(&world, "prn-theo", "general"), (1, 0, 0));
    assert_eq!(unread(&world, "prn-mina", "general"), (0, 1, 0));

    // Mina posts without having read Theo's message. Her mark stays where
    // it was: posting does not read for her what she has not read.
    world.post("prn-mina", "general", None, "second", &[]);
    assert_eq!(unread(&world, "prn-mina", "general"), (0, 2, 0));
    assert_eq!(unread(&world, "prn-theo", "general"), (1, 1, 0));

    // Once she has read up to the newest, her next message keeps her read.
    assert_eq!(world.run("prn-mina", mark("general", 2)), Ok(Reply::Done));
    world.post("prn-mina", "general", None, "third", &[]);
    assert_eq!(unread(&world, "prn-mina", "general"), (3, 0, 0));
}

#[test]
fn an_agent_has_a_read_mark_of_its_own() {
    let mut world = general();
    let lead = world.register("prn-mina", "lead", None);
    world.seat("prn-mina", "general", &lead).expect("seated");
    world.post("prn-theo", "general", None, "one", &[&lead]);
    world.post("prn-theo", "general", None, "two", &[]);

    let list = Query::Conversations {
        after: None,
        limit: 50,
    };
    let listed =
        |world: &mut World| match world
            .link("prn-mina")
            .ask_as_agent(&agent("lead"), &list, NOW)
        {
            Ok(Answer::Conversations { items, .. }) => items
                .iter()
                .map(|listed| (listed.last_read_seq, listed.unread, listed.mentions))
                .collect::<Vec<_>>(),
            other => panic!("the lead's conversations: {other:?}"),
        };
    assert_eq!(listed(&mut world), [(0, 2, 1)]);
    assert_eq!(
        world.as_agent("prn-mina", "lead", NOW, mark("general", 1)),
        Ok(Reply::Done)
    );
    assert_eq!(listed(&mut world), [(1, 1, 0)]);
    // The mark is the agent's. Its owner's is her own.
    assert_eq!(unread(&world, "prn-mina", "general"), (0, 2, 0));
    // An agent marks only where it is seated.
    assert_eq!(
        world.as_agent("prn-mina", "lead", NOW, mark("plans", 1)),
        Err(LinkRefusal::Host(Refusal::Denied(DenyReason::NoGrant)))
    );
}
