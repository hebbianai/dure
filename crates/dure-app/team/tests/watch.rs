//! The organization's log and watching it: what happened, told to whoever
//! may see it at the moment it is told.

mod support;

use dure_team::conversation::Visibility;
use dure_team::frame::{Cursor, FromHost};
use dure_team::host::{
    Answer, CURSOR_LASTS_MS, Change, Command, CursorAt, CursorFor, Cursors, Event, Happened,
    HostFacts, MAX_PAGE_BYTES, MAX_PAGE_ITEMS, Query, Refusal, Reply, Watched,
};
use dure_team::id::{ClientId, DeviceId, OrgId, PrincipalKind};
use dure_team::identity::Membership;
use dure_team::identity::Signature;
use dure_team::memory::{LinkRefusal, PlainCursors};
use dure_team::policy::DenyReason;
use dure_team::principal::{PrincipalFacts, Standing};
use dure_team::resource::Scope;
use support::member::Team;
use support::world::{HARBOR, NOW, World, agent, caller, conversation, member_row, org, principal};

/// One event in a line, for a test to compare.
fn told(event: &Event) -> String {
    match event {
        Event::Conversation(found) => format!("conversation {}", found.id),
        Event::Posted(message) => {
            format!(
                "posted {} {} {:?}",
                message.conversation, message.seq, message.body
            )
        }
        Event::Edited(message) => {
            format!(
                "edited {} {} {:?}",
                message.conversation, message.seq, message.body
            )
        }
        Event::Deleted(message) => {
            format!(
                "deleted {} {} {:?}",
                message.conversation, message.seq, message.body
            )
        }
        Event::Reacted {
            conversation,
            seq,
            reactions,
        } => {
            let kinds: Vec<String> = reactions
                .iter()
                .map(|reaction| format!("{}x{}", reaction.emoji, reaction.by.len()))
                .collect();
            format!("reacted {conversation} {seq} [{}]", kinds.join(" "))
        }
        Event::Purged {
            conversation,
            through,
        } => format!("purged {conversation} through {through}"),
        Event::Entered {
            conversation,
            principal,
        } => format!("entered {conversation} {principal}"),
        Event::Left {
            conversation,
            principal,
        } => format!("left {conversation} {principal}"),
        Event::Members => "members".to_string(),
        Event::Unknown => "unknown".to_string(),
    }
}

fn all(world: &World, person: &str, after: u64) -> Vec<String> {
    world.told(person, after).iter().map(told).collect()
}

/// An open channel Theo joined, and a private one that is Mina's alone.
fn two_channels() -> World {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.channel("prn-mina", "plans", Visibility::Private);
    world.join("prn-theo", "general");
    world
}

#[test]
fn a_watcher_is_told_what_happened_where_it_may_read() {
    let mut world = two_channels();
    world.post("prn-theo", "general", None, "hello", &[]);
    world.post("prn-mina", "plans", None, "a plan", &[]);

    let in_general = [
        "conversation general",
        "entered general prn-mina",
        "entered general prn-theo",
        "posted general 1 \"hello\"",
    ];
    // Theo is in the open channel. Zoe and Vera only may read it: they are
    // told the same, and none of them anything of the private one.
    for person in ["prn-theo", "prn-zoe", "prn-vera"] {
        assert_eq!(all(&world, person, 0), in_general, "{person}");
    }
    assert_eq!(
        all(&world, "prn-mina", 0),
        [
            "conversation general",
            "entered general prn-mina",
            "conversation plans",
            "entered plans prn-mina",
            "entered general prn-theo",
            "posted general 1 \"hello\"",
            "posted plans 1 \"a plan\"",
        ]
    );

    // Whoever was told less goes on from the newest entry too.
    for person in ["prn-mina", "prn-theo"] {
        let watched = world.watch(person, 0, MAX_PAGE_ITEMS);
        let place = world.place(person, &watched.cursor);
        assert_eq!((place, watched.more, watched.gap), (Some(7), false, false));
    }
    // From there, nothing more until something happens.
    assert!(all(&world, "prn-theo", 7).is_empty());
    world.post("prn-theo", "general", None, "again", &[]);
    assert_eq!(all(&world, "prn-theo", 7), ["posted general 2 \"again\""]);
}

