//! A host keeps the bound of a page itself (contract D0 9.5): it fills a page
//! only until the next item would pass it, and says that more follow.

mod support;

use dure_team::conversation::{MAX_BODY_BYTES, Range, Visibility};
use dure_team::host::{Answer, MAX_PAGE_BYTES, MAX_PAGE_ITEMS, Query};
use dure_team::policy::MAX_PAGE;
use support::member::Team;
use support::world::{World, conversation};

/// A channel with `count` messages as long as a message may be, and a reply to
/// the first as long, as often. Each is written in twice its length, so that
/// fewer than a page's fifty fill its bytes.
fn long_messages(count: u64) -> World {
    let mut world = World::harbor();
    world.without_hurry();
    world.channel("prn-mina", "general", Visibility::Open);
    let body = format!("word {}", "\"".repeat(MAX_BODY_BYTES - 5));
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
    // A conversation's messages with their replies, from the newest back and
    // on from the start: every one once, each page within its bytes.
    let every = |range| Query::Messages {
        conversation: general(),
        range,
        limit: MAX_PAGE,
    };
    let mut back = Vec::new();
    let mut range = Range::Latest;
    loop {
        let Ok(Answer::Messages(page)) = world.ask("prn-theo", every(range)) else {
            panic!("a page of messages and replies");
        };
        let written = serde_json::to_vec(&page.messages).expect("written").len();
        assert!(written <= MAX_PAGE_BYTES, "{written}");
        let seqs: Vec<u64> = page.messages.iter().map(|message| message.seq).collect();
        range = Range::Before(*seqs.first().expect("one at least"));
        back.splice(0..0, seqs);
        if !page.more {
            break;
        }
    }
    assert_eq!(back, (1..=2 * count).collect::<Vec<_>>());
    let mut after = 0;
    let mut on = Vec::new();
    loop {
        let Ok(Answer::Messages(page)) = world.ask("prn-theo", every(Range::After(after))) else {
            panic!("a page of messages and replies");
        };
        on.extend(page.messages.iter().map(|message| message.seq));
        after = *on.last().expect("one at least");
        if !page.more {
            break;
        }
    }
    assert_eq!(on, back);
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
            kinds: Vec::new(),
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

/// However many are asked for, a page holds at most fifty: they bound what one
/// request makes a host read and check, whatever their bytes (D0 9.5).
#[test]
fn no_page_holds_more_than_fifty() {
    let mut world = World::harbor();
    world.without_hurry();
    world.channel("prn-mina", "general", Visibility::Open);
    for nth in 0..=MAX_PAGE_ITEMS {
        world.post("prn-mina", "general", None, &format!("{nth}"), &[]);
        world.channel("prn-mina", &format!("c-{nth}"), Visibility::Open);
    }
    for nth in 0..=MAX_PAGE_ITEMS {
        world.post("prn-mina", "general", Some(1), &format!("{nth}"), &[]);
    }
    let most = usize::MAX;
    let timeline = Query::Timeline {
        conversation: conversation("general"),
        range: Range::Latest,
        limit: most,
    };
    let Ok(Answer::Messages(page)) = world.ask("prn-mina", timeline) else {
        panic!("a page");
    };
    assert_eq!((page.messages.len(), page.more), (MAX_PAGE_ITEMS, true));
    let thread = Query::Thread {
        conversation: conversation("general"),
        root: 1,
        range: Range::Latest,
        limit: most,
    };
    let Ok(Answer::Messages(page)) = world.ask("prn-mina", thread) else {
        panic!("a page of replies");
    };
    assert_eq!((page.messages.len(), page.more), (MAX_PAGE_ITEMS, true));
    let every = Query::Messages {
        conversation: conversation("general"),
        range: Range::Latest,
        limit: most,
    };
    let Ok(Answer::Messages(page)) = world.ask("prn-mina", every) else {
        panic!("a page of messages and replies");
    };
    assert_eq!((page.messages.len(), page.more), (MAX_PAGE_ITEMS, true));
    let listed = Query::Conversations {
        after: None,
        limit: most,
    };
    let Ok(Answer::Conversations { items, next, .. }) = world.ask("prn-mina", listed) else {
        panic!("a list");
    };
    assert_eq!((items.len(), next.is_some()), (MAX_PAGE_ITEMS, true));
    let audit = Query::Audit {
        after: 0,
        limit: most,
    };
    let Ok(Answer::Audit(page)) = world.ask("prn-mina", audit) else {
        panic!("the audit");
    };
    assert_eq!((page.entries.len(), page.more), (MAX_PAGE_ITEMS, true));
}

/// Who waits to be let in is listed fifty at a time too.
#[test]
fn no_more_than_fifty_wait_on_a_page() {
    let mut team = Team::founded("mina");
    team.without_hurry();
    for nth in 0..=MAX_PAGE_ITEMS {
        let waits = team.invite(&format!("p{nth}"), "organization.member", &[]);
        team.ask_to_join(&waits);
    }
    let waiting = Query::PendingJoins {
        after: None,
        limit: usize::MAX,
    };
    let Ok(Answer::PendingJoins(page)) = team.ask("mina", &waiting) else {
        panic!("who waits");
    };
    assert_eq!(
        (page.joins.len(), page.next.is_some()),
        (MAX_PAGE_ITEMS, true)
    );
}
