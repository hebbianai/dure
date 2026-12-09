//! How much may be written: by one person, and by everyone together
//! (contract 11, "Ceilings").

mod support;

use dure_team::admission::{
    Limit, LimitPlace, MEMBER_CHANNELS, MEMBER_WRITES, ORGANIZATION_EVENTS,
};
use dure_team::conversation::Visibility;
use dure_team::host::{CURSOR_LASTS_MS, Command, HostFacts, MAX_EVENTS, Refusal, Reply};
use dure_team::id::LimitKind;
use dure_team::memory::LinkRefusal;
use support::keys::TestKeys;
use support::member::Team;
use support::world::{NOW, World, conversation, principal};

const WINDOW_MS: i64 = 10 * 60 * 1_000;

fn limited(kind: &str, until_ms: Option<i64>) -> Refusal {
    Refusal::Limited {
        limit: LimitKind::new(kind).expect("a limit"),
        digest: false,
        until_ms,
    }
}

fn per_window(max: u32) -> Option<Limit> {
    Some(Limit {
        max,
        window_ms: Some(WINDOW_MS),
    })
}

/// An open channel that everyone is in, with a message of Theo's, and one that
/// is Theo's alone.
fn harbor() -> World {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.channel("prn-theo", "mine", Visibility::Private);
    world.join("prn-theo", "general");
    world.join("prn-zoe", "general");
    world.post("prn-theo", "general", None, "first", &[]);
    world.post("prn-theo", "mine", None, "note", &[]);
    world
}

fn react(id: &str, on: bool) -> Command {
    Command::React {
        conversation: conversation(id),
        seq: 1,
        emoji: "👍".to_string(),
        on,
    }
}

/// Theo gives and takes back a reaction where nobody sees it, for as long as he
/// may. How often that was.
fn flood(world: &mut World, now_ms: i64) -> u32 {
    let given = |world: &World| {
        let note = world
            .host
            .message(&conversation("mine"), 1)
            .expect("a note");
        !note.reactions.is_empty()
    };
    let mut times = 0;
    loop {
        let on = !given(world);
        match world.run_at("prn-theo", now_ms, react("mine", on)) {
            Ok(_) => times += 1,
            Err(refusal) => {
                let until_ms = now_ms - now_ms.rem_euclid(WINDOW_MS) + WINDOW_MS;
                assert_eq!(refusal, limited("member.writes", Some(until_ms)));
                // Over the limit it changes nothing.
                assert_eq!(given(world), !on);
                return times;
            }
        }
        assert!(times <= MEMBER_WRITES.default.max, "it ends");
    }
}

/// Without a ceiling one member could fill the organization's log at no cost,
/// and everyone who watches would read through it.
#[test]
fn one_member_fills_no_log() {
    let mut world = harbor();
    let before = world.host.log_head();
    let cursor = world.watch_at("prn-zoe", NOW, None, MAX_EVENTS).cursor;
    let most = MEMBER_WRITES.default.max;
    // Some of it he wrote before, in this window.
    let wrote = 4;
    assert_eq!(flood(&mut world, NOW), most - wrote);
    assert_eq!(flood(&mut world, NOW + 1), 0);
    assert_eq!(flood(&mut world, WINDOW_MS), most);
    let logged = world.host.log_head() - before;
    assert_eq!(logged, u64::from(2 * most - wrote));
    // In as long as a cursor lasts, nobody else is told of any of it.
    let page = world.watch_at("prn-zoe", NOW + CURSOR_LASTS_MS, Some(cursor), MAX_EVENTS);
    assert_eq!((page.gap, page.events.len(), page.more), (false, 0, false));
    // Others write as before.
    let post = world.message("general", None, "still here", &[]);
    assert!(world.run_at("prn-zoe", WINDOW_MS, post).is_ok());
}