#[test]
fn an_event_is_the_record_as_it_is_when_it_is_sent() {
    let mut world = two_channels();
    let cursor = world.host.log_head();
    let seq = world.post("prn-mina", "general", None, "the code is 1234", &[]);
    // Whoever watches now is told what the message says now.
    assert_eq!(
        all(&world, "prn-theo", cursor),
        ["posted general 1 \"the code is 1234\""]
    );

    let edit = Command::Edit {
        conversation: conversation("general"),
        seq,
        body: "the code is 5678".to_string(),
        signed: None,
    };
    assert_eq!(world.run("prn-mina", edit), Ok(Reply::Done));
    assert_eq!(
        all(&world, "prn-zoe", cursor),
        [
            "posted general 1 \"the code is 5678\"",
            "edited general 1 \"the code is 5678\"",
        ]
    );

    let delete = Command::Delete {
        conversation: conversation("general"),
        seq,
        signed: None,
    };
    assert_eq!(world.run("prn-mina", delete), Ok(Reply::Done));
    // Whoever watches after the delete is told three things happened to a
    // message, and is never sent what it said.
    let late = world.told("prn-vera", cursor);
    let lines: Vec<String> = late.iter().map(told).collect();
    assert_eq!(
        lines,
        [
            "posted general 1 \"\"",
            "edited general 1 \"\"",
            "deleted general 1 \"\"",
        ]
    );
    let sent = format!("{late:?}");
    assert!(!sent.contains("1234") && !sent.contains("5678"), "{sent}");
}

#[test]
fn the_log_names_records_and_holds_no_text() {
    let mut world = two_channels();
    world.post("prn-mina", "plans", None, "nobody else reads this", &[]);

    let log = world.host.log();
    let numbers: Vec<u64> = log.iter().map(|entry| entry.seq).collect();
    assert_eq!(numbers, [1, 2, 3, 4, 5, 6]);
    let written = serde_json::to_string(log).expect("the log encodes");
    assert!(!written.contains("nobody else reads this"), "{written}");
    assert_eq!(
        log[5].happened,
        Happened::Posted {
            conversation: conversation("plans"),
            seq: 1,
        }
    );
    assert_eq!(log[5].at_ms, NOW);

    // Creating an open channel writes four rows: the creator's member row,
    // one that lets the organization's owners moderate where they are
    // members, and two for the organization's members and viewers. Only
    // the member row puts a principal in the conversation.
    assert_eq!(
        log[..2],
        [
            dure_team::host::LogEntry {
                seq: 1,
                at_ms: NOW,
                happened: Happened::Conversation {
                    conversation: conversation("general"),
                },
            },
            dure_team::host::LogEntry {
                seq: 2,
                at_ms: NOW,
                happened: Happened::Entered {
                    conversation: conversation("general"),
                    principal: principal("prn-mina"),
                },
            },
        ]
    );

    // What no reader of a conversation sees is not logged: a read mark, a
    // limit, an agent's registration, a delivery and its count.
    let lead = world.register("prn-mina", "lead", None);
    let mark = Command::MarkRead {
        conversation: conversation("plans"),
        seq: 1,
    };
    world.run("prn-mina", mark).expect("marked");
    world.limit(
        "agent.posts",
        dure_team::admission::LimitPlace::Organization,
        Some(dure_team::admission::Limit {
            max: 9,
            window_ms: Some(60_000),
        }),
    );
    assert_eq!(world.host.log().len(), 6);
    world.seat("prn-mina", "plans", &lead).expect("seated");
    world.post("prn-mina", "plans", None, "over to the lead", &[&lead]);
    let after: Vec<&Happened> = world.host.log()[6..]
        .iter()
        .map(|entry| &entry.happened)
        .collect();
    assert_eq!(
        after,
        [
            &Happened::Entered {
                conversation: conversation("plans"),
                principal: lead,
            },
            &Happened::Posted {
                conversation: conversation("plans"),
                seq: 2,
            },
        ]
    );
}

