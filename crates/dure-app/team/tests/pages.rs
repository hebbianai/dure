//! A host keeps the bound of a page itself (contract D0 9.5): it fills a page
//! only until the next item would pass it, and says that more follow.

mod support;

use dure_team::conversation::{MAX_BODY_BYTES, Range, Visibility};
use dure_team::host::{Answer, MAX_PAGE_BYTES, Query};
use dure_team::policy::MAX_PAGE;
use support::world::{World, conversation};

/// A channel with `count` messages as long as a message may be, and a reply to
/// the first as long, as often.
fn long_messages(count: u64) -> World {
    let mut world = World::harbor();
    world.without_hurry();
    world.channel("prn-mina", "general", Visibility::Open);
    let body = "word ".repeat(MAX_BODY_BYTES / 5);
    for _ in 0..count {
        world.post("prn-mina", "general", None, &body, &[]);
    }
    for _ in 0..count {
        world.post("prn-mina", "general", Some(1), &body, &[]);
    }
    world
}

/// The pages of a conversation from the newest back, as asked with as many as
/// a page may hold.
fn pages_back(world: &World) -> Vec<Vec<u64>> {
    let mut pages = Vec::new();
    let mut range = Range::Latest;
    loop {
        let query = Query::Timeline {
            conversation: conversation("general"),
            range,
            limit: MAX_PAGE,
        };
        let Ok(Answer::Messages(page)) = world.ask("prn-theo", query) else {
            panic!("a page");
        };
        let written = serde_json::to_vec(&page.messages).expect("written").len();
        assert!(written <= MAX_PAGE_BYTES, "{written}");
        let seqs: Vec<u64> = page.messages.iter().map(|message| message.seq).collect();
        range = Range::Before(*seqs.first().expect("one at least"));
        pages.push(seqs);
        if !page.more {
            return pages;
        }
    }
}

#[test]
fn long_messages_come_on_as_many_pages_as_they_need() {
    let count = 120;
    let world = long_messages(count);
    let general = || conversation("general");
    // The newest, and back from the oldest of each page.
    let back = pages_back(&world);
    assert!(back.len() > 1, "{back:?}");
    let mut seen: Vec<u64> = back.iter().rev().flatten().copied().collect();
    assert_eq!(seen, (1..=count).collect::<Vec<_>>());
    // Each page holds the newest of what is left.
    assert_eq!(back[0].last(), Some(&count));
    // On from the start, after the newest of each page.
    let mut after = 0;
    seen.clear();
    loop {
        let query = Query::Timeline {
            conversation: general(),
            range: Range::After(after),
            limit: MAX_PAGE,
        };
        let Ok(Answer::Messages(page)) = world.ask("prn-theo", query) else {
            panic!("a page");
        };
        seen.extend(page.messages.iter().map(|message| message.seq));
        after = *seen.last().expect("one at least");
        if !page.more {
            break;
        }
    }
    assert_eq!(seen, (1..=count).collect::<Vec<_>>());
    // A thread the same.
    let replies = Query::Thread {
        conversation: general(),
        root: 1,
        range: Range::Latest,
        limit: MAX_PAGE,
    };
    let Ok(Answer::Messages(page)) = world.ask("prn-theo", replies) else {
        panic!("a page of replies");
    };
    assert!(page.more && page.messages.len() < count as usize);
    let written = serde_json::to_vec(&page.messages).expect("written").len();
    assert!(written <= MAX_PAGE_BYTES);
}

#[test]
fn a_search_of_long_messages_holds_what_fits() {
    let count = 120;
    let world = long_messages(count);
    let mut before = None;
    let mut found = Vec::new();
    loop {
        let query = Query::Search {
            text: "word".to_string(),
            conversation: Some(conversation("general")),
            before,
            limit: MAX_PAGE,
        };
        let Ok(Answer::Found(hits)) = world.ask("prn-theo", query) else {
            panic!("hits");
        };
        let written = serde_json::to_vec(&hits.hits).expect("written").len();
        assert!(written <= MAX_PAGE_BYTES, "{written}");
        found.extend(hits.hits.iter().map(|hit| hit.id.clone()));
        match hits.next {
            Some(next) => before = Some(next),
            None => break,
        }
    }
    let mut unique = found.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), found.len());
    assert_eq!(found.len(), 2 * count as usize);
}