/// Every way to write something counts once, and at the ceiling none is open.
#[test]
fn each_way_to_write_counts() {
    let ways = |world: &mut World| -> Vec<(&'static str, Command)> {
        vec![
            ("post", world.message("general", None, "more", &[])),
            (
                "edit",
                Command::Edit {
                    conversation: conversation("general"),
                    seq: 1,
                    body: "changed".to_string(),
                    signed: None,
                },
            ),
            (
                "delete",
                Command::Delete {
                    conversation: conversation("general"),
                    seq: 1,
                    signed: None,
                },
            ),
            ("react", react("general", true)),
            (
                "leave",
                Command::Leave {
                    conversation: conversation("general"),
                },
            ),
            (
                "create",
                Command::CreateChannel {
                    name: "new".to_string(),
                    visibility: Visibility::Open,
                    client_id: world.client_id(),
                },
            ),
            (
                "open a direct message",
                Command::OpenDm {
                    with: principal("prn-zoe"),
                    via: conversation("general"),
                },
            ),
        ]
    };
    let reached = limited("member.writes", Some(WINDOW_MS));
    for nth in 0..ways(&mut harbor()).len() {
        // He wrote four times.
        let may = |times: u32| {
            let mut world = harbor();
            let theo = LimitPlace::Principal {
                id: principal("prn-theo"),
            };
            world.limit("member.writes", theo, per_window(times));
            world
        };
        let mut world = may(4);
        let (name, command) = ways(&mut world).swap_remove(nth);
        let logged = world.host.log_head();
        assert_eq!(
            world.run("prn-theo", command),
            Err(reached.clone()),
            "{name}"
        );
        assert_eq!(world.host.log_head(), logged, "{name}");

        let mut world = may(5);
        let (_, command) = ways(&mut world).swap_remove(nth);
        assert!(world.run("prn-theo", command).is_ok(), "{name}");
        let one_more = react("mine", true);
        assert_eq!(
            world.run("prn-theo", one_more),
            Err(reached.clone()),
            "{name}"
        );
    }
}

/// An app marks what its person reads. That uses up nothing of what they may
/// write, nor the other way round.
#[test]
fn what_a_person_says_of_themselves_is_counted_apart() {
    let mut world = harbor();
    for nth in 0..4 {
        world.post("prn-zoe", "general", None, &format!("{nth}"), &[]);
    }
    let mark = |seq| Command::MarkRead {
        conversation: conversation("general"),
        seq,
    };
    let theo = || LimitPlace::Principal {
        id: principal("prn-theo"),
    };
    world.limit("member.marks", theo(), per_window(2));
    world.limit("member.writes", theo(), per_window(5));
    for seq in [2, 3] {
        assert_eq!(world.run("prn-theo", mark(seq)), Ok(Reply::Done));
    }
    let refused = Err(limited("member.marks", Some(WINDOW_MS)));
    assert_eq!(world.run("prn-theo", mark(4)), refused);
    // What says nothing new is not counted, nor refused.
    assert_eq!(world.run("prn-theo", mark(3)), Ok(Reply::Done));
    let mute = Command::MutePerson {
        person: principal("prn-zoe"),
        on: true,
    };
    assert_eq!(world.run("prn-theo", mute), refused);
    world.post("prn-theo", "general", None, "I may write", &[]);
    let post = world.message("general", None, "and no more", &[]);
    assert!(world.run("prn-theo", post).is_err());
    assert_eq!(
        world.run_at("prn-theo", WINDOW_MS, mark(4)),
        Ok(Reply::Done)
    );
}

/// What someone's agents write counts with them, whoever has how many.
#[test]
fn an_agent_writes_out_of_its_owner_s_ceiling() {
    let mut world = harbor();
    let lead = world.register("prn-mina", "lead", None);
    world.seat("prn-mina", "general", &lead).expect("seated");
    let mina = LimitPlace::Principal {
        id: principal("prn-mina"),
    };
    // She made a channel, registered an agent, seated it, and sets this.
    world.limit("member.writes", mina, per_window(5));
    let first = world.message("general", None, "one", &[]);
    let second = world.message("general", None, "two", &[]);
    assert!(world.as_agent("prn-mina", "lead", NOW, first).is_ok());
    let refused = world.as_agent("prn-mina", "lead", NOW, second);
    let reached = LinkRefusal::Host(limited("member.writes", Some(WINDOW_MS)));
    assert_eq!(refused, Err(reached));
}

