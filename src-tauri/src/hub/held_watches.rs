//! The personal workspace's watches of a server, one at a time for all of
//! the app's windows (#2825): see [`HeldWatches`].

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::OnceCell;

use dure_team::host::MAX_PAGE_ITEMS;

use crate::team::commands::TeamError;

/// How long a page is kept for windows behind the others, and how many at
/// most: one further behind reads again.
const KEPT_FOR: Duration = Duration::from_secs(60);
const KEPT_MOST: usize = 128;

/// After how long without a page a place begins anew. Windows that watch
/// are answered every few seconds (the backend holds a watch for 6 s), and
/// where the last page went on from must not have expired at the backend
/// when a window goes on from there.
const IDLE: Duration = Duration::from_secs(30);

/// The windows' watches of servers, by where they meet. A watch waits at the
/// backend until something happens, and a connection to a backend serves
/// one request at a time: a window's watch beside another's would connect
/// anew, which over SSH is a sign-in every few seconds for each window. So
/// a server is asked one watch at a time for all of them.
///
/// Every window watches as the same person on the same device, so a cursor
/// the backend sealed for one opens for any of them. A window asking from
/// where a watch is being asked waits for its answer. One asking from where
/// a page kept here was asked is told at once everything since, as the
/// backend would tell it. Any other is told at once to read again and go on
/// from where the others are. No window waits on a watch held for others,
/// and none falls behind for asking at its own pace.
#[derive(Default)]
pub(super) struct HeldWatches(Mutex<HashMap<String, Place>>);

/// What the windows' watches of one place have come to.
#[derive(Default)]
struct Place {
    /// The watch being asked.
    asking: Option<Held>,
    /// The latest pages, oldest first, one going on where the other ends.
    told: VecDeque<Told>,
    /// Where the latest page goes on from, and when it was told.
    head: Option<(String, Instant)>,
}

/// What kept pages told one after another: their events, where messages
/// were that this build could not read, and the last page of them.
struct Chain {
    events: Vec<Value>,
    missing: Vec<Value>,
    last: usize,
}

/// A page kept: the cursor it was asked from, and when it was told.
struct Told {
    from: String,
    page: Value,
    at: Instant,
}

/// One watch being asked, and its answer once it came.
type Held = Arc<Asked>;

struct Asked {
    /// What it is asked with, and the cursor in it.
    body: Value,
    from: Option<String>,
    answer: OnceCell<Result<Value, TeamError>>,
}

/// What a window asking from a cursor is given.
enum Next {
    /// This, at once.
    Told(Value),
    /// The answer of the watch being asked.
    Join(Held),
    /// A watch of its own, which the others then join.
    Ask,
}

impl Place {
    /// What a window asking from `from` is given. Where the kept pages since
    /// its cursor told nothing, it is where the latest goes on: `from` is
    /// moved there.
    fn next_for(&mut self, from: &mut Option<String>, limit: usize) -> Next {
        if let Some(first) = self
            .told
            .iter()
            .position(|told| Some(&told.from) == from.as_ref())
        {
            let chain = self.chain(first, limit);
            if !self.quiet_to_head(first, &chain) {
                return Next::Told(self.page_of(chain));
            }
            *from = self.head.as_ref().map(|(head, _)| head.clone());
        }
        if let Some(asking) = self.asking.as_ref().filter(|asking| asking.from == *from) {
            return Next::Join(Arc::clone(asking));
        }
        match (&self.asking, &self.head) {
            // Told to go on only from where an answer went on.
            (_, Some((head, _))) if Some(head) != from.as_ref() => Next::Told(gap_from(head)),
            // Any other, one that starts among them, is told what the watch
            // being asked comes to.
            (Some(asking), _) => Next::Join(Arc::clone(asking)),
            (None, _) => Next::Ask,
        }
    }

    /// Lets go of pages kept too long, and of all of it once nothing was told
    /// for a while.
    fn forget(&mut self, now: Instant) {
        let idle = self
            .head
            .as_ref()
            .is_some_and(|(_, at)| now.saturating_duration_since(*at) > IDLE);
        if self.asking.is_none() && idle {
            *self = Self::default();
        }
        while self
            .told
            .front()
            .is_some_and(|told| now.saturating_duration_since(told.at) > KEPT_FOR)
        {
            self.told.pop_front();
        }
    }