#[test]
fn a_reaction_is_told_as_the_message_s_reactions_are_when_it_is_sent() {
    let mut world = two_channels();
    world.post("prn-mina", "general", None, "shipped", &[]);
    world.post("prn-mina", "plans", None, "next", &[]);
    let cursor = world.host.log_head();
    let react = |id: &str, emoji: &str, on: bool| Command::React {
        conversation: conversation(id),
        seq: 1,
        emoji: emoji.to_string(),
        on,
    };
    world
        .run("prn-theo", react("general", "👍", true))
        .expect("given");
    world
        .run("prn-mina", react("general", "👍", true))
        .expect("given");
    world
        .run("prn-mina", react("plans", "🎉", true))
        .expect("given");

    // Each entry tells of the reactions as they are now, whichever of them
    // it was written for, and only to who reads the conversation.
    assert_eq!(
        all(&world, "prn-mina", cursor),
        [
            "reacted general 1 [👍x2]",
            "reacted general 1 [👍x2]",
            "reacted plans 1 [🎉x1]",
        ]
    );
    assert_eq!(
        all(&world, "prn-theo", cursor),
        ["reacted general 1 [👍x2]", "reacted general 1 [👍x2]"]
    );
    // The log names the message, and neither the reaction nor who gave it.
    let entry = world.host.log().last().expect("an entry");
    assert_eq!(
        entry.happened,
        Happened::Reacted {
            conversation: conversation("plans"),
            seq: 1,
        }
    );
    let written = serde_json::to_string(world.host.log()).expect("the log encodes");
    assert!(
        !written.contains('👍') && !written.contains('🎉'),
        "{written}"
    );

    // Taking one back is told the same way, and a message deleted since
    // has no reactions to tell of.
    world
        .run("prn-theo", react("general", "👍", false))
        .expect("taken back");
    assert_eq!(
        all(&world, "prn-theo", cursor),
        [
            "reacted general 1 [👍x1]",
            "reacted general 1 [👍x1]",
            "reacted general 1 [👍x1]",
        ]
    );
    let delete = Command::Delete {
        conversation: conversation("general"),
        seq: 1,
        signed: None,
    };
    world.run("prn-mina", delete).expect("deleted");
    assert_eq!(
        all(&world, "prn-theo", cursor),
        [
            "reacted general 1 []",
            "reacted general 1 []",
            "reacted general 1 []",
            "deleted general 1 \"\"",
        ]
    );
}

#[test]
fn someone_who_left_is_told_so_and_nothing_more() {
    let mut world = two_channels();
    world
        .host
        .policy_facts()
        .add_row(member_row("r-theo-plans", "prn-theo", "plans"));
    let cursor = world.host.log_head();

    world.post("prn-mina", "plans", None, "while Theo was in", &[]);
    let leave = Command::Leave {
        conversation: conversation("plans"),
    };
    assert_eq!(world.run("prn-theo", leave), Ok(Reply::Done));
    world.post("prn-mina", "plans", None, "after Theo left", &[]);

    // What was posted while Theo was a member is not sent to him now: an
    // event is decided when it is sent. He learns only that he left.
    assert_eq!(all(&world, "prn-theo", cursor), ["left plans prn-theo"]);
    assert_eq!(
        all(&world, "prn-mina", cursor),
        [
            "posted plans 1 \"while Theo was in\"",
            "left plans prn-theo",
            "posted plans 2 \"after Theo left\"",
        ]
    );
    // Someone who was never in is told nothing, not even that Theo left.
    assert!(all(&world, "prn-zoe", cursor).is_empty());
}

#[test]
fn an_owner_is_told_where_their_agent_is_seated_and_unseated() {
    let mut world = two_channels();
    world
        .host
        .policy_facts()
        .add_row(member_row("r-zoe-plans", "prn-zoe", "plans"));
    let lead = world.register("prn-mina", "lead", None);
    world.seat("prn-mina", "plans", &lead).expect("seated");
    // Mina leaves the private channel. Her agent's seat is still there.
    let leave = Command::Leave {
        conversation: conversation("plans"),
    };
    assert_eq!(world.run("prn-mina", leave), Ok(Reply::Done));
    let cursor = world.host.log_head();

    world.post("prn-zoe", "plans", None, "Mina reads this no more", &[]);
    let unseat = Command::UnseatAgent {
        conversation: conversation("plans"),
        agent: lead,
    };
    assert_eq!(world.run("prn-mina", unseat), Ok(Reply::Done));

    // Mina can no longer read the channel, and is still told that her own
    // agent left it: as the two ids, and nothing the channel holds.
    let lead = world.mina_home_principal("lead");
    assert_eq!(
        all(&world, "prn-mina", cursor),
        [format!("left plans {lead}")]
    );
    assert_eq!(
        all(&world, "prn-zoe", cursor),
        [
            "posted plans 1 \"Mina reads this no more\"".to_string(),
            format!("left plans {lead}"),
        ]
    );
    // It is about nobody else: Theo, who is not in the channel, is told
    // nothing.
    assert!(all(&world, "prn-theo", cursor).is_empty());
    // From the beginning, Mina is told of the private channel only what is
    // about her or her agent: who entered and left, and not the channel
    // itself or anything said in it.
    let about_plans: Vec<String> = all(&world, "prn-mina", 0)
        .into_iter()
        .filter(|line| line.contains(" plans"))
        .collect();
    assert_eq!(
        about_plans,
        [
            "entered plans prn-mina".to_string(),
            format!("entered plans {lead}"),
            "left plans prn-mina".to_string(),
            format!("left plans {lead}"),
        ]
    );
}

