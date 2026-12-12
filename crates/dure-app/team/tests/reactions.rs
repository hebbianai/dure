//! Reactions: who may give one, what a message carries, and what an agent
//! may do how often.

mod support;

use dure_team::admission::{AGENT_REACTIONS, Limit, LimitPlace};
use dure_team::conversation::{
    MAX_REACTION_BYTES, MAX_REACTION_KINDS, MAX_REACTION_KINDS_BY_ONE, MAX_REACTIONS, Visibility,
};
use dure_team::host::{Change, Command, HostFacts, Refusal, Reply};
use dure_team::id::LimitKind;
use dure_team::memory::LinkRefusal;
use dure_team::policy::DenyReason;
use support::world::{NOW, World, conversation, principal};

const MINUTE: i64 = 60_000;

fn react(id: &str, seq: u64, emoji: &str, on: bool) -> Command {
    Command::React {
        conversation: conversation(id),
        seq,
        emoji: emoji.to_string(),
        on,
    }
}

/// A message's reactions in a line: each kind with who gave it, in order.
fn reactions(world: &World, id: &str, seq: u64) -> String {
    let message = world
        .host
        .message(&conversation(id), seq)
        .expect("the message");
    let kinds: Vec<String> = message
        .reactions
        .iter()
        .map(|reaction| {
            let by: Vec<&str> = reaction.by.iter().map(|by| by.as_str()).collect();
            format!("{} {}", reaction.emoji, by.join(","))
        })
        .collect();
    kinds.join(" | ")
}

/// An open channel Mina made and Theo joined, with one message of Mina's,
/// and a private one that is Mina's alone, with one message too.
fn general() -> World {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.channel("prn-mina", "plans", Visibility::Private);
    world.join("prn-theo", "general");
    world.post("prn-mina", "general", None, "shipped", &[]);
    world.post("prn-mina", "plans", None, "next", &[]);
    world
}

#[test]
fn a_reaction_is_given_once_and_taken_back() {
    let mut world = general();
    assert_eq!(
        world.run("prn-theo", react("general", 1, "👍", true)),
        Ok(Reply::Done)
    );
    assert_eq!(reactions(&world, "general", 1), "👍 prn-theo");
    // Giving it again changes nothing and writes nothing.
    let written = world.host.written();
    assert_eq!(
        world.run("prn-theo", react("general", 1, "👍", true)),
        Ok(Reply::Done)
    );
    assert_eq!(world.host.written(), written);

    // Kinds stay in the order they were first given, and so do the people
    // who gave each.
    world
        .run("prn-theo", react("general", 1, "🎉", true))
        .expect("given");
    world
        .run("prn-mina", react("general", 1, "👍", true))
        .expect("given");
    assert_eq!(
        reactions(&world, "general", 1),
        "👍 prn-theo,prn-mina | 🎉 prn-theo"
    );

    // Each takes back their own, and only that kind.
    world
        .run("prn-theo", react("general", 1, "👍", false))
        .expect("taken back");
    assert_eq!(reactions(&world, "general", 1), "👍 prn-mina | 🎉 prn-theo");
    let written = world.host.written();
    for nothing_to_take in [("prn-theo", "👍"), ("prn-mina", "🎉"), ("prn-mina", "🚀")] {
        let (person, emoji) = nothing_to_take;
        assert_eq!(
            world.run(person, react("general", 1, emoji, false)),
            Ok(Reply::Done)
        );
    }
    assert_eq!(world.host.written(), written);
    // A kind nobody gives any more is gone.
    world
        .run("prn-mina", react("general", 1, "👍", false))
        .expect("taken back");
    assert_eq!(reactions(&world, "general", 1), "🎉 prn-theo");
}

#[test]
fn only_who_may_react_in_a_conversation_reacts_there() {
    let mut world = general();
    let denied = Err(Refusal::Denied(DenyReason::NoGrant));
    // Zoe reads the open channel without having joined, and Vera only
    // views the organization: neither writes there, not even this much.
    for reader in ["prn-zoe", "prn-vera"] {
        assert_eq!(world.run(reader, react("general", 1, "👍", true)), denied);
        assert_eq!(world.run(reader, react("general", 1, "👍", false)), denied);
    }
    // Whoever may not react is not told which messages exist: a message
    // that is there and one that is not are refused alike.
    for seq in [1, 2, 99] {
        assert_eq!(
            world.run("prn-theo", react("plans", seq, "👍", true)),
            denied
        );
    }
    assert_eq!(reactions(&world, "general", 1), "");
    assert_eq!(reactions(&world, "plans", 1), "");

    // A conversation that does not exist is refused as one he may not
    // react in: nothing says which it is.
    assert_eq!(
        world.run("prn-theo", react("nowhere", 1, "👍", true)),
        denied
    );
    assert_eq!(
        world.run("prn-theo", react("general", 2, "👍", true)),
        Err(Refusal::UnknownMessage)
    );
}

