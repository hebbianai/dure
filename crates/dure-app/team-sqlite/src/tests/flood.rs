//! Someone writes as much as they may, and others watch.

use std::time::{Duration, Instant};

use dure_team::admission::{MEMBER_WRITES, ORGANIZATION_EVENTS};
use dure_team::conversation::Visibility;
use dure_team::frame::Cursor;
use dure_team::host::{
    Answer, CURSOR_LASTS_MS, Change, Command, Happened, MAX_PAGE_ITEMS, Query, Refusal, Reply,
    Watched,
};
use dure_team::id::ResourceId;

use super::support::{NOW, caller, channel, harbor, look, post, run, stored};
use crate::store::TeamStore;

/// A debug build on a busy computer takes a part of this, and a watch that cost
/// more with the square of what others wrote many times as much.
const SOON: Duration = Duration::from_secs(5);

async fn watch(store: &TeamStore, at_ms: i64, cursor: Option<Cursor>) -> Watched {
    let limit = MAX_PAGE_ITEMS;
    let query = Query::Watch { cursor, limit };
    let asked = store.ask(caller("prn-mina", at_ms), query).await;
    match asked.expect("served") {
        Ok(Answer::Watched(watched)) => watched,
        other => panic!("mina watches: {other:?}"),
    }
}

async fn zoe(store: &TeamStore, at_ms: i64, command: Command) -> Result<Reply, Refusal> {
    let served = run(store, caller("prn-zoe", at_ms), command).await;
    served.expect("served")
}

/// Zoe's own channel, with one message.
async fn apart(store: &TeamStore) -> ResourceId {
    let mut private = channel("apart");
    if let Command::CreateChannel { visibility, .. } = &mut private {
        *visibility = Visibility::Private;
    }
    let made = zoe(store, NOW, private).await;
    let Ok(Reply::Conversation { id }) = made else {
        panic!("a channel: {made:?}");
    };
    let said = zoe(store, NOW, post(&id, None, "note")).await;
    said.expect("posted");
    id
}

/// One member gives and takes back a reaction, in a channel of their own, for as
/// long as the host lets them. Ten minutes of that are a few hundred entries,
/// and a watch over them costs nobody anything.
#[tokio::test(flavor = "multi_thread")]
async fn one_member_s_flood_is_bounded_and_a_watch_over_it_is_cheap() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let id = apart(&store).await;
    let first = watch(&store, NOW, None).await;
    let before = look(&store, |facts| facts.log_head()).await.expect("read");

    // All of this window, and as much of the next as a cursor reaches.
    let (mut given, mut written) = (false, 0);
    for at_ms in [NOW, NOW + CURSOR_LASTS_MS] {
        loop {
            let react = Command::React {
                conversation: id.clone(),
                seq: 1,
                emoji: "👍".to_string(),
                on: !given,
            };
            match zoe(&store, at_ms, react).await {
                Ok(_) => (given, written) = (!given, written + 1),
                Err(Refusal::Limited { limit, .. }) => {
                    assert_eq!(limit.as_str(), MEMBER_WRITES.kind);
                    break;
                }
                Err(other) => panic!("{other:?}"),
            }
            assert!(written <= 2 * MEMBER_WRITES.default.max, "it ends");
        }
    }
    let head = look(&store, |facts| facts.log_head()).await.expect("read");
    assert_eq!(head - before, u64::from(written));

    let started = Instant::now();
    let page = watch(&store, NOW + CURSOR_LASTS_MS, Some(first.cursor)).await;
    let took = started.elapsed();
    assert_eq!((page.gap, page.events.len(), page.more), (false, 0, false));
    assert!(took < SOON, "{took:?}");
}

/// The most that a watch ever reads through, all of it where the watcher cannot
/// read. In one window, what everyone does makes at most twice
/// [`ORGANIZATION_EVENTS`] entries: what takes something away is held there, and
/// the rest at once that. Beside it are only the few of joins that an owner
/// confirms. A cursor goes on from an event that waited for twenty minutes at
/// most, and those reach into three windows.
#[tokio::test(flavor = "multi_thread")]
async fn a_watch_over_all_that_may_be_written_is_cheap() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let id = apart(&store).await;
    let first = watch(&store, NOW, None).await;
    let most = 3 * 2 * ORGANIZATION_EVENTS.default.max;
    let entry = Change::Log {
        at_ms: NOW,
        happened: Happened::Reacted {
            conversation: id,
            seq: 1,
        },
    };
    let entries = vec![entry; most as usize];
    stored(&store, entries).await.expect("stored");

    let started = Instant::now();
    let page = watch(&store, NOW + CURSOR_LASTS_MS, Some(first.cursor)).await;
    let took = started.elapsed();
    assert_eq!((page.gap, page.events.len(), page.more), (false, 0, false));
    assert!(took < SOON, "{took:?}");
}