/// A page is so many events, and not so many entries of the log. What the
/// watcher may not see is passed over: no page is empty while more wait, and
/// more wait only when the watcher may see them.
#[test]
fn a_watcher_reads_a_page_of_events_at_a_time() {
    let mut world = two_channels();
    let from = world.host.log_head();
    for body in ["one", "two", "three", "four"] {
        world.post("prn-theo", "general", None, body, &[]);
        world.post("prn-mina", "plans", None, body, &[]);
        world.post("prn-mina", "plans", None, body, &[]);
    }
    let pages = |limit: usize| {
        let mut page = world.watch("prn-theo", from, limit);
        let mut pages = vec![page.events.len()];
        while page.more {
            page = world.watch_at("prn-theo", NOW, Some(page.cursor), limit);
            pages.push(page.events.len());
        }
        assert!(!page.gap);
        let end = world.place("prn-theo", &page.cursor);
        assert_eq!(end, Some(world.host.log_head()));
        pages
    };
    assert_eq!(pages(3), [3, 1]);
    // Nothing he may see comes after the fourth, so it ends there.
    assert_eq!(pages(2), [2, 2]);
    assert_eq!(pages(4), [4]);
    // A limit of nothing still reads one.
    assert_eq!(pages(0), [1, 1, 1, 1]);
    assert_eq!(pages(usize::MAX), [4]);

    for nth in 0..MAX_PAGE_ITEMS {
        world.post("prn-theo", "general", None, &format!("{nth}"), &[]);
    }
    let largest = world.watch("prn-theo", from, usize::MAX);
    assert_eq!((largest.events.len(), largest.more), (MAX_PAGE_ITEMS, true));
    assert_eq!(world.told("prn-theo", from).len(), MAX_PAGE_ITEMS + 4);
}

/// A gap says that a watcher was away for longer than a cursor lasts, and
/// nothing of what others did meanwhile.
#[test]
fn only_how_long_a_watcher_was_away_makes_a_gap() {
    const POSTS: usize = 1_500;
    let (mut world, quiet) = (two_channels(), two_channels());
    world.without_hurry();
    let cursor = world.watch_at("prn-theo", NOW, None, MAX_PAGE_ITEMS).cursor;
    for _ in 0..POSTS {
        world.post("prn-mina", "general", None, "busy", &[]);
    }
    let nine_minutes = NOW + 9 * 60 * 1_000;
    let oldest = NOW + CURSOR_LASTS_MS;
    for now_ms in [NOW, nine_minutes, oldest] {
        let (mut told, mut from) = (0, cursor.clone());
        loop {
            let page = world.watch_at("prn-theo", now_ms, Some(from), MAX_PAGE_ITEMS);
            assert!(!page.gap);
            told += page.events.len();
            from = page.cursor;
            if !page.more {
                break;
            }
        }
        assert_eq!(told, POSTS);
        let page = quiet.watch_at("prn-theo", now_ms, Some(cursor.clone()), MAX_PAGE_ITEMS);
        assert_eq!((page.gap, page.events.len(), page.more), (false, 0, false));
    }
    for world in [&world, &quiet] {
        let page = world.watch_at("prn-theo", oldest + 1, Some(cursor.clone()), 1);
        assert_eq!((page.gap, page.events.len(), page.more), (true, 0, false));
    }
}

/// A channel that is Theo's alone, and one that he is not in.
fn apart() -> World {
    let mut world = World::harbor();
    world.channel("prn-theo", "mine", Visibility::Private);
    world.channel("prn-mina", "plans", Visibility::Private);
    world
}

fn say(world: &mut World, who: &str, at_ms: i64, place: &str) {
    let post = world.message(place, None, "said", &[]);
    world.run_at(who, at_ms, post).expect("posted");
}

/// What a page tells besides where to go on.
fn seen(page: &Watched) -> (bool, Vec<String>, bool) {
    (page.gap, page.events.iter().map(told).collect(), page.more)
}