#[test]
fn a_reaction_is_one_short_token() {
    let mut world = general();
    let longest = "a".repeat(MAX_REACTION_BYTES);
    // An emoji made of several joined ones, a named one, and the longest
    // that is taken.
    for emoji in ["👩‍👩‍👧‍👦", ":shipit:", "+1", longest.as_str()] {
        assert_eq!(
            world.run("prn-theo", react("general", 1, emoji, true)),
            Ok(Reply::Done),
            "{emoji:?}"
        );
    }
    let written = world.host.written();
    let too_long = "a".repeat(MAX_REACTION_BYTES + 1);
    for (emoji, why) in [
        ("", "empty"),
        (too_long.as_str(), "too_long"),
        ("a b", "not_one_token"),
        ("a\n", "not_one_token"),
        ("\u{7}", "not_one_token"),
        ("\u{2028}", "not_one_token"),
    ] {
        assert_eq!(
            world.run("prn-theo", react("general", 1, emoji, true)),
            Err(Refusal::InvalidReaction(why.into())),
            "{emoji:?}"
        );
    }
    assert_eq!(world.host.written(), written);
}

#[test]
fn one_person_gives_a_message_only_so_many_kinds_their_agents_with_them() {
    let mut world = general();
    for kind in 0..MAX_REACTION_KINDS_BY_ONE {
        world
            .run("prn-theo", react("general", 1, &format!("k{kind}"), true))
            .expect("one more kind");
    }
    // One more kind of Theo's is not taken: no one principal uses up what
    // a message carries. Mina still gives hers, a new kind or one of his.
    let written = world.host.written();
    assert_eq!(
        world.run("prn-theo", react("general", 1, "one-more", true)),
        Err(Refusal::TooManyReactions)
    );
    assert_eq!(world.host.written(), written);
    for emoji in ["one-more", "k0"] {
        assert_eq!(
            world.run("prn-mina", react("general", 1, emoji, true)),
            Ok(Reply::Done)
        );
    }
    // What his agents give counts with what he gives, as their files do:
    // seating more agents gives him no more kinds. One of his kinds given
    // again by his agent is no new kind of his.
    for name in ["bot", "helper"] {
        let agent = world.register("prn-theo", name, None);
        world.seat("prn-theo", "general", &agent).expect("seated");
    }
    let as_agent = |world: &mut World, name: &str, emoji: &str| {
        world.as_agent("prn-theo", name, NOW, react("general", 1, emoji, true))
    };
    let written = world.host.written();
    for name in ["bot", "helper"] {
        assert_eq!(
            as_agent(&mut world, name, &format!("from-{name}")),
            Err(LinkRefusal::Host(Refusal::TooManyReactions))
        );
    }
    assert_eq!(world.host.written(), written);
    assert_eq!(as_agent(&mut world, "bot", "k1"), Ok(Reply::Done));
    // Taking one back makes room for another of his own, or of an agent
    // of his.
    world
        .run("prn-theo", react("general", 1, "k0", false))
        .expect("taken back");
    assert_eq!(
        world.run("prn-theo", react("general", 1, "one-more", true)),
        Ok(Reply::Done)
    );
    assert_eq!(
        as_agent(&mut world, "helper", "from-helper"),
        Err(LinkRefusal::Host(Refusal::TooManyReactions))
    );
    // Mina's agent has Mina's kinds, not Theo's.
    let lead = world.register("prn-mina", "lead", None);
    world.seat("prn-mina", "general", &lead).expect("seated");
    assert_eq!(
        world.as_agent(
            "prn-mina",
            "lead",
            NOW,
            react("general", 1, "from-lead", true)
        ),
        Ok(Reply::Done)
    );
}

#[test]
fn a_message_carries_only_so_many_kinds_of_reaction() {
    let mut world = general();
    // As many kinds as a message carries but one, each given by someone
    // else: written straight into the store.
    let crowd = (0..MAX_REACTION_KINDS - 1)
        .map(|nth| Change::SetReaction {
            conversation: conversation("general"),
            seq: 1,
            principal: principal(&format!("prn-crowd-{nth}")),
            emoji: format!("k{nth}"),
            on: true,
        })
        .collect();
    world.host.apply(crowd);
    assert_eq!(
        world.run("prn-theo", react("general", 1, "the-last-kind", true)),
        Ok(Reply::Done)
    );
    let written = world.host.written();
    for person in ["prn-theo", "prn-mina"] {
        assert_eq!(
            world.run(person, react("general", 1, "one-more", true)),
            Err(Refusal::TooManyReactions),
            "{person}"
        );
    }
    assert_eq!(world.host.written(), written);
    // A kind that is there is still given by someone else, and once one
    // kind is gone another has room.
    assert_eq!(
        world.run("prn-mina", react("general", 1, "k3", true)),
        Ok(Reply::Done)
    );
    world
        .run("prn-theo", react("general", 1, "the-last-kind", false))
        .expect("taken back");
    assert_eq!(
        world.run("prn-mina", react("general", 1, "one-more", true)),
        Ok(Reply::Done)
    );
}