/// Everyone together writes only so much. Nobody is kept by that from taking
/// something away.
#[test]
fn everyone_together_fills_no_log() {
    let mut world = harbor();
    world.post("prn-zoe", "general", None, "zoe's", &[]);
    let least = ORGANIZATION_EVENTS.least;
    world.limit(
        "organization.events",
        LimitPlace::Organization,
        per_window(least),
    );
    let mut nth = 0;
    let refused = loop {
        let who = ["prn-theo", "prn-zoe", "prn-mina"][nth % 3];
        let post = world.message("general", None, &format!("{nth}"), &[]);
        if let Err(refusal) = world.run(who, post) {
            break refusal;
        }
        nth += 1;
    };
    let reached = limited("organization.events", Some(WINDOW_MS));
    assert_eq!(refused, reached);
    assert_eq!(world.host.log_head(), u64::from(least));
    // Vera has written nothing, and is told the same.
    let channel = Command::CreateChannel {
        name: "new".to_string(),
        visibility: Visibility::Open,
        client_id: world.client_id(),
    };
    for (who, command) in [
        ("prn-zoe", react("general", true)),
        ("prn-mina", channel),
        ("prn-theo", world.message("mine", None, "alone", &[])),
    ] {
        assert_eq!(world.run(who, command), Err(reached.clone()), "{who}");
    }
    let mark = Command::MarkRead {
        conversation: conversation("general"),
        seq: 2,
    };
    let delete = Command::Delete {
        conversation: conversation("general"),
        seq: 1,
        signed: None,
    };
    let moderate = Command::Moderate {
        conversation: conversation("general"),
        seq: 2,
    };
    let leave = Command::Leave {
        conversation: conversation("general"),
    };
    for (who, command) in [
        ("prn-theo", mark),
        ("prn-theo", delete),
        ("prn-mina", moderate),
        ("prn-theo", leave),
    ] {
        assert_eq!(
            world.run(who, command.clone()),
            Ok(Reply::Done),
            "{command:?}"
        );
    }
    // That counts too, so it makes no more room for anyone.
    world.limit(
        "organization.events",
        LimitPlace::Organization,
        per_window(least + 3),
    );
    let post = world.message("general", None, "room?", &[]);
    assert_eq!(world.run("prn-zoe", post), Err(reached));
    // Whoever manages the organization lifts it, and time does.
    let post = world.message("general", None, "next", &[]);
    assert!(world.run_at("prn-zoe", WINDOW_MS, post).is_ok());
    world.limit("organization.events", LimitPlace::Organization, None);
    world.post("prn-zoe", "general", None, "lifted", &[]);
}

/// Whoever floods an organization, or an owner's agents, keeps no owner from
/// taking someone out, or an invite back.
#[test]
fn no_ceiling_keeps_an_owner_from_taking_someone_out() {
    let mut team = Team::founded("mina");
    team.add("ada", "organization.owner");
    team.add("theo", "organization.member");
    team.add("zoe", "organization.member");
    team.channel("mina", "general", Visibility::Open);
    let open = team.invite("eve", "organization.member", &[]);
    let waits = team.invite("kim", "organization.member", &[]);
    team.ask_to_join(&waits);
    for (kind, max) in [("organization.events", 100), ("member.writes", 1)] {
        let command = Command::SetLimit {
            limit: LimitKind::new(kind).expect("a limit"),
            place: LimitPlace::Organization,
            to: per_window(max),
        };
        assert_eq!(team.run("mina", &command), Ok(Reply::Done));
    }
    let nothing_more = Err(limited("member.writes", Some(WINDOW_MS)));
    assert_eq!(team.post("mina", "general", "hello"), nothing_more);
    let cancel = Command::CancelInvite {
        key: TestKeys::public(&open.invite_key),
    };
    for command in [cancel, team.refusal("kim"), team.removal("mina", "theo")] {
        assert!(team.run("mina", &command).is_ok(), "{command:?}");
    }
    let join = Command::Join {
        conversation: conversation("general"),
    };
    assert_eq!(team.run("zoe", &join), Ok(Reply::Done));
    assert_eq!(team.post("zoe", "general", "hello"), nothing_more);
    let leaving = team.leaving("zoe");
    assert!(team.run("zoe", &leaving).is_ok());
}