/// An event that waits for a watcher who reads on slowly goes at some time, and
/// with it what they go on from. That time is the same whether or not others
/// write, who make the host drop what is old.
#[test]
fn what_others_write_ends_no_cursor() {
    let minute = 60 * 1_000;
    let watched = |others: Option<i64>, asks: i64| {
        let mut world = apart();
        let first = world.watch_at("prn-theo", NOW, None, 1).cursor;
        say(&mut world, "prn-theo", NOW, "mine");
        say(&mut world, "prn-theo", NOW, "mine");
        let page = world.watch_at("prn-theo", NOW + 10 * minute, Some(first), 1);
        assert_eq!((page.gap, page.events.len(), page.more), (false, 1, true));
        if let Some(at_ms) = others {
            say(&mut world, "prn-mina", at_ms, "plans");
        }
        seen(&world.watch_at("prn-theo", asks, Some(page.cursor), 1))
    };
    for (asks, gap) in [
        (NOW + 10 * minute + 4_000, false),
        (NOW + 11 * minute, false),
        (NOW + 20 * minute, false),
        (NOW + 20 * minute + 1, true),
        (NOW + 40 * minute, true),
    ] {
        let alone = watched(None, asks);
        assert_eq!(alone.0, gap, "at {asks}");
        for others in [NOW + 10 * minute + 1, asks - 1, asks] {
            assert_eq!(watched(Some(others), asks), alone, "at {asks}, {others}");
        }
    }
}

/// Requests are not served in the order of their times. One from up to a minute
/// before another that was served finds what it goes on from as well, and what
/// was written from up to a minute later drops nothing.
#[test]
fn a_request_that_is_served_late_is_told_of_nobody_else() {
    let minute = 60 * 1_000;
    let watched = |others: &[i64], asks: i64| {
        let mut world = apart();
        let first = world.watch_at("prn-theo", NOW, None, 1).cursor;
        say(&mut world, "prn-theo", NOW, "mine");
        say(&mut world, "prn-theo", NOW, "mine");
        let page = world.watch_at("prn-theo", NOW + 10 * minute, Some(first), 1);
        for at_ms in others {
            say(&mut world, "prn-mina", *at_ms, "plans");
        }
        seen(&world.watch_at("prn-theo", asks, Some(page.cursor), 1))
    };
    // The last moment he may go on, and someone writes as late as that.
    let last = NOW + 20 * minute;
    let alone = watched(&[], last);
    assert!(!alone.0);
    assert_eq!(watched(&[last + minute], last), alone);

    // He writes, and then someone else from a minute before that. Everything
    // else is old by then, and his is not from a clock that was ahead.
    let later = NOW + 30 * minute;
    let watched = |others: &[i64]| {
        let mut world = apart();
        let cursor = world.watch_at("prn-theo", later, None, 1).cursor;
        say(&mut world, "prn-theo", later, "mine");
        for at_ms in others {
            say(&mut world, "prn-mina", *at_ms, "plans");
        }
        seen(&world.watch_at("prn-theo", later, Some(cursor), 1))
    };
    let alone = watched(&[]);
    assert!(!alone.0 && alone.1.len() == 1);
    assert_eq!(watched(&[later - minute]), alone);
}

/// Theo does the same at the same times in two organizations, and in one of them
/// others write where he is not. He is told the same, however much time passes,
/// and whichever of his cursors he goes on from.
#[test]
fn a_watcher_s_pages_are_the_same_whatever_others_write() {
    /// Numbers that look drawn at random and are the same for the same seed.
    struct Draw(u64);
    impl Draw {
        fn of<T: Copy>(&mut self, choices: &[T]) -> T {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            choices[(self.0 % choices.len() as u64) as usize]
        }
    }
    let script = |seed: u64, others: bool| {
        let mut draw = Draw(seed);
        let mut other = Draw(seed + 1);
        let mut world = apart();
        let (mut now_ms, mut cursors, mut pages) = (NOW, vec![None], Vec::new());
        for _ in 0..60 {
            now_ms += draw.of(&[0, 1, 1_000, 30_000, 120_000, 300_000]);
            for _ in 0..if others { other.of(&[0, 0, 1, 3]) } else { 0 } {
                say(&mut world, "prn-mina", now_ms, "plans");
            }
            if draw.of(&[true, false, false]) {
                for _ in 0..draw.of(&[1, 2, 4]) {
                    say(&mut world, "prn-theo", now_ms, "mine");
                }
                continue;
            }
            let back = draw.of(&[1, 1, 2, 3, 5]).min(cursors.len());
            let cursor = cursors[cursors.len() - back].clone();
            let page = world.watch_at("prn-theo", now_ms, cursor, draw.of(&[1, 2, 4]));
            pages.push(seen(&page));
            cursors.push(Some(page.cursor));
        }
        pages
    };
    let (mut gaps, mut told) = (0, 0);
    for seed in 1..=200 {
        let alone = script(seed, false);
        assert_eq!(script(seed, true), alone, "seed {seed}");
        gaps += alone.iter().filter(|(gap, ..)| *gap).count();
        told += alone.iter().filter(|(gap, ..)| !gap).count();
    }
    assert!(gaps > 500 && told > 500, "{gaps} gaps and {told} pages");
}

