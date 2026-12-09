//! Search: what is found, by whom, and how its pages follow one another.

mod support;

use dure_team::admission::{Limit, LimitPlace};
use dure_team::conversation::Visibility;
use dure_team::host::{
    Answer, Command, Hits, MAX_SEARCH_BYTES, MAX_SEARCHED, Query, Refusal, SearchCursor,
};
use dure_team::id::RelationId;
use dure_team::memory::LinkRefusal;
use dure_team::policy::{DenyReason, MAX_PAGE};
use support::world::{NOW, World, agent, caller, conversation, member_row};

fn search(text: &str, id: Option<&str>, before: Option<SearchCursor>, limit: usize) -> Query {
    Query::Search {
        text: text.to_string(),
        conversation: id.map(conversation),
        before,
        limit,
    }
}

fn found(world: &World, person: &str, query: Query) -> Hits {
    match world.ask(person, query) {
        Ok(Answer::Found(hits)) => hits,
        other => panic!("{person} searches: {other:?}"),
    }
}

/// Where each hit is, in a line.
fn places(hits: &Hits) -> Vec<String> {
    hits.hits
        .iter()
        .map(|hit| format!("{} {}", hit.conversation, hit.seq))
        .collect()
}

/// Everything `person` finds for `text`, wherever they read.
fn everywhere(world: &World, person: &str, text: &str) -> Vec<String> {
    let hits = found(world, person, search(text, None, None, 50));
    assert!(hits.complete && hits.next.is_none());
    places(&hits)
}

/// An open channel Mina made and Theo joined, a second one like it, and a
/// private one of Mina's that Theo was added to. Each message is written a
/// second after the one before.
fn spoken() -> World {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.channel("prn-mina", "side", Visibility::Open);
    world.channel("prn-mina", "plans", Visibility::Private);
    world.join("prn-theo", "general");
    world
        .host
        .policy_facts()
        .add_row(member_row("r-theo-plans", "prn-theo", "plans"));
    let said = [
        ("prn-mina", "general", "The release plan is ready"),
        ("prn-theo", "general", "which plan?"),
        ("prn-mina", "plans", "the secret plan"),
        ("prn-mina", "side", "lunch plan"),
        ("prn-mina", "general", "nothing to see"),
    ];
    for (nth, (person, channel, body)) in said.into_iter().enumerate() {
        let message = world.message(channel, None, body, &[]);
        let at = NOW + 1_000 * nth as i64;
        world.run_at(person, at, message).expect("posted");
    }
    world
}

#[test]
fn a_search_finds_what_its_asker_may_read_newest_first() {
    let mut world = spoken();
    // Mina and Theo read all three conversations.
    let all = ["side 1", "plans 1", "general 2", "general 1"];
    assert_eq!(everywhere(&world, "prn-mina", "plan"), all);
    assert_eq!(everywhere(&world, "prn-theo", "plan"), all);
    // Zoe and Vera read the open ones, and find nothing of the private
    // one, whatever they search for.
    let open = ["side 1", "general 2", "general 1"];
    assert_eq!(everywhere(&world, "prn-zoe", "plan"), open);
    assert_eq!(everywhere(&world, "prn-vera", "plan"), open);
    assert!(everywhere(&world, "prn-zoe", "secret").is_empty());

    // Every word is looked for, in any case, anywhere in the text.
    assert_eq!(
        everywhere(&world, "prn-mina", "PLAN release"),
        ["general 1"]
    );
    assert!(everywhere(&world, "prn-mina", "plan tomorrow").is_empty());

    // A hit is the message as it is now: an edited one is found by what it
    // says now, and a deleted one is not found.
    let edit = Command::Edit {
        conversation: conversation("general"),
        seq: 2,
        body: "which one?".to_string(),
        signed: None,
    };
    world.run("prn-theo", edit).expect("edited");
    let delete = Command::Delete {
        conversation: conversation("side"),
        seq: 1,
        signed: None,
    };
    world.run("prn-mina", delete).expect("deleted");
    assert_eq!(
        everywhere(&world, "prn-mina", "plan"),
        ["plans 1", "general 1"]
    );
    assert_eq!(everywhere(&world, "prn-mina", "which one"), ["general 2"]);

    // Whoever lost their place finds nothing more there.
    let row = RelationId::new("r-theo-plans").expect("valid");
    world.host.policy_facts().remove_row(&row);
    assert_eq!(everywhere(&world, "prn-theo", "plan"), ["general 1"]);
}