    /// What the kept pages told from the `first` on, no more than `limit`
    /// events and marks, and the last of them that told it. A gap is told by
    /// itself, as the page that read it.
    fn chain(&self, first: usize, limit: usize) -> Chain {
        let page = &self.told[first].page;
        let mut chain = Chain {
            events: events_of(page).to_vec(),
            missing: missing_of(page).to_vec(),
            last: first,
        };
        if is_gap(page) {
            return chain;
        }
        for (at, told) in self.told.iter().enumerate().skip(first + 1) {
            let goes_on = page_cursor(&self.told[at - 1].page) == Some(told.from.as_str());
            let (events, missing) = (events_of(&told.page), missing_of(&told.page));
            let told_at_once =
                chain.events.len() + chain.missing.len() + events.len() + missing.len();
            if !goes_on || is_gap(&told.page) || told_at_once > limit {
                break;
            }
            chain.events.extend_from_slice(events);
            chain.missing.extend_from_slice(missing);
            chain.last = at;
        }
        chain
    }

    /// Whether the kept pages from the `first` to the chain's last told
    /// nothing and end where the latest goes on.
    fn quiet_to_head(&self, first: usize, chain: &Chain) -> bool {
        let page = &self.told[chain.last].page;
        let head = self.head.as_ref().map(|(head, _)| head.as_str());
        chain.events.is_empty()
            && chain.missing.is_empty()
            && !is_gap(&self.told[first].page)
            && chain.last + 1 == self.told.len()
            && page.pointer("/answer/with/more") != Some(&Value::Bool(true))
            && head.is_some()
            && page_cursor(page) == head
    }

    /// The `chain` as one page, as the backend gives it: going on where its
    /// last kept page does, and saying `more` when anything is left. A gap is
    /// told as it was.
    fn page_of(&self, chain: Chain) -> Value {
        let mut page = self.told[chain.last].page.clone();
        if is_gap(&page) {
            return page;
        }
        let left = chain.last + 1 < self.told.len()
            || page.pointer("/answer/with/more") == Some(&Value::Bool(true));
        if let Some(with) = page
            .pointer_mut("/answer/with")
            .and_then(Value::as_object_mut)
        {
            with.insert("events".to_owned(), Value::Array(chain.events));
            with.insert("more".to_owned(), Value::Bool(left));
            if !chain.missing.is_empty() {
                with.insert("missing".to_owned(), Value::Array(chain.missing));
            }
        }
        page
    }

    /// Keeps the page `asked` came to, and where it goes on from. A refusal is
    /// the backend's word that changes what was kept: this place begins anew.
    fn keep(
        &mut self,
        asked: &Asked,
        answer: &Result<Value, TeamError>,
        latest: bool,
        now: Instant,
    ) {
        let Ok(answer) = answer else {
            // The backend may have gone: where the latest went on may not
            // hold at the next.
            if latest {
                self.head = None;
            }
            return;
        };
        let Some(next) = page_cursor(answer) else {
            let asking = self.asking.take();
            *self = Self {
                asking,
                ..Self::default()
            };
            return;
        };
        if latest {
            self.head = Some((next.to_owned(), now));
        }
        if let Some(from) = &asked.from {
            self.told.retain(|told| &told.from != from);
            self.told.push_back(Told {
                from: from.clone(),
                page: answer.clone(),
                at: now,
            });
            if self.told.len() > KEPT_MOST {
                self.told.pop_front();
            }
        }
    }

    /// Whether nothing of it is left to keep.
    fn is_empty(&self) -> bool {
        self.asking.is_none() && self.told.is_empty() && self.head.is_none()
    }

    /// Ends `held` as the watch being asked; whether it was.
    fn end(&mut self, held: &Held) -> bool {
        let latest = self
            .asking
            .as_ref()
            .is_some_and(|asking| Arc::ptr_eq(asking, held));
        if latest {
            self.asking = None;
        }
        latest
    }
}