/// Whoever stays connected stays current, for as long as they are there and
/// whatever happens where they cannot read.
#[test]
fn a_watcher_who_stays_is_never_told_of_a_gap() {
    let mut world = apart();
    let mut cursor = world.watch_at("prn-theo", NOW, None, MAX_PAGE_ITEMS).cursor;
    for nth in 1..20 {
        let now_ms = NOW + nth * CURSOR_LASTS_MS;
        say(&mut world, "prn-mina", now_ms - 1, "plans");
        let page = world.watch_at("prn-theo", now_ms, Some(cursor), MAX_PAGE_ITEMS);
        assert_eq!(seen(&page), (false, Vec::new(), false), "{nth}");
        cursor = page.cursor;
        assert_eq!(
            world.place("prn-theo", &cursor),
            Some(world.host.log_head())
        );
    }
}

/// The clock was a year ahead for a moment. What was written then goes with the
/// rest once its time has come, and a cursor from then goes on nowhere.
#[test]
fn a_clock_that_was_ahead_keeps_nothing_for_long() {
    let mut world = apart();
    let year = 365 * 24 * 60 * 60 * 1_000;
    say(&mut world, "prn-mina", NOW + year, "plans");
    let ahead = world.watch_at("prn-theo", NOW + year, None, 1).cursor;
    assert!(world.watch_at("prn-theo", NOW, Some(ahead), 1).gap);
    let hour = 60 * 60 * 1_000;
    for nth in 1..5 {
        say(&mut world, "prn-mina", NOW + nth * hour, "plans");
    }
    assert_eq!(world.host.log().len(), 1);
    // A moment is nothing: requests are not served in the order of their times.
    let cursor = world.watch_at("prn-theo", NOW + 5 * hour, None, 1).cursor;
    let page = world.watch_at("prn-theo", NOW + 5 * hour - 60_000, Some(cursor.clone()), 1);
    assert!(!page.gap);
    let before = NOW + 5 * hour - 60_001;
    assert!(world.watch_at("prn-theo", before, Some(cursor), 1).gap);
}

/// Where a watcher has no cursor to go on from, it is told to read again what
/// it shows, and goes on from the newest entry.
#[test]
fn a_watcher_without_a_cursor_of_its_own_begins_at_the_newest_entry() {
    let mut world = two_channels();
    world.post("prn-mina", "general", None, "before", &[]);
    let newest = world.host.log_head();
    let text = String::from(world.cursor("prn-theo", 3, NOW));
    let changed = text.replacen('3', "2", 1);
    assert_ne!(text, changed);
    // Of the same person, on another device or on none, and elsewhere.
    let (harbor, cove) = (org(HARBOR), org("org-cove"));
    let (theo, phone) = (principal("prn-theo"), DeviceId::new("dev-phone").ok());
    let own = caller("prn-theo").device;
    let made_for = |organization: &OrgId, device: &Option<DeviceId>| {
        let watcher = CursorFor {
            organization,
            principal: &theo,
            device: device.as_ref(),
        };
        let at = CursorAt { seq: 3, at_ms: NOW };
        Some(PlainCursors.seal(&watcher, at))
    };
    assert_eq!(made_for(&harbor, &own), Cursor::new(text).ok());
    for cursor in [
        None,
        // Somebody else's, one nobody made, and one that was changed.
        Some(world.cursor("prn-mina", 3, NOW)),
        Some(Cursor::new("3").expect("a text")),
        Some(Cursor::new(changed).expect("a text")),
        made_for(&harbor, &phone),
        made_for(&harbor, &None),
        made_for(&cove, &own),
        // Of a log that began again.
        Some(world.cursor("prn-theo", newest + 1, NOW)),
        Some(world.cursor("prn-theo", u64::MAX, NOW)),
    ] {
        let page = world.watch_at("prn-theo", NOW, cursor.clone(), MAX_PAGE_ITEMS);
        let found = (page.gap, page.events.len(), page.more);
        assert_eq!(found, (true, 0, false), "{cursor:?}");
        assert_eq!(world.place("prn-theo", &page.cursor), Some(newest));
    }
    let page = world.watch_at("prn-theo", NOW, None, MAX_PAGE_ITEMS);
    world.post("prn-mina", "general", None, "after", &[]);
    let next = world.watch_at("prn-theo", NOW, Some(page.cursor), MAX_PAGE_ITEMS);
    let lines: Vec<String> = next.events.iter().map(told).collect();
    assert_eq!(lines, ["posted general 2 \"after\""]);

    // The host's clock was an hour ahead for a moment, and what was older is
    // no longer there. A watcher who would miss it is told.
    let from = world.host.log_head();
    let cursor = world.cursor("prn-theo", from, NOW);
    let mut say = |text: &str| world.message("general", None, text, &[]);
    let (lost, late) = (say("lost"), say("late"));
    world.run_at("prn-mina", NOW, lost).expect("posted");
    let behind = world.cursor("prn-theo", from + 1, NOW);
    let ahead = NOW + 60 * 60 * 1_000;
    world.run_at("prn-mina", ahead, late).expect("posted");
    assert!(world.watch_at("prn-theo", NOW, Some(cursor), 5).gap);
    let page = world.watch_at("prn-theo", NOW, Some(behind), 5);
    assert_eq!((page.gap, page.events.len()), (false, 1));
}