#[test]
fn a_search_of_one_conversation_needs_its_asker_to_read_it() {
    let world = spoken();
    let within = |person: &str, id: &str| world.ask(person, search("plan", Some(id), None, 50));
    match within("prn-zoe", "general") {
        Ok(Answer::Found(hits)) => {
            assert_eq!(places(&hits), ["general 2", "general 1"]);
            assert!(hits.complete);
        }
        other => panic!("found: {other:?}"),
    }
    match within("prn-theo", "plans") {
        Ok(Answer::Found(hits)) => assert_eq!(places(&hits), ["plans 1"]),
        other => panic!("found: {other:?}"),
    }
    // Zoe is not in the private channel, and a conversation that does not
    // exist is refused the same way.
    for id in ["plans", "nowhere"] {
        assert_eq!(
            within("prn-zoe", id),
            Err(Refusal::Denied(DenyReason::NoGrant)),
            "{id}"
        );
    }
    // Someone who is nobody in Harbor reads no conversation there: a
    // search of everything they read finds nothing, as their list of
    // conversations is empty, and one of a conversation is refused.
    let stranger = caller("prn-ines");
    assert_eq!(
        world
            .host
            .ask(&world.policy, &stranger, &search("plan", None, None, 50)),
        Ok(Answer::Found(Hits {
            hits: Vec::new(),
            next: None,
            complete: true,
        }))
    );
    assert_eq!(
        world.host.ask(
            &world.policy,
            &stranger,
            &search("plan", Some("general"), None, 50)
        ),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
}

#[test]
fn hits_come_in_pages_that_follow_one_another() {
    let mut world = spoken();
    // Two more written at the same moment, in two conversations: the order
    // of hits is still one order.
    for channel in ["general", "side"] {
        let message = world.message(channel, None, "one more plan", &[]);
        world
            .run_at("prn-mina", NOW + 9_000, message)
            .expect("posted");
    }
    let whole = everywhere(&world, "prn-mina", "plan");
    assert_eq!(
        whole,
        [
            "side 2",
            "general 4",
            "side 1",
            "plans 1",
            "general 2",
            "general 1"
        ]
    );

    let mut paged = Vec::new();
    let mut before = None;
    let mut pages = 0;
    loop {
        let hits = found(&world, "prn-mina", search("plan", None, before, 4));
        pages += 1;
        // Pages that never end are a failure, not a test that never ends.
        assert!(pages <= 10, "a search that goes on forever");
        paged.extend(places(&hits));
        match hits.next {
            Some(next) => {
                // A page that has a next is full, and ends where the next
                // begins.
                assert_eq!(hits.hits.len(), 4);
                assert_eq!(Some(&next), hits.hits.last().map(SearchCursor::of).as_ref());
                before = Some(next);
            }
            None => break,
        }
    }
    assert_eq!((pages, paged), (2, whole.clone()));
    // A page of exactly what is left has no next, and a limit of none is a
    // limit of one.
    let exact = found(&world, "prn-mina", search("plan", None, None, 6));
    assert_eq!((exact.hits.len(), exact.next), (6, None));
    let one = found(&world, "prn-mina", search("plan", None, None, 0));
    assert_eq!(places(&one), ["side 2"]);
    assert!(one.next.is_some());
}

#[test]
fn a_page_of_hits_holds_only_so_many() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    for nth in 0..=MAX_PAGE {
        world.post("prn-mina", "general", None, &format!("plan {nth}"), &[]);
    }
    // One more matches than a page holds, however many are asked for.
    let hits = found(&world, "prn-mina", search("plan", None, None, usize::MAX));
    assert_eq!(hits.hits.len(), MAX_PAGE);
    assert!(hits.next.is_some());
    let rest = found(
        &world,
        "prn-mina",
        search("plan", None, hits.next, usize::MAX),
    );
    assert_eq!(
        (places(&rest), rest.next),
        (vec!["general 1".to_string()], None)
    );
}

#[test]
fn a_search_is_for_one_line_of_text() {
    let world = spoken();
    let longest = "p".repeat(MAX_SEARCH_BYTES);
    assert!(
        world
            .ask("prn-mina", search(&longest, None, None, 5))
            .is_ok()
    );
    let too_long = "p".repeat(MAX_SEARCH_BYTES + 1);
    for (text, why) in [
        ("", "empty"),
        ("   ", "empty"),
        (too_long.as_str(), "too_long"),
        ("two\nlines", "not_one_line"),
        ("bell\u{7}", "control_character"),
    ] {
        assert_eq!(
            world.ask("prn-mina", search(text, None, None, 5)),
            Err(Refusal::InvalidSearch(why.into())),
            "{text:?}"
        );
    }
}

#[test]
fn an_agent_finds_only_where_it_is_seated() {
    let mut world = spoken();
    let bot = world.register("prn-theo", "bot", None);
    world.seat("prn-theo", "general", &bot).expect("seated");
    // Theo reads the private channel and the other open one. His bot is
    // seated in neither.
    let asked =
        world
            .link("prn-theo")
            .ask_as_agent(&agent("bot"), &search("plan", None, None, 50), NOW);
    match asked {
        Ok(Answer::Found(hits)) => assert_eq!(places(&hits), ["general 2", "general 1"]),
        other => panic!("found: {other:?}"),
    }
    let within = world.link("prn-theo").ask_as_agent(
        &agent("bot"),
        &search("plan", Some("plans"), None, 50),
        NOW,
    );
    assert_eq!(
        within,
        Err(LinkRefusal::Host(Refusal::Denied(DenyReason::NoGrant)))
    );
}