#[test]
fn a_message_carries_only_so_many_reactions_in_all() {
    let mut world = general();
    // Many people gave the same few kinds: written straight into the
    // store, one short of what a message carries.
    let crowd = (0..MAX_REACTIONS - 1)
        .map(|nth| Change::SetReaction {
            conversation: conversation("general"),
            seq: 1,
            principal: principal(&format!("prn-crowd-{}", nth / 4)),
            emoji: format!("k{}", nth % 4),
            on: true,
        })
        .collect();
    world.host.apply(crowd);

    assert_eq!(
        world.run("prn-theo", react("general", 1, "k0", true)),
        Ok(Reply::Done)
    );
    let written = world.host.written();
    // Full: neither a kind that is there nor a new one is taken.
    for emoji in ["k1", "new"] {
        assert_eq!(
            world.run("prn-mina", react("general", 1, emoji, true)),
            Err(Refusal::TooManyReactions)
        );
    }
    assert_eq!(world.host.written(), written);
    // Taking one back is always possible, and makes room for one.
    world
        .run("prn-theo", react("general", 1, "k0", false))
        .expect("taken back");
    assert_eq!(
        world.run("prn-mina", react("general", 1, "new", true)),
        Ok(Reply::Done)
    );
}

#[test]
fn a_deleted_message_has_no_reactions_and_takes_none() {
    let mut world = general();
    world
        .run("prn-theo", react("general", 1, "👍", true))
        .expect("given");
    let delete = Command::Delete {
        conversation: conversation("general"),
        seq: 1,
        signed: None,
    };
    world.run("prn-mina", delete).expect("deleted");
    assert_eq!(reactions(&world, "general", 1), "");
    for on in [true, false] {
        assert_eq!(
            world.run("prn-theo", react("general", 1, "👍", on)),
            Err(Refusal::UnknownMessage)
        );
    }
}

#[test]
fn an_agent_gives_and_takes_back_reactions_only_so_often() {
    let mut world = general();
    world.channel("prn-mina", "side", Visibility::Open);
    world.join("prn-theo", "side");
    world.post("prn-mina", "side", None, "elsewhere", &[]);
    let bot = world.register("prn-theo", "bot", None);
    let helper = world.register("prn-theo", "helper", None);
    for channel in ["general", "side"] {
        world.seat("prn-theo", channel, &bot).expect("seated");
        world.seat("prn-theo", channel, &helper).expect("seated");
    }
    let two_a_minute = Some(Limit {
        max: 2,
        window_ms: Some(MINUTE),
    });
    let reactions_limit = LimitKind::new("agent.reactions").expect("a limit name");
    world.limit("agent.reactions", LimitPlace::Organization, two_a_minute);

    let as_bot = |world: &mut World, now_ms: i64, command: Command| {
        world.as_agent("prn-theo", "bot", now_ms, command)
    };
    assert_eq!(
        as_bot(&mut world, NOW, react("general", 1, "👍", true)),
        Ok(Reply::Done)
    );
    // What is already so is not a change, and is not counted.
    assert_eq!(
        as_bot(&mut world, NOW, react("general", 1, "👍", true)),
        Ok(Reply::Done)
    );
    // Taking one back is a change like giving one.
    assert_eq!(
        as_bot(&mut world, NOW, react("general", 1, "👍", false)),
        Ok(Reply::Done)
    );
    let written = world.host.written();
    let limited = Err(LinkRefusal::Host(Refusal::Limited {
        limit: reactions_limit,
        digest: false,
        until_ms: Some(MINUTE),
    }));
    assert_eq!(
        as_bot(&mut world, NOW, react("general", 1, "🎉", true)),
        limited
    );
    assert_eq!(
        as_bot(&mut world, MINUTE - 1, react("general", 1, "🎉", true)),
        limited
    );
    assert_eq!(world.host.written(), written);
    assert_eq!(reactions(&world, "general", 1), "");

    // The rate is one agent's in one conversation.
    assert_eq!(
        as_bot(&mut world, NOW, react("side", 1, "🎉", true)),
        Ok(Reply::Done)
    );
    assert_eq!(
        world.as_agent("prn-theo", "helper", NOW, react("general", 1, "🎉", true)),
        Ok(Reply::Done)
    );
    // A person is not counted.
    for round in 0..3 {
        for on in [true, false] {
            assert_eq!(
                world.run("prn-theo", react("general", 1, "👀", on)),
                Ok(Reply::Done),
                "round {round}"
            );
        }
    }
    // And the next window is a new count.
    assert_eq!(
        as_bot(&mut world, MINUTE, react("general", 1, "🎉", true)),
        Ok(Reply::Done)
    );

    // With no limit set, the built-in one holds.
    world.limit("agent.reactions", LimitPlace::Organization, None);
    let mut taken = 0;
    let later = 10 * AGENT_REACTIONS.default.window_ms.expect("a window");
    while as_bot(&mut world, later, react("side", 1, "🔁", taken % 2 == 0)).is_ok() {
        taken += 1;
        // A limit that never holds is a failure, not a test that never
        // ends.
        assert!(taken <= 10 * AGENT_REACTIONS.default.max, "never limited");
    }
    assert_eq!(taken, AGENT_REACTIONS.default.max);
}