/// Two members write to each other a hundred times. A third watches, and what
/// they are sent is the same as when nobody did, to the byte.
#[test]
fn a_watch_shows_nothing_of_what_the_watcher_may_not_see() {
    /// The pages of everything after `cursor`. The host in memory and the
    /// world count their ids, so a message's are left out. Others draw them.
    fn pages(world: &World, cursor: Option<Cursor>, limit: usize) -> Vec<(Watched, usize)> {
        let mut pages = Vec::new();
        let mut cursor = cursor;
        loop {
            let mut page = world.watch_at("prn-theo", NOW, cursor, limit);
            for event in &mut page.events {
                if let Event::Posted(message) = event {
                    message.id = conversation("msg");
                    message.client_id = ClientId::new("c").expect("an id");
                    // It covers the client id.
                    let signed = message.signed.as_mut().expect("a person's");
                    signed.signature.value = Signature::new([0; 64]);
                }
            }
            cursor = Some(page.cursor.clone());
            let more = page.more;
            let written = serde_json::to_vec(&page).expect("a page");
            // The cursors are the host's to read, and differ.
            page.cursor = Cursor::new("a cursor").expect("a text");
            pages.push((page, written.len()));
            if !more {
                return pages;
            }
        }
    }
    let watched = |private: usize| {
        let mut world = two_channels();
        world.join("prn-zoe", "general");
        let dm = Command::OpenDm {
            with: principal("prn-zoe"),
            via: Some(conversation("general")),
        };
        let Ok(Reply::Conversation { id: dm }) = world.run("prn-mina", dm) else {
            panic!("a conversation of two");
        };
        let first = world.watch_at("prn-theo", NOW, None, MAX_PAGE_ITEMS);
        let found = (first.gap, first.events.len(), first.more);
        let write = |world: &mut World, times: usize| {
            for nth in 0..times {
                let who = ["prn-mina", "prn-zoe"][nth % 2];
                world.post(who, dm.as_str(), None, "between us", &[]);
            }
        };
        write(&mut world, private);
        let quiet = pages(&world, Some(first.cursor.clone()), MAX_PAGE_ITEMS);
        for nth in 0..60 {
            world.post("prn-mina", "general", None, &format!("{nth}"), &[]);
            write(&mut world, private / 50);
        }
        let sizes = [1, 7, 30, MAX_PAGE_ITEMS];
        let told = sizes.map(|limit| pages(&world, Some(first.cursor.clone()), limit));
        (found, quiet, told)
    };
    let (found, quiet, told) = watched(0);
    assert_eq!(quiet.len(), 1);
    assert_eq!(told.each_ref().map(Vec::len), [60, 9, 2, 2]);
    assert_eq!(watched(100), (found, quiet, told));
}

