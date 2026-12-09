//! The organization's log and watching it: what happened, told to whoever
//! may see it at the moment it is told.

mod support;

use dure_team::conversation::Visibility;
use dure_team::host::{
    Answer, Command, Event, Happened, MAX_BEHIND, Query, Refusal, Reply, Watched,
};
use dure_team::id::PrincipalKind;
use dure_team::memory::LinkRefusal;
use dure_team::policy::DenyReason;
use dure_team::principal::{PrincipalFacts, Standing};
use dure_team::resource::Scope;
use support::world::{HARBOR, NOW, World, agent, conversation, member_row, org, principal};

fn watch(world: &World, person: &str, after: u64, limit: usize) -> Watched {
    match world.ask(person, Query::Watch { after, limit }) {
        Ok(Answer::Watched(watched)) => watched,
        other => panic!("{person} watches: {other:?}"),
    }
}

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
        Event::Unknown => "unknown".to_string(),
    }
}

fn all(world: &World, person: &str, after: u64) -> Vec<String> {
    let watched = watch(world, person, after, 200);
    assert!(!watched.more);
    watched
        .events
        .iter()
        .map(|sent| told(&sent.event))
        .collect()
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

    // Each event carries its entry's number, ascending, and the cursor to
    // continue from is the newest entry read: also for whoever was told
    // less.
    let mina = watch(&world, "prn-mina", 0, 200);
    let numbers: Vec<u64> = mina.events.iter().map(|sent| sent.seq).collect();
    assert_eq!(numbers, [1, 2, 3, 4, 5, 6, 7]);
    for person in ["prn-mina", "prn-theo"] {
        let watched = watch(&world, person, 0, 200);
        assert_eq!((watched.next, watched.more, watched.gap), (7, false, false));
    }
    // From there, nothing more until something happens.
    assert!(all(&world, "prn-theo", 7).is_empty());
    world.post("prn-theo", "general", None, "again", &[]);
    assert_eq!(all(&world, "prn-theo", 7), ["posted general 2 \"again\""]);
}

#[test]
fn an_event_is_the_record_as_it_is_when_it_is_sent() {
    let mut world = two_channels();
    let cursor = watch(&world, "prn-theo", 0, 200).next;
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
    let late = watch(&world, "prn-vera", cursor, 200);
    let lines: Vec<String> = late.events.iter().map(|sent| told(&sent.event)).collect();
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
    let cursor = watch(&world, "prn-mina", 0, 200).next;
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
    let cursor = watch(&world, "prn-theo", 0, 200).next;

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
    let cursor = watch(&world, "prn-mina", 0, 200).next;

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

#[test]
fn a_watcher_reads_the_log_a_page_at_a_time() {
    let mut world = two_channels();
    for body in ["one", "two", "three"] {
        world.post("prn-theo", "general", None, body, &[]);
        world.post("prn-mina", "plans", None, body, &[]);
    }
    let whole = all(&world, "prn-theo", 0);

    // A page is so many entries of the log, not so many events: one may
    // tell a watcher less than its limit, or nothing, and still have more.
    let mut cursor = 0;
    let mut paged = Vec::new();
    let mut pages = 0;
    loop {
        let page = watch(&world, "prn-theo", cursor, 2);
        assert!(page.events.len() <= 2);
        assert!(page.next > cursor);
        paged.extend(page.events.iter().map(|sent| told(&sent.event)));
        cursor = page.next;
        pages += 1;
        if !page.more {
            break;
        }
    }
    assert_eq!(paged, whole);
    // Eleven entries, two at a time.
    assert_eq!((cursor, pages), (11, 6));
    // A limit of nothing still reads one entry, and a page is never larger
    // than the largest.
    assert_eq!(watch(&world, "prn-theo", 0, 0).next, 1);
    assert_eq!(watch(&world, "prn-theo", 0, usize::MAX).next, 11);
}

#[test]
fn a_watcher_too_far_behind_continues_near_the_newest_and_is_told_so() {
    let mut world = two_channels();
    let behind = usize::try_from(MAX_BEHIND).expect("fits");
    for _ in 0..behind + 5 {
        world.post("prn-theo", "general", None, "busy", &[]);
    }
    let head = world.host.log().last().expect("entries").seq;
    assert_eq!(head, MAX_BEHIND + 10);

    // From the beginning: the entries before the last so many are passed
    // over, and the watcher is told to read again what it shows.
    let mut cursor = 0;
    let mut entries = 0;
    let mut first = None;
    loop {
        let page = watch(&world, "prn-theo", cursor, 200);
        assert!(
            page.gap == (cursor == 0),
            "a gap only on the page that jumped"
        );
        first = first.or(page.events.first().map(|sent| sent.seq));
        entries += page.next - cursor.max(head - MAX_BEHIND);
        // A page that says more follow goes somewhere.
        assert!(page.next > cursor || !page.more);
        cursor = page.next;
        if !page.more {
            break;
        }
    }
    assert_eq!(first, Some(head - MAX_BEHIND + 1));
    assert_eq!((cursor, entries), (head, MAX_BEHIND));

    // Exactly as far behind as may be is whole; one entry further is not.
    let edge = watch(&world, "prn-theo", head - MAX_BEHIND, 200);
    assert!(!edge.gap);
    assert_eq!(edge.events[0].seq, head - MAX_BEHIND + 1);
    let past = watch(&world, "prn-theo", head - MAX_BEHIND - 1, 200);
    assert!(past.gap);
    assert_eq!(past.events[0].seq, head - MAX_BEHIND + 1);

    // A cursor past the newest entry is of a log that began again: the
    // watcher reads everything again, from the newest entry on.
    let ahead = watch(&world, "prn-theo", head + 5, 200);
    assert_eq!(
        (ahead.gap, ahead.events.len(), ahead.next, ahead.more),
        (true, 0, head, false)
    );
    let current = watch(&world, "prn-theo", head, 200);
    assert_eq!(
        (current.gap, current.events.len(), current.next),
        (false, 0, head)
    );
}

#[test]
fn only_who_has_a_place_in_the_organization_watches_it() {
    let mut world = two_channels();
    let query = Query::Watch {
        after: 0,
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