impl HeldWatches {
    /// What a window asking the watch at `place` with `body` is given: see
    /// [`HeldWatches`]. `ask` asks the backend, with the body the watch was
    /// begun with, whoever asks it. One that stops waiting stops nobody
    /// else's: the next that waits asks itself.
    pub(super) async fn join<F, Asking>(
        &self,
        place: String,
        body: Value,
        ask: F,
    ) -> Result<Value, TeamError>
    where
        F: FnOnce(Value) -> Asking,
        Asking: Future<Output = Result<Value, TeamError>>,
    {
        let mut from = body
            .get("cursor")
            .and_then(Value::as_str)
            .map(str::to_owned);
        // No more than a server gives in a page.
        let limit = body
            .get("limit")
            .and_then(Value::as_u64)
            .and_then(|limit| usize::try_from(limit).ok())
            .map_or(MAX_PAGE_ITEMS, |limit| limit.min(MAX_PAGE_ITEMS));
        let held = {
            let mut places = self.places();
            let now = Instant::now();
            places.retain(|_, place| {
                place.forget(now);
                !place.is_empty()
            });
            let here = places.entry(place.clone()).or_default();
            match here.next_for(&mut from, limit) {
                Next::Told(answer) => return Ok(answer),
                Next::Join(held) => held,
                Next::Ask => {
                    let mut body = body;
                    if let (Some(cursor), Some(fields)) = (&from, body.as_object_mut()) {
                        fields.insert("cursor".to_owned(), Value::String(cursor.clone()));
                    }
                    let held = Arc::new(Asked {
                        body,
                        from: from.clone(),
                        answer: OnceCell::new(),
                    });
                    here.asking = Some(Arc::clone(&held));
                    held
                }
            }
        };
        let (watches, place, asked) = (self, place.as_str(), &held);
        let answer = held
            .answer
            .get_or_init(|| async move {
                let mut done = Done {
                    watches,
                    place,
                    held: asked,
                };
                let answer = ask(asked.body.clone()).await;
                done.answered(&answer);
                answer
            })
            .await
            .clone();
        // A window that joins a watch from elsewhere reads again from where
        // it goes on.
        if held.from == from {
            answer
        } else {
            answer.map(as_gap)
        }
    }

    fn places(&self) -> MutexGuard<'_, HashMap<String, Place>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A watch being asked: answered or given up, it is no longer there to
/// join, unless another took its place already.
struct Done<'a> {
    watches: &'a HeldWatches,
    place: &'a str,
    held: &'a Held,
}

impl Done<'_> {
    /// Takes it out of those being asked, and keeps the page it came to.
    fn answered(&mut self, answer: &Result<Value, TeamError>) {
        let mut places = self.watches.places();
        let Some(here) = places.get_mut(self.place) else {
            return;
        };
        // One that took over still ends where the watches are, unless
        // another began since.
        let latest = here.asking.is_none() || here.end(self.held);
        here.keep(self.held, answer, latest, Instant::now());
    }
}

impl Drop for Done<'_> {
    fn drop(&mut self) {
        if let Some(here) = self.watches.places().get_mut(self.place) {
            here.end(self.held);
        }
    }
}

/// Where a watch's page goes on from; `None` for what is no page.
fn page_cursor(answer: &Value) -> Option<&str> {
    (answer.pointer("/answer/answer")? == "watched")
        .then(|| answer.pointer("/answer/with/cursor")?.as_str())
        .flatten()
}

/// Whether a page tells its window to read again.
fn is_gap(page: &Value) -> bool {
    page.pointer("/answer/with/gap") == Some(&Value::Bool(true))
}