/// A page ends before the event that would make it too long to send, and goes
/// on there. Only an event too long by itself is refused.
#[test]
fn a_page_holds_as_many_events_as_can_be_sent() {
    let mut world = two_channels();
    let from = world.host.log_head();
    // Each is written in twice its length.
    let long = "\"".repeat(16 * 1024);
    for _ in 0..MAX_PAGE_ITEMS {
        world.post("prn-mina", "general", None, &long, &[]);
    }
    let one = serde_json::to_vec(&world.told("prn-theo", from)[0]).expect("an event");
    let mut page = world.watch("prn-theo", from, MAX_PAGE_ITEMS);
    let mut told = 0;
    loop {
        told += page.events.len();
        let more = page.more;
        let cursor = page.cursor.clone();
        let events = serde_json::to_vec(&page.events).expect("events").len();
        let frame = FromHost::<_, ()>::Watched { document: page };
        assert!(serde_json::to_vec(&frame).expect("a frame").len() < 1024 * 1024);
        // It was filled as far as whole events go.
        assert!(!more || events + one.len() + 8 > MAX_PAGE_BYTES);
        if !more {
            break;
        }
        page = world.watch_at("prn-theo", NOW, Some(cursor), MAX_PAGE_ITEMS);
    }
    assert_eq!(told, MAX_PAGE_ITEMS);

    // No command writes as much. A store that has it says so, and the watcher
    // gets what came before.
    let from = world.host.log_head();
    let before = world.post("prn-mina", "general", None, "before", &[]);
    let huge = world.post("prn-mina", "general", None, "huge", &[]);
    world.host.apply(vec![Change::EditMessage {
        conversation: conversation("general"),
        seq: huge,
        body: "x".repeat(1024 * 1024),
        edited_at_ms: NOW,
        signed: None,
    }]);
    let page = world.watch("prn-theo", from, MAX_PAGE_ITEMS);
    assert_eq!((page.events.len(), page.more), (1, true));
    assert!(matches!(&page.events[0], Event::Posted(message) if message.seq == before));
    let query = Query::Watch {
        cursor: Some(page.cursor),
        limit: MAX_PAGE_ITEMS,
    };
    assert_eq!(world.ask("prn-theo", query), Err(Refusal::TooLarge));
}

#[test]
fn only_who_has_a_place_in_the_organization_watches_it() {
    let mut world = two_channels();
    let query = Query::Watch {
        cursor: None,
        limit: 50,
    };

    // Someone the organization does not know.
    assert_eq!(
        world.ask("prn-stranger", query.clone()),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
    // An agent has seats, and no place in the organization of its own: its
    // backend watches as its person.
    let lead = world.register("prn-mina", "lead", None);
    world.seat("prn-mina", "general", &lead).expect("seated");
    assert_eq!(
        world
            .link("prn-mina")
            .ask_as_agent(&agent("lead"), &query, NOW),
        Err(LinkRefusal::Host(Refusal::Denied(DenyReason::NoGrant)))
    );
    // Someone removed from the organization.
    world.host.policy_facts().add_principal(
        principal("prn-theo"),
        PrincipalFacts {
            scope: Scope::Organization(org(HARBOR)),
            kind: PrincipalKind::new("person").expect("valid"),
            standing: Standing::Removed,
            owner: None,
            expires_at_ms: None,
        },
    );
    assert_eq!(
        world.ask("prn-theo", query),
        Err(Refusal::Denied(DenyReason::Standing))
    );
}

/// Who came, who went and who holds which role is told by the membership log
/// alone (D0 9.3). The watch says that the log has more, once in a page however
/// much, and names nobody; whoever watches asks for the entries and checks
/// them.
#[test]
fn the_watch_tells_that_the_membership_log_has_more_and_nothing_of_it() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    let start = team.watch("theo", None);
    assert!(start.gap);
    let head = team.host.head();
    team.add("zoe", "organization.member");
    team.add("ada", "organization.viewer");
    let page = team.watch("theo", Some(start.cursor));
    assert_eq!(page.events, [Event::Members]);
    let told = serde_json::to_value(&page.events[0]).expect("an event");
    assert_eq!(told, serde_json::json!({"event": "members"}));
    // What the log says of them, Theo reads there.
    let after = Query::Members {
        after: head.seq,
        superseded_after: 0,
        limit: 10,
    };
    let Ok(Answer::Members(members)) = team.ask("theo", &after) else {
        panic!("Theo reads the log");
    };
    assert_eq!(members.entries.len(), 2);
    // Someone who goes is told of the same way, and nothing else is.
    team.remove("mina", "zoe");
    let gone = team.watch("theo", Some(page.cursor));
    assert_eq!(gone.events, [Event::Members]);
    let leaving = team.leaving("ada");
    assert_eq!(team.run("ada", &leaving), Ok(Reply::Done));
    assert_eq!(
        team.watch("theo", Some(gone.cursor)).events,
        [Event::Members]
    );
}