/// What someone's agents were sent is taken by their backend, also when they can
/// write nothing more: otherwise it would be sent for ever.
#[test]
fn a_backend_settles_what_it_was_sent_at_the_ceiling() {
    let mut world = harbor();
    let lead = world.register("prn-mina", "lead", None);
    world.seat("prn-mina", "general", &lead).expect("seated");
    world.post("prn-zoe", "general", None, "look at this", &[&lead]);
    let mina = LimitPlace::Principal {
        id: principal("prn-mina"),
    };
    world.limit("member.writes", mina, per_window(1));
    let post = world.message("general", None, "no more", &[]);
    assert!(world.run("prn-mina", post).is_err());
    assert_eq!(world.host.queued(&lead, 9), 1);
    assert_eq!(world.link("prn-mina").deliver(NOW).len(), 1);
    assert_eq!(world.host.queued(&lead, 9), 0);
}

/// A channel is there for good, so one person makes only so many.
#[test]
fn one_person_makes_only_so_many_channels() {
    let mut world = harbor();
    let theo = LimitPlace::Principal {
        id: principal("prn-theo"),
    };
    let two = Some(Limit {
        max: 2,
        window_ms: None,
    });
    world.limit("member.channels", theo, two);
    let create = |world: &mut World, name: &str| Command::CreateChannel {
        name: name.to_string(),
        visibility: Visibility::Private,
        client_id: world.client_id(),
    };
    let second = create(&mut world, "second");
    let third = create(&mut world, "third");
    let made = world.run("prn-theo", second.clone());
    assert!(matches!(made, Ok(Reply::Conversation { .. })), "{made:?}");
    let refused = Err(limited("member.channels", None));
    assert_eq!(world.run("prn-theo", third.clone()), refused);
    // Not next week either. The same request again is answered as before.
    let next_week = 7 * 24 * 6 * WINDOW_MS;
    assert_eq!(world.run_at("prn-theo", next_week, third.clone()), refused);
    assert_eq!(world.run("prn-theo", second), made);
    // Leaving one makes no room, and others make their own.
    let leave = Command::Leave {
        conversation: conversation("mine"),
    };
    assert_eq!(world.run("prn-theo", leave), Ok(Reply::Done));
    assert_eq!(world.run("prn-theo", third), refused);
    let other = create(&mut world, "third");
    assert!(world.run("prn-zoe", other).is_ok());
    assert_eq!(MEMBER_CHANNELS.default.window_ms, None);
}

/// The audit has who came to a ceiling and to which, once in a while and not
/// once for each try.
#[test]
fn whoever_reaches_a_ceiling_is_on_record() {
    let mut world = harbor();
    let before = world.host.audit().len();
    flood(&mut world, NOW);
    for _ in 0..50 {
        assert_eq!(flood(&mut world, NOW), 0);
    }
    let entries = world.host.audit();
    let denied: Vec<(String, String)> = entries[before..]
        .iter()
        .filter_map(|entry| {
            let denied = entry.record.denied.as_ref()?.as_str().to_string();
            Some((entry.record.caller.to_string(), denied))
        })
        .collect();
    let reached = ("prn-theo".to_string(), "limited_member_writes".to_string());
    assert_eq!(denied, [reached]);

    // An agent that is told to gather what it has did nothing to record.
    let lead = world.register("prn-mina", "lead", None);
    world.seat("prn-mina", "general", &lead).expect("seated");
    let one = per_window(1);
    world.limit("agent.posts", LimitPlace::Organization, one);
    let before = world.host.audit().len();
    for (body, posted) in [("one", true), ("two", false)] {
        let post = world.message("general", None, body, &[]);
        let done = world.as_agent("prn-mina", "lead", NOW, post);
        assert_eq!(done.is_ok(), posted, "{done:?}");
    }
    let entries = &world.host.audit()[before..];
    assert!(entries.iter().all(|entry| entry.record.denied.is_none()));
}

/// Nobody sets a ceiling so low that nothing could lift it again.
#[test]
fn a_ceiling_always_leaves_something() {
    for (kind, least) in [("member.writes", 1), ("organization.events", 100)] {
        let mut world = harbor();
        let mut set = |max| {
            let command = Command::SetLimit {
                limit: LimitKind::new(kind).expect("a limit"),
                place: LimitPlace::Organization,
                to: per_window(max),
            };
            world.run("prn-mina", command)
        };
        assert!(
            matches!(set(least - 1), Err(Refusal::InvalidLimit(_))),
            "{kind}"
        );
        assert_eq!(set(least), Ok(Reply::Done), "{kind}");
    }
}
