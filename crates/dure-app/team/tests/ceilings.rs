//! How much may be written: by one person, and by everyone together
//! (contract 11, "Ceilings").

mod support;

use dure_team::admission::{
    Limit, LimitPlace, MEMBER_CHANNELS, MEMBER_WRITES, ORGANIZATION_EVENTS,
};
use dure_team::audit::MAX_DENIALS_RECORDED;
use dure_team::conversation::{Range, Visibility};
use dure_team::host::{
    CURSOR_LASTS_MS, Change, Command, HostFacts, MAX_EVENTS, Query, Refusal, Reply,
};
use dure_team::id::LimitKind;
use dure_team::memory::LinkRefusal;
use support::keys::TestKeys;
use support::member::Team;
use support::world::{NOW, World, caller, caller_when, conversation, principal};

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

/// A limit for everyone, also one so low that no owner may set it.
fn stored(kind: &str, max: u32) -> Change {
    Change::SetLimit {
        limit: LimitKind::new(kind).expect("a limit"),
        place: LimitPlace::Organization,
        to: per_window(max),
    }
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

/// What someone's agents write counts together, however many they are, and uses
/// up nothing of what their owner may write or must be able to do. Others can
/// keep an agent busy, and its owner with it.
#[test]
fn agents_write_out_of_a_ceiling_of_their_own() {
    let mut world = harbor();
    let lead = world.register("prn-mina", "lead", None);
    let reviewer = world.register("prn-mina", "reviewer", Some("lead"));
    for agent in [&lead, &reviewer] {
        world.seat("prn-mina", "general", agent).expect("seated");
    }
    let mina = LimitPlace::Principal {
        id: principal("prn-mina"),
    };
    world.limit("member.agent_writes", mina, per_window(2));
    let say = |world: &mut World, name: &str, body: &str| {
        let post = world.message("general", None, body, &[]);
        world.as_agent("prn-mina", name, NOW, post).map(|_| ())
    };
    assert_eq!(say(&mut world, "lead", "one"), Ok(()));
    assert_eq!(say(&mut world, "reviewer", "two"), Ok(()));
    let reached = LinkRefusal::Host(limited("member.agent_writes", Some(WINDOW_MS)));
    for name in ["lead", "reviewer"] {
        assert_eq!(say(&mut world, name, "three"), Err(reached.clone()));
    }
    world.post("prn-mina", "general", None, "I may", &[]);
    // What an agent has read counts there as well, and not with what its owner
    // has.
    let mark = Command::MarkRead {
        conversation: conversation("general"),
        seq: 3,
    };
    let marked = world.as_agent("prn-mina", "lead", NOW, mark);
    assert_eq!(marked.map(|_| ()), Err(reached));
}

/// Whoever manages an organization, and has written as much as they may, still
/// sets a limit and takes a message down. Otherwise a low limit of their own, or
/// someone who writes too much, would hold until the window ends.
#[test]
fn whoever_manages_is_kept_from_it_by_no_ceiling() {
    let mut world = harbor();
    world.host.apply(vec![stored("member.writes", 0)]);
    let reached = limited("member.writes", Some(WINDOW_MS));
    let post = world.message("general", None, "no", &[]);
    assert_eq!(world.run("prn-mina", post), Err(reached));
    let moderate = Command::Moderate {
        conversation: conversation("general"),
        seq: 1,
    };
    assert_eq!(world.run("prn-mina", moderate), Ok(Reply::Done));
    world.limit("member.writes", LimitPlace::Organization, None);
    world.post("prn-mina", "general", None, "yes", &[]);

    // Nor by how often they change who is where: she sets it to once a day, and
    // takes that back at once.
    let once_a_day = Some(Limit {
        max: 1,
        window_ms: Some(24 * 6 * WINDOW_MS),
    });
    let everyone = || LimitPlace::Organization;
    world.limit("member.changes", everyone(), once_a_day);
    world.limit("member.changes", everyone(), None);

    // That has a limit of its own, which nobody sets so low, or over so long,
    // that they could not lift it.
    let set = |max, window_ms| Command::SetLimit {
        limit: LimitKind::new("member.managing").expect("a limit"),
        place: LimitPlace::Organization,
        to: Some(Limit {
            max,
            window_ms: Some(window_ms),
        }),
    };
    for (max, window_ms, why) in [
        (59, WINDOW_MS, "too_low"),
        (60, WINDOW_MS + 1, "window_out_of_range"),
    ] {
        let refused = Err(Refusal::InvalidLimit(why.into()));
        assert_eq!(world.run("prn-mina", set(max, window_ms)), refused);
    }
}

/// Taking messages down is bounded too: each is something that happened, and is
/// in the audit. It uses up nothing of what someone may write.
#[test]
fn whoever_manages_does_only_so_much_of_it() {
    let mut world = harbor();
    world.host.apply(vec![stored("member.managing", 1)]);
    for body in ["one", "two"] {
        world.post("prn-theo", "general", None, body, &[]);
    }
    let moderate = |seq| Command::Moderate {
        conversation: conversation("general"),
        seq,
    };
    assert_eq!(world.run("prn-mina", moderate(1)), Ok(Reply::Done));
    let reached = limited("member.managing", Some(WINDOW_MS));
    assert_eq!(world.run("prn-mina", moderate(2)), Err(reached));
    world.post("prn-mina", "general", None, "I may write", &[]);
}

/// Everyone together writes only so much. Nobody is kept by that from taking
/// something away.
#[test]
fn everyone_together_fills_no_log() {
    let mut world = harbor();
    world.post("prn-zoe", "general", None, "zoe's", &[]);
    // Less than an owner may set, so that three people come to it.
    let most = 100;
    world.host.apply(vec![stored("organization.events", most)]);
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
    assert_eq!(world.host.log_head(), u64::from(most));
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
    world
        .host
        .apply(vec![stored("organization.events", most + 3)]);
    let post = world.message("general", None, "room?", &[]);
    assert_eq!(world.run("prn-zoe", post.clone()), Err(reached));
    // Time lifts it, and whoever manages the organization does at once.
    let mut later = world.host.clone();
    let signed = world.sign(&caller("prn-zoe"), post.clone());
    let next = caller_when("prn-zoe", WINDOW_MS);
    assert!(later.run(&world.policy, &next, &signed).is_ok());
    world.limit("organization.events", LimitPlace::Organization, None);
    assert!(world.run("prn-zoe", post).is_ok());
}

/// What takes something away has a bound too, at twice as much: whoever wrote a
/// lot could otherwise take it all away at once, and everyone who watches would
/// read through that.
#[test]
fn what_takes_something_away_is_held_at_twice_as_much() {
    let mut world = harbor();
    for nth in 0..10 {
        world.post("prn-theo", "general", None, &format!("{nth}"), &[]);
    }
    // Everyone wrote more than they may by now, and two less than twice that.
    if world.host.log_head() % 2 == 1 {
        world.post("prn-theo", "general", None, "even", &[]);
    }
    let wrote = u32::try_from(world.host.log_head()).expect("a few");
    let most = (wrote + 2) / 2;
    world.host.apply(vec![stored("organization.events", most)]);
    let reached = limited("organization.events", Some(WINDOW_MS));
    let post = world.message("general", None, "no", &[]);
    assert_eq!(world.run("prn-zoe", post), Err(reached.clone()));
    let delete = |seq| Command::Delete {
        conversation: conversation("general"),
        seq,
        signed: None,
    };
    let moderate = |seq| Command::Moderate {
        conversation: conversation("general"),
        seq,
    };
    assert_eq!(world.run("prn-theo", delete(1)), Ok(Reply::Done));
    assert_eq!(world.run("prn-mina", moderate(2)), Ok(Reply::Done));
    let leave = Command::Leave {
        conversation: conversation("general"),
    };
    for (who, command) in [
        ("prn-theo", delete(3)),
        ("prn-mina", moderate(4)),
        ("prn-zoe", leave),
    ] {
        assert_eq!(world.run(who, command), Err(reached.clone()), "{who}");
    }
    assert_eq!(world.host.log_head(), u64::from(2 * most));
    // What makes nothing happen is not held: she sets a limit.
    let theo = LimitPlace::Principal {
        id: principal("prn-theo"),
    };
    world.limit("member.writes", theo, per_window(1));
}

/// Whoever floods an organization, or an owner's agents, keeps no owner from
/// taking someone out, or an invite back, or from letting in whom they invited.
#[test]
fn no_ceiling_keeps_an_owner_from_saying_who_is_in() {
    let mut team = Team::founded("mina");
    team.add("ada", "organization.owner");
    team.add("theo", "organization.member");
    team.add("zoe", "organization.member");
    team.channel("mina", "general", Visibility::Open);
    let open = team.invite("eve", "organization.member", &[]);
    let waits = team.invite("kim", "organization.member", &[]);
    team.ask_to_join(&waits);
    let comes = team.invite("lee", "organization.member", &["general"]);
    let challenge = team.ask_to_join(&comes);
    team.meet("mina", &comes, &challenge);
    let join = Command::Join {
        conversation: conversation("general"),
    };
    assert_eq!(team.run("zoe", &join), Ok(Reply::Done));
    let low = [stored("organization.events", 1), stored("member.writes", 1)];
    team.host.apply(low.to_vec());
    let nothing_more = Err(limited("member.writes", Some(WINDOW_MS)));
    assert_eq!(team.post("mina", "general", "hello"), nothing_more);
    let cancel = Command::CancelInvite {
        key: TestKeys::public(&open.invite_key),
    };
    for command in [cancel, team.refusal("kim"), team.removal("mina", "theo")] {
        assert!(team.run("mina", &command).is_ok(), "{command:?}");
    }
    // Coming into a channel is something that happened there.
    let logged = team.host.log_head();
    assert!(team.confirm("mina", "lee").is_empty());
    assert!(team.host.log_head() > logged);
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
    world.limit("member.agent_writes", mina, per_window(0));
    let post = world.message("general", None, "no more", &[]);
    assert!(world.as_agent("prn-mina", "lead", NOW, post).is_err());
    world.host.apply(vec![stored("member.writes", 0)]);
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

/// Nobody sets what everyone may write lower than it is. One member would come
/// to it alone, keep the others from writing, and learn how much they write.
#[test]
fn one_member_is_never_everyone() {
    let mut world = harbor();
    let mut set = |max, window_ms| {
        let command = Command::SetLimit {
            limit: LimitKind::new(ORGANIZATION_EVENTS.kind).expect("a limit"),
            place: LimitPlace::Organization,
            to: Some(Limit {
                max,
                window_ms: Some(window_ms),
            }),
        };
        world.run("prn-mina", command)
    };
    let least = ORGANIZATION_EVENTS.least;
    let too_low = Err(Refusal::InvalidLimit("too_low".into()));
    assert_eq!(set(least - 1, WINDOW_MS), too_low);
    // Over a day, one member would come to it alone.
    let too_long = Err(Refusal::InvalidLimit("window_out_of_range".into()));
    assert_eq!(set(least, WINDOW_MS + 1), too_long);
    assert_eq!(set(least, WINDOW_MS), Ok(Reply::Done));
    flood(&mut world, NOW);
    world.post("prn-zoe", "general", None, "still here", &[]);
}

/// Requests are not served in the order of their times. Two that take turns at
/// the edge of a window do not start the count over each time.
#[test]
fn the_edge_of_a_window_starts_no_count_over() {
    for (before, again) in [(1, false), (60_000, false), (60_001, true)] {
        let mut world = harbor();
        flood(&mut world, WINDOW_MS);
        let post = world.message("mine", None, "more", &[]);
        let done = world.run_at("prn-theo", WINDOW_MS - before, post);
        // Longer before, the clock was set back.
        assert_eq!(done.is_ok(), again, "{before} before");
    }
}

/// Someone who comes to one limit after another, or is denied again and again,
/// hides neither by the other.
#[test]
fn a_limit_and_a_denial_hide_each_other_nowhere() {
    let denied = |world: &World, before: usize| -> Vec<String> {
        let entries = world.host.audit()[before..].to_vec();
        let denied = entries.into_iter().filter_map(|entry| entry.record.denied);
        denied.map(String::from).collect()
    };
    let read = |nth: usize| Query::Timeline {
        conversation: conversation(&format!("c{nth:02}")),
        range: Range::Latest,
        limit: 1,
    };
    // He comes to a limit in many places, and is then denied once.
    let mut world = harbor();
    for nth in 0..30 {
        world.channel("prn-mina", &format!("c{nth:02}"), Visibility::Open);
    }
    world.channel("prn-mina", "c99", Visibility::Private);
    world.host.apply(vec![stored("member.changes", 0)]);
    let before = world.host.audit().len();
    for nth in 0..30 {
        let join = Command::Join {
            conversation: conversation(&format!("c{nth:02}")),
        };
        let reached = limited("member.changes", Some(WINDOW_MS));
        assert_eq!(world.run("prn-theo", join), Err(reached));
    }
    assert!(world.ask("prn-theo", read(99)).is_err());
    assert_eq!(
        denied(&world, before),
        ["limited_member_changes", "no_grant"]
    );
    // However many denials follow, as many are recorded as ever.
    for nth in 0..40 {
        assert!(world.ask("prn-theo", read(100 + nth)).is_err());
    }
    let found = denied(&world, before);
    assert_eq!(found.len(), MAX_DENIALS_RECORDED + 2);
    assert_eq!(found.last().expect("one"), "more_not_recorded");

    // He is denied as often as is recorded, and then comes to a limit.
    let mut world = harbor();
    for nth in 0..30 {
        world.channel("prn-mina", &format!("c{nth:02}"), Visibility::Private);
    }
    let before = world.host.audit().len();
    for nth in 0..30 {
        assert!(world.ask("prn-theo", read(nth)).is_err());
    }
    flood(&mut world, NOW);
    let found = denied(&world, before);
    assert_eq!(found.len(), MAX_DENIALS_RECORDED + 2);
    assert_eq!(found[MAX_DENIALS_RECORDED], "more_not_recorded");
    assert_eq!(found[MAX_DENIALS_RECORDED + 1], "limited_member_writes");
}