/// An agent that works for someone finds no more than they may read.
#[test]
fn an_agent_finds_for_whoever_asked_it_only_what_they_read() {
    let mut world = spoken();
    let bot = world.register("prn-theo", "bot", None);
    for place in ["general", "plans"] {
        world.seat("prn-theo", place, &bot).expect("seated");
    }
    let asks = |world: &mut World, id: Option<&str>| {
        let query = search("plan", id, None, 50);
        let found = world
            .link("prn-theo")
            .ask_as_agent(&agent("bot"), &query, NOW);
        match found {
            Ok(Answer::Found(hits)) => Ok(places(&hits)),
            Err(refusal) => Err(refusal),
            other => panic!("found: {other:?}"),
        }
    };
    let alone = asks(&mut world, None).expect("found");
    assert!(alone.iter().any(|place| place.starts_with("plans ")));
    // Zoe asks it, who is not in the private channel.
    world.join("prn-zoe", "general");
    world.post("prn-zoe", "general", None, "bot, search", &[&bot]);
    assert_eq!(world.link("prn-theo").deliver(NOW).len(), 1);
    let for_zoe = asks(&mut world, None).expect("found");
    assert!(!for_zoe.is_empty());
    assert!(for_zoe.iter().all(|place| place.starts_with("general ")));
    assert_eq!(
        asks(&mut world, Some("plans")),
        Err(LinkRefusal::Host(Refusal::Denied(DenyReason::Requester)))
    );
}

/// Making this many channels in one go is more than one person changes in a
/// while, unless the organization says otherwise.
fn many_changes(world: &mut World) {
    world.limit(
        "member.changes",
        LimitPlace::Organization,
        Some(Limit {
            max: 10_000,
            window_ms: Some(60_000),
        }),
    );
}

/// As many as one search covers are all of them, unless there is one more.
#[test]
fn a_search_is_complete_when_it_covers_all_its_asker_reads() {
    let mut world = World::harbor();
    many_changes(&mut world);
    // One they do not read, so the pages are not full.
    world.channel("prn-mina", "a-private", Visibility::Private);
    let ran_out = dure_team::policy::RelationRow {
        condition: dure_team::policy::Condition {
            expires_at_ms: Some(NOW),
            ..dure_team::policy::Condition::default()
        },
        ..member_row("r-zoe-a", "prn-zoe", "a-private")
    };
    world.host.policy_facts().add_row(ran_out);
    for nth in 1..MAX_SEARCHED {
        world.channel("prn-mina", &format!("c{nth:04}"), Visibility::Open);
    }
    let last = format!("c{:04}", MAX_SEARCHED + 1);
    for (more, complete, hits) in [
        (format!("c{MAX_SEARCHED:04}"), true, 0),
        (last.clone(), false, 0),
    ] {
        world.channel("prn-mina", &more, Visibility::Open);
        if more == last {
            world.post("prn-mina", &last, None, "the plan", &[]);
        }
        let found = found(&world, "prn-zoe", search("plan", None, None, 50));
        assert_eq!(
            (found.complete, found.hits.len()),
            (complete, hits),
            "{more}"
        );
    }
}

#[test]
fn whoever_reads_more_conversations_than_one_search_covers_is_told() {
    let mut world = World::harbor();
    many_changes(&mut world);
    // One more open channel than a search covers, in id order. Only the
    // last one, which the search does not reach, says the word.
    for nth in 0..=MAX_SEARCHED {
        world.channel("prn-mina", &format!("c{nth:04}"), Visibility::Open);
    }
    let last = format!("c{MAX_SEARCHED:04}");
    world.post("prn-mina", &last, None, "the plan", &[]);
    // The first and the last that it does reach say it too.
    world.post("prn-mina", "c0000", None, "a plan too", &[]);
    let reached = format!("c{:04}", MAX_SEARCHED - 1);
    world.post("prn-mina", &reached, None, "and a plan here", &[]);

    let hits = found(&world, "prn-zoe", search("plan", None, None, 50));
    assert!(!hits.complete);
    assert_eq!(
        places(&hits),
        [format!("{reached} 1"), "c0000 1".to_string()]
    );
    // Narrowed to one conversation, a search is complete.
    let narrowed = found(&world, "prn-zoe", search("plan", Some(&last), None, 50));
    assert!(narrowed.complete);
    assert_eq!(places(&narrowed), [format!("{last} 1")]);

    // What one search covers is counted in conversations its asker reads,
    // not in conversations it passes over. Theo's bot is seated in that
    // last channel only. Every other channel carries a row too, and none
    // of them is the bot's to read: it finds what was said in its own.
    world.join("prn-theo", &last);
    let bot = world.register("prn-theo", "bot", None);
    world.seat("prn-theo", &last, &bot).expect("seated");
    let asked =
        world
            .link("prn-theo")
            .ask_as_agent(&agent("bot"), &search("plan", None, None, 50), NOW);
    match asked {
        Ok(Answer::Found(hits)) => {
            assert_eq!(places(&hits), [format!("{last} 1")]);
            assert!(hits.complete);
        }
        other => panic!("found: {other:?}"),
    }
}