/// What a page tells.
fn events_of(page: &Value) -> &[Value] {
    page.pointer("/answer/with/events")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// Where messages were that a page could not show
/// ([`server_workspace`](super::server_workspace)).
fn missing_of(page: &Value) -> &[Value] {
    page.pointer("/answer/with/missing")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// A page that tells a window to read again and go on from `cursor`, as a
/// watch that starts is told.
fn gap_from(cursor: &str) -> Value {
    serde_json::json!({ "schemaVersion": 1, "answer": { "answer": "watched", "with": {
        "gap": true, "events": [], "cursor": cursor, "more": false } } })
}

/// A watch's page told as a gap, with nothing of what it holds: the window
/// it is for reads again from where it goes on. A refusal is no page and
/// stays as it is.
fn as_gap(answer: Value) -> Value {
    match page_cursor(&answer) {
        Some(cursor) => gap_from(cursor),
        None => answer,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use serde_json::json;

    use super::*;

    /// A watch's answer, from `cursor` on, as a backend gives one.
    fn watched(cursor: &str) -> Value {
        json!({ "schemaVersion": 1, "answer": { "answer": "watched", "with": {
            "gap": false, "events": [{ "seq": 1 }], "cursor": cursor, "more": false } } })
    }

    /// A page of `events`, going on from `cursor`.
    fn page(cursor: &str, events: Vec<Value>, more: bool) -> Value {
        json!({ "schemaVersion": 1, "answer": { "answer": "watched", "with": {
            "gap": false, "events": events, "cursor": cursor, "more": more } } })
    }

    /// Makes what the place `server a` kept look `old`.
    fn age(watches: &HeldWatches, old: Duration) {
        let then = Instant::now()
            .checked_sub(old)
            .expect("the clock runs that long");
        let mut places = watches.places();
        let here = places.get_mut("server a").expect("a place");
        for told in &mut here.told {
            told.at = then;
        }
        if let Some((_, at)) = &mut here.head {
            *at = then;
        }
    }

    /// What a window asks the watch for, from `cursor` on.
    fn from(cursor: &str) -> Value {
        json!({ "cursor": cursor, "limit": 100 })
    }

    /// What a window that starts asks the watch for.
    fn starting() -> Value {
        json!({ "limit": 100 })
    }

    /// Asks the watch at "server a" from `body`, answered with `answer` at
    /// once, and counts what reached the backend in `asked`.
    async fn ask_at(
        watches: &HeldWatches,
        asked: &AtomicUsize,
        body: Value,
        answer: Value,
    ) -> Result<Value, TeamError> {
        watches
            .join("server a".into(), body, |_| async move {
                asked.fetch_add(1, Ordering::SeqCst);
                Ok(answer)
            })
            .await
    }

    /// Windows that ask from one cursor while its watch is being asked wait
    /// for its one answer: the backend holds one request, not one per window.
    #[tokio::test]
    async fn windows_that_ask_from_one_cursor_at_once_share_one_request() {
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        let (answer, answered) = tokio::sync::oneshot::channel();
        let counted = &asked;
        let first = watches.join("server a".into(), from("c-1"), |_| async move {
            counted.fetch_add(1, Ordering::SeqCst);
            answered.await.expect("the test answers");
            Ok(watched("c-2"))
        });
        let second = ask_at(&watches, &asked, from("c-1"), watched("never"));
        let (first, second, ()) = tokio::join!(first, second, async {
            tokio::task::yield_now().await;
            answer.send(()).expect("the first asks");
        });
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert_eq!(first, Ok(watched("c-2")));
        assert_eq!(second, first);
        let failed = watches
            .join("server a".into(), from("c-2"), |_| async {
                Err(TeamError::unreachable())
            })
            .await;
        assert_eq!(
            failed,
            Err(TeamError::unreachable()),
            "where the answer goes on is asked anew, and a failure comes back as it is"
        );
    }

    /// A window behind the others is told at once everything the pages since
    /// its cursor told, in one page, and is never told a gap for it.
    #[tokio::test]
    async fn a_window_behind_is_told_everything_since_at_once() {
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        ask_at(&watches, &asked, from("c-1"), watched("c-2"))
            .await
            .unwrap();
        ask_at(&watches, &asked, from("c-2"), watched("c-3"))
            .await
            .unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), 2);
        let behind = ask_at(&watches, &asked, from("c-1"), watched("never")).await;
        let both = vec![json!({ "seq": 1 }), json!({ "seq": 1 })];
        assert_eq!(behind, Ok(page("c-3", both, false)));
        let next = ask_at(&watches, &asked, from("c-2"), watched("never")).await;
        assert_eq!(next, Ok(watched("c-3")));
        assert_eq!(asked.load(Ordering::SeqCst), 2, "nothing more was asked");
    }

    /// Where a page could not show a message goes with what it told: a window
    /// behind is told it with the rest, and one whose kept pages only said
    /// where is told that, not moved on past it.
    #[tokio::test]
    async fn a_window_behind_is_told_where_messages_could_not_be_shown() {
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        let at = |seq: u64| json!([{ "conversation": "cnv-1", "seq": seq }]);
        let mut marked = page("c-2", vec![], false);
        marked["answer"]["with"]["missing"] = at(4);
        ask_at(&watches, &asked, from("c-1"), marked.clone())
            .await
            .unwrap();
        let behind = ask_at(&watches, &asked, from("c-1"), watched("never")).await;
        assert_eq!(behind, Ok(marked));
        ask_at(&watches, &asked, from("c-2"), watched("c-3"))
            .await
            .unwrap();
        let mut both = page("c-3", vec![json!({ "seq": 1 })], false);
        both["answer"]["with"]["missing"] = at(4);
        let behind = ask_at(&watches, &asked, from("c-1"), watched("never")).await;
        assert_eq!(behind, Ok(both));
        assert_eq!(asked.load(Ordering::SeqCst), 2, "nothing more was asked");
    }

    /// No more than its limit is told at once: the rest says `more`, and a
    /// gap the backend gave is told by itself, as it was.
    #[tokio::test]
    async fn what_is_told_at_once_keeps_to_the_limit_and_to_a_gap() {
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        let gap = json!({ "schemaVersion": 1, "answer": { "answer": "watched", "with": {
            "gap": true, "events": [], "cursor": "c-4", "more": false } } });
        let one = |seq: u64| vec![json!({ "seq": seq })];
        ask_at(&watches, &asked, from("c-1"), page("c-2", one(1), false))
            .await
            .unwrap();
        ask_at(&watches, &asked, from("c-2"), page("c-3", one(2), false))
            .await
            .unwrap();
        ask_at(&watches, &asked, from("c-3"), gap.clone())
            .await
            .unwrap();
        ask_at(&watches, &asked, from("c-4"), page("c-5", one(3), false))
            .await
            .unwrap();
        let told = |body: Value| ask_at(&watches, &asked, body, watched("never"));
        let limited = json!({ "cursor": "c-1", "limit": 1 });
        assert_eq!(told(limited).await, Ok(page("c-2", one(1), true)));
        let to_the_gap = vec![json!({ "seq": 1 }), json!({ "seq": 2 })];
        assert_eq!(told(from("c-1")).await, Ok(page("c-3", to_the_gap, true)));
        assert_eq!(told(from("c-3")).await, Ok(gap));
        assert_eq!(told(from("c-4")).await, Ok(page("c-5", one(3), false)));
        assert_eq!(asked.load(Ordering::SeqCst), 4);
    }

    /// A window that starts, or asks from a cursor nobody here was given, is
    /// told at once to read again and go on from where the others are: it
    /// never waits on a watch held for others.
    #[tokio::test]
    async fn one_that_starts_or_is_lost_reads_again_from_where_the_others_are_at_once() {
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        ask_at(&watches, &asked, from("c-1"), watched("c-2"))
            .await
            .unwrap();
        for body in [starting(), from("c-lost")] {
            let told = ask_at(&watches, &asked, body, watched("never")).await;
            assert_eq!(told, Ok(gap_from("c-2")));
        }
        let (answer, answered) = tokio::sync::oneshot::channel();
        let counted = &asked;
        let held = watches.join("server a".into(), from("c-2"), |_| async move {
            counted.fetch_add(1, Ordering::SeqCst);
            answered.await.expect("the test answers");
            Ok(watched("c-3"))
        });
        let (held, starts) = tokio::join!(held, async {
            tokio::task::yield_now().await;
            let starts = ask_at(&watches, &asked, starting(), watched("never")).await;
            answer.send(()).expect("the watch is held");
            starts
        });
        assert_eq!(starts, Ok(gap_from("c-2")), "told while the watch is held");
        assert_eq!(held, Ok(watched("c-3")));
        assert_eq!(asked.load(Ordering::SeqCst), 2);
    }

    /// Windows that start together share the first watch, which is answered
    /// at once; one with a cursor joins it too, and is told it as a gap.
    #[tokio::test]
    async fn windows_that_start_together_share_the_first_watch() {
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        let (answer, answered) = tokio::sync::oneshot::channel();
        let counted = &asked;
        let first = watches.join("server a".into(), starting(), |body| async move {
            assert_eq!(body, starting());
            counted.fetch_add(1, Ordering::SeqCst);
            answered.await.expect("the test answers");
            Ok(watched("c-1"))
        });
        let (first, second, cursored, ()) = tokio::join!(
            first,
            ask_at(&watches, &asked, starting(), watched("never")),
            ask_at(&watches, &asked, from("c-9"), watched("never")),
            async {
                tokio::task::yield_now().await;
                answer.send(()).expect("the first asks");
            },
        );
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert_eq!(first, Ok(watched("c-1")));
        assert_eq!(second, first);
        assert_eq!(
            cursored,
            Ok(gap_from("c-1")),
            "a gap holds nothing of the page"
        );
    }

    /// A refusal or a failure is no page: it is told as it is. A refusal is
    /// the backend's word that what was kept no longer holds.
    #[tokio::test]
    async fn a_refusal_is_told_as_it_is_and_begins_the_place_anew() {
        let refused = json!({ "schemaVersion": 1, "refused": { "reason": "personal_off" } });
        assert_eq!(as_gap(refused.clone()), refused);
        assert_eq!(as_gap(watched("c-1")), gap_from("c-1"));
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        ask_at(&watches, &asked, from("c-1"), watched("c-2"))
            .await
            .unwrap();
        let told = ask_at(&watches, &asked, from("c-2"), refused.clone()).await;
        assert_eq!(told, Ok(refused));
        let again = ask_at(&watches, &asked, from("c-1"), watched("c-9")).await;
        assert_eq!(
            again,
            Ok(watched("c-9")),
            "asked anew, nothing told of before"
        );
        assert_eq!(asked.load(Ordering::SeqCst), 3);
    }

    /// A page is kept a while: a window further behind reads again.
    #[tokio::test]
    async fn a_window_too_far_behind_reads_again() {
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        ask_at(&watches, &asked, from("c-1"), watched("c-2"))
            .await
            .unwrap();
        ask_at(&watches, &asked, from("c-2"), watched("c-3"))
            .await
            .unwrap();
        age(&watches, KEPT_FOR + Duration::from_secs(1));
        watches.places().get_mut("server a").unwrap().head = Some(("c-3".into(), Instant::now()));
        let behind = ask_at(&watches, &asked, from("c-1"), watched("never")).await;
        assert_eq!(behind, Ok(gap_from("c-3")));
        assert_eq!(asked.load(Ordering::SeqCst), 2);
    }

    /// A place nobody watched for a while begins anew: where its last page
    /// went on from may have expired at the backend, so a window that starts
    /// asks it, as it would on its own.
    #[tokio::test]
    async fn a_place_nobody_watched_for_a_while_begins_anew() {
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        ask_at(&watches, &asked, from("c-1"), watched("c-2"))
            .await
            .unwrap();
        age(&watches, IDLE + Duration::from_secs(1));
        let starts = ask_at(&watches, &asked, starting(), watched("c-7")).await;
        assert_eq!(starts, Ok(watched("c-7")));
        let behind = ask_at(&watches, &asked, from("c-1"), watched("c-8")).await;
        assert_eq!(behind, Ok(gap_from("c-7")), "nothing of before is kept");
        assert_eq!(asked.load(Ordering::SeqCst), 2);
    }

    /// A window is told to go on only from where an answer here went on.
    /// Once a watch failed, where it went on may not hold, so while the next
    /// is asked from a window's own cursor, one that starts or is lost joins
    /// it and reads again from where it goes on.
    #[tokio::test]
    async fn windows_go_on_only_from_where_an_answer_went_on() {
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        ask_at(&watches, &asked, from("c-1"), watched("c-2"))
            .await
            .unwrap();
        let failed = watches
            .join("server a".into(), from("c-2"), |_| async {
                Err(TeamError::unreachable())
            })
            .await;
        assert_eq!(failed, Err(TeamError::unreachable()));
        let (answer, answered) = tokio::sync::oneshot::channel();
        let counted = &asked;
        let held = watches.join("server a".into(), from("c-2"), |_| async move {
            counted.fetch_add(1, Ordering::SeqCst);
            answered.await.expect("the test answers");
            Ok(watched("c-3"))
        });
        let later = {
            let (watches, asked) = (&watches, &asked);
            move |body: Value| async move {
                tokio::task::yield_now().await;
                ask_at(watches, asked, body, watched("never")).await
            }
        };
        let (held, starts, lost, ()) =
            tokio::join!(held, later(starting()), later(from("c-lost")), async {
                tokio::task::yield_now().await;
                tokio::task::yield_now().await;
                answer.send(()).expect("the watch is held");
            });
        assert_eq!(held, Ok(watched("c-3")));
        assert_eq!(starts, Ok(gap_from("c-3")));
        assert_eq!(lost, Ok(gap_from("c-3")));
        assert_eq!(asked.load(Ordering::SeqCst), 2);
    }

    /// A window whose kept pages since its cursor told nothing is where the
    /// others are: it asks from there, or waits with the watch held there,
    /// as it would wait on its own, rather than be told at once that
    /// nothing happened.
    #[tokio::test]
    async fn a_window_whose_kept_pages_told_nothing_waits_with_the_others() {
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        ask_at(&watches, &asked, from("c-1"), page("c-2", vec![], false))
            .await
            .unwrap();
        let mut sent = None;
        let asks = watches
            .join("server a".into(), from("c-1"), |body| {
                sent = Some(body);
                async { Ok(watched("c-3")) }
            })
            .await;
        assert_eq!(asks, Ok(watched("c-3")));
        let cursor = sent.map(|body| body["cursor"].clone());
        assert_eq!(
            cursor,
            Some(json!("c-2")),
            "asked from where the others are"
        );
        ask_at(&watches, &asked, from("c-3"), page("c-4", vec![], false))
            .await
            .unwrap();
        let (answer, answered) = tokio::sync::oneshot::channel();
        let counted = &asked;
        let held = watches.join("server a".into(), from("c-4"), |_| async move {
            counted.fetch_add(1, Ordering::SeqCst);
            answered.await.expect("the test answers");
            Ok(watched("c-5"))
        });
        let (held, waits) = tokio::join!(held, async {
            tokio::task::yield_now().await;
            let waits = ask_at(&watches, &asked, from("c-3"), watched("never"));
            let ((), waits) =
                tokio::join!(async { answer.send(()).expect("the watch is held") }, waits);
            waits
        });
        assert_eq!(held, Ok(watched("c-5")));
        assert_eq!(waits, held, "the same page, no gap");
        assert_eq!(asked.load(Ordering::SeqCst), 3);
    }

    /// No more is told at once than a server gives in a page, whatever limit
    /// a window asks for.
    #[tokio::test]
    async fn no_more_is_told_at_once_than_a_server_gives_in_a_page() {
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        let half = |seq: usize| vec![json!({ "seq": seq }); MAX_PAGE_ITEMS / 2 + 1];
        ask_at(&watches, &asked, from("c-1"), page("c-2", half(1), false))
            .await
            .unwrap();
        ask_at(&watches, &asked, from("c-2"), page("c-3", half(2), false))
            .await
            .unwrap();
        let told = ask_at(&watches, &asked, from("c-1"), watched("never")).await;
        assert_eq!(told, Ok(page("c-2", half(1), true)));
    }

    /// What was kept of a place nobody watched for a while is let go of
    /// when any window watches.
    #[tokio::test]
    async fn a_place_nobody_watched_for_a_while_is_let_go_of() {
        let watches = HeldWatches::default();
        let asked = AtomicUsize::new(0);
        ask_at(&watches, &asked, from("c-1"), watched("c-2"))
            .await
            .unwrap();
        age(&watches, IDLE + Duration::from_secs(1));
        let elsewhere = watches
            .join("server b".into(), from("c-1"), |_| async {
                Ok(watched("c-9"))
            })
            .await;
        assert_eq!(elsewhere, Ok(watched("c-9")));
        let places = watches.places();
        assert!(!places.contains_key("server a"));
        assert!(places.contains_key("server b"));
    }

    /// The watch of another backend or person is asked beside one held.
    #[tokio::test]
    async fn a_watch_elsewhere_is_asked_beside_one_held() {
        let watches = HeldWatches::default();
        let (answer_a, answered_a) = tokio::sync::oneshot::channel();
        let a = watches.join("server a".into(), from("c-1"), |_| async {
            answered_a.await.expect("the test answers");
            Ok(watched("a"))
        });
        let b = async {
            let b = watches
                .join("server b".into(), from("c-1"), |_| async {
                    Ok(watched("b"))
                })
                .await;
            answer_a.send(()).expect("a asks");
            b
        };
        let both = tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(a, b) });
        let (a, b) = both.await.expect("b is answered while a waits");
        assert_eq!(a, Ok(watched("a")));
        assert_eq!(b, Ok(watched("b")));
    }

    /// A window that waited for another's watch asks it itself once that
    /// window stops waiting, with the body that watch was begun with.
    #[tokio::test]
    async fn one_that_waited_asks_itself_when_the_first_stops_waiting() {
        let watches = HeldWatches::default();
        let mut first =
            Box::pin(watches.join("server a".into(), starting(), |_| std::future::pending()));
        let mut second =
            Box::pin(
                watches.join("server a".into(), from("c-4"), |body| async move {
                    assert_eq!(body, starting(), "asked as the watch was begun");
                    Ok(watched("c-1"))
                }),
            );
        tokio::select! {
            biased;
            _ = &mut first => unreachable!("the first is never answered"),
            _ = &mut second => unreachable!("the second waits for the first"),
            () = tokio::task::yield_now() => {}
        }
        drop(first);
        assert_eq!(second.await, Ok(gap_from("c-1")));
        let asked = AtomicUsize::new(0);
        let next = ask_at(&watches, &asked, from("c-1"), watched("c-2")).await;
        assert_eq!(
            next,
            Ok(watched("c-2")),
            "nothing of either is left to join"
        );
    }

    /// A backend as a watch meets it: each answer seals a cursor of its own,
    /// one without a cursor is answered at once with a gap, and one with a
    /// cursor waits a while for what happens after it.
    #[derive(Default)]
    struct Host {
        log: Mutex<Log>,
        happened: tokio::sync::Notify,
        held: AtomicUsize,
        most_held: AtomicUsize,
        started: AtomicUsize,
    }

    #[derive(Default)]
    struct Log {
        seq: u64,
        sealed: u64,
        cursors: HashMap<String, u64>,
    }

    impl Log {
        fn page(&mut self, gap: bool, after: u64) -> Value {
            self.sealed += 1;
            let cursor = format!("sealed-{}", self.sealed);
            self.cursors.insert(cursor.clone(), self.seq);
            let events: Vec<u64> = (after + 1..=self.seq).collect();
            json!({ "schemaVersion": 1, "answer": { "answer": "watched", "with": {
                "gap": gap, "events": events, "cursor": cursor, "more": false } } })
        }
    }

    impl Host {
        const HOLD: Duration = Duration::from_millis(40);

        fn happen(&self) {
            self.log.lock().unwrap().seq += 1;
            self.happened.notify_waiters();
        }

        fn now(&self) -> u64 {
            self.log.lock().unwrap().seq
        }

        async fn watch(&self, body: Value) -> Result<Value, TeamError> {
            let held = self.held.fetch_add(1, Ordering::SeqCst) + 1;
            self.most_held.fetch_max(held, Ordering::SeqCst);
            let until = tokio::time::Instant::now() + Self::HOLD;
            let answer = loop {
                let happened = self.happened.notified();
                tokio::pin!(happened);
                happened.as_mut().enable();
                {
                    let mut log = self.log.lock().unwrap();
                    let cursor = body.get("cursor").and_then(Value::as_str);
                    let Some(after) = cursor.and_then(|cursor| log.cursors.get(cursor).copied())
                    else {
                        self.started.fetch_add(1, Ordering::SeqCst);
                        let now = log.seq;
                        break log.page(true, now);
                    };
                    if log.seq > after || tokio::time::Instant::now() >= until {
                        break log.page(false, after);
                    }
                }
                tokio::select! {
                    () = happened => {}
                    () = tokio::time::sleep_until(until) => {}
                }
            };
            self.held.fetch_sub(1, Ordering::SeqCst);
            Ok(answer)
        }
    }

    /// A window's watch as the app's client runs it: from the cursor of the
    /// last page, a gap read as reading everything again, `pace` between
    /// watches. What it has seen, and how many gaps it was told after its
    /// first.
    async fn window(
        watches: &HeldWatches,
        backend: &Host,
        pace: Duration,
        all: u64,
    ) -> (u64, usize) {
        let (mut cursor, mut seen, mut gaps) = (None::<String>, 0, 0);
        while seen < all {
            let body = match &cursor {
                Some(cursor) => from(cursor),
                None => starting(),
            };
            let answer = watches
                .join("server a".into(), body, |body| backend.watch(body))
                .await
                .expect("answered");
            let page = &answer["answer"]["with"];
            if page["gap"] == true {
                gaps += usize::from(cursor.is_some());
                seen = seen.max(backend.now());
            }
            for event in page["events"].as_array().expect("events") {
                seen = seen.max(event.as_u64().expect("a seq"));
            }
            cursor = Some(page["cursor"].as_str().expect("a cursor").to_owned());
            tokio::time::sleep(pace).await;
        }
        (seen, gaps)
    }

    /// Windows that watch at their own pace while things happen, one slower
    /// than they happen, and one that comes later, hold one watch at the
    /// backend at a time; each sees everything, none is told a gap after its
    /// first, and only the first window that started asked the backend from
    /// nothing.
    #[tokio::test]
    async fn windows_at_their_own_pace_hold_one_watch_and_see_everything() {
        const ALL: u64 = 40;
        let watches = HeldWatches::default();
        let backend = Host::default();
        let run = async {
            tokio::join!(
                window(&watches, &backend, Duration::ZERO, ALL),
                window(&watches, &backend, Duration::from_millis(6), ALL),
                window(&watches, &backend, Duration::from_millis(25), ALL),
                async {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    window(&watches, &backend, Duration::from_millis(3), ALL).await
                },
                async {
                    for _ in 0..ALL {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                        backend.happen();
                    }
                },
            )
        };
        let (a, b, slow, late, ()) = tokio::time::timeout(Duration::from_secs(20), run)
            .await
            .expect("every window sees everything");
        assert_eq!([a, b, slow, late], [(ALL, 0); 4]);
        assert_eq!(backend.most_held.load(Ordering::SeqCst), 1);
        assert_eq!(backend.started.load(Ordering::SeqCst), 1);
    }
}
