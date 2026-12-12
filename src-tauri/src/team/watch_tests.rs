use std::time::Duration;

use serde_json::json;

use super::super::record::Progress;
use super::super::test_host::*;
use super::*;
use dure_team::host::Event;

/// A `watched` document without its cursor: one purge, marked by `seq`.
fn document(seq: u64) -> Value {
    json!({
        "gap": false,
        "events": [{ "event": "purged", "conversation": "general", "through": seq }],
        "more": false,
    })
}

/// The page of `document(seq)` as the app is told it.
fn told(seq: u64, gap: bool) -> WatchNews {
    WatchNews::Watched(WatchedPage {
        gap,
        events: vec![Event::Purged {
            conversation: dure_team::id::ResourceId::new("general").unwrap(),
            through: seq,
        }],
        more: false,
        unread: 0,
    })
}

/// A `watched` frame whose document is `document(seq)` and carries
/// `cursor`.
fn watched_at(cursor: &str, seq: u64) -> Result<WatchFrame, HubClientError> {
    let mut document = document(seq);
    document["cursor"] = json!(cursor);
    Ok(WatchFrame::Watched(frame(
        json!({ "frame": "watched", "document": document }),
    )))
}

fn watched(cursor: &str) -> Result<WatchFrame, HubClientError> {
    watched_at(cursor, cursor_number(cursor))
}

fn cursor_number(cursor: &str) -> u64 {
    cursor.trim_start_matches("c-").parse().unwrap()
}

fn quiet(cursor: &str) -> Result<WatchFrame, HubClientError> {
    Ok(WatchFrame::Quiet(frame(
        json!({ "frame": "quiet", "cursor": cursor }),
    )))
}

fn refusal(document: Value) -> HubClientError {
    HubClientError::Refused(frame(json!({ "frame": "refused", "document": document })))
}

fn revoked() -> Value {
    json!({ "refused": "revoked" })
}

fn streams(uses: u64, stream: Stream) -> Step<Stream> {
    Step {
        signs: true,
        opened: open(uses),
        ended: Ok(stream),
    }
}

fn not_reached() -> Step<Stream> {
    Step {
        signs: false,
        opened: None,
        ended: Err(HubClientError::Unreachable("no route".into())),
    }
}

struct Watched {
    end: WatchEnd,
    news: Vec<WatchNews>,
    waits: Vec<Duration>,
    /// Whether each wait was the watch's own, or one the host asked for.
    own: Vec<bool>,
}

/// Watches with waits that take no time; `go_on` says whether to go on
/// after a wait.
fn watch(
    member: &Member,
    host: &TestHost,
    stop: &WatchStop,
    mut go_on: impl FnMut(usize) -> bool,
) -> Watched {
    watch_until(member, host, stop, |waits| match go_on(waits) {
        true => Waited::Over,
        false => Waited::Stopped,
    })
}

/// As [`watch`], with `waited` to say how each wait ended.
fn watch_until(
    member: &Member,
    host: &TestHost,
    stop: &WatchStop,
    mut waited: impl FnMut(usize) -> Waited,
) -> Watched {
    let (mut news, mut waits, mut owns) = (Vec::new(), Vec::new(), Vec::new());
    let end = client(member, host).watch_waiting(
        &member.kept,
        stop,
        &mut |told| news.push(told),
        &mut |wait, own| {
            waits.push(wait);
            owns.push(own);
            waited(waits.len())
        },
    );
    Watched {
        end,
        news,
        waits,
        own: owns,
    }
}

/// The cursor each watch went on from.
fn cursors(host: &TestHost) -> Vec<Option<String>> {
    host.seen()
        .iter()
        .map(|seen| {
            let [frame] = seen.frames.as_slice() else {
                panic!("one watch frame");
            };
            match serde_json::from_slice::<ToHost<Value>>(frame).unwrap() {
                ToHost::Watch { requires, cursor } => {
                    assert_eq!(requires, ["watch.v1"]);
                    cursor.map(|cursor| cursor.as_str().to_owned())
                }
                other => panic!("not a watch: {other:?}"),
            }
        })
        .collect()
}

fn progress(member: &Member) -> Progress {
    member
        .organizations
        .find(&member.kept.joined().organization)
        .unwrap()
        .unwrap()
        .joined()
        .progress
        .clone()
}

#[test]
fn a_watch_goes_on_from_the_newest_cursor_until_the_host_ends_it() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    host.then_watch(streams(1, vec![watched("c-1"), quiet("c-2")]));
    host.then_watch(streams(2, vec![watched("c-3"), Err(refusal(revoked()))]));

    let watched = watch(&member, &host, &WatchStop::default(), |_| true);
    assert_eq!(watched.end, WatchEnd::Refused(revoked()));
    assert_eq!(
        watched.news,
        [
            WatchNews::KeyUse(Use::Own),
            // Without a cursor: a gap, whatever the host says.
            told(1, true),
            WatchNews::KeyUse(Use::Own),
            told(3, false),
        ]
    );
    assert_eq!(watched.waits.len(), 1);
    // The first watch has no cursor; the next goes on from the quiet one.
    assert_eq!(cursors(&host), [None, Some("c-2".to_owned())]);
}

#[test]
fn a_busy_host_is_asked_again_no_sooner_than_it_said() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    host.then_watch(Step {
        signs: true,
        opened: None,
        ended: Err(refusal(
            json!({ "refused": "busy", "why": { "retryAfterMs": 30_000 } }),
        )),
    });
    // Busy, with a wait that is no number of milliseconds.
    host.then_watch(Step {
        signs: true,
        opened: None,
        ended: Err(refusal(
            json!({ "refused": "busy", "why": { "retryAfterMs": "soon" } }),
        )),
    });
    // Busy, without a wait.
    host.then_watch(Step {
        signs: true,
        opened: None,
        ended: Err(refusal(json!({ "refused": "busy" }))),
    });
    host.then_watch(streams(4, vec![Err(refusal(revoked()))]));

    let watched = watch(&member, &host, &WatchStop::default(), |_| true);
    assert_eq!(watched.end, WatchEnd::Refused(revoked()));
    let [asked, own @ ..] = watched.waits.as_slice() else {
        panic!("waits: {:?}", watched.waits);
    };
    assert!(*asked >= Duration::from_secs(30), "{asked:?}");
    assert_eq!(own.len(), 2, "{own:?}");
    assert!(
        own.iter().all(|wait| *wait < Duration::from_secs(30)),
        "{own:?}"
    );
    // The busy refusals counted their hellos: the next count is the app's own.
    assert_eq!(watched.news, [WatchNews::KeyUse(Use::Own)]);
}

#[test]
fn a_stop_ends_a_stream_that_cannot_be_closed_at_its_next_frame() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    host.without_closers();
    host.then_watch(streams(
        1,
        vec![watched("c-1"), watched("c-2"), quiet("c-3")],
    ));
    let stop = WatchStop::default();

    let mut news = Vec::new();
    let end = client(&member, &host).watch_waiting(
        &member.kept,
        &stop,
        &mut |told| {
            if matches!(told, WatchNews::Watched(_)) {
                stop.stop();
            }
            news.push(told);
        },
        &mut |_, _| panic!("no wait after a stop"),
    );
    assert_eq!(end, WatchEnd::Stopped);
    assert_eq!(news.len(), 2, "{news:?}");
}

#[cfg(unix)]
#[test]
fn a_save_that_fails_is_tried_again() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    // The first try stops before its hello, which was not counted.
    host.then_watch(streams(1, Vec::new()));
    host.then_watch(streams(1, vec![Err(refusal(revoked()))]));

    let mut failing = saves_fail(&member);
    if failing.is_none() {
        eprintln!("skipped: this account writes to a read-only directory");
        return;
    }
    let mut waits = 0;
    let end = client(&member, &host).watch_waiting(
        &member.kept,
        &WatchStop::default(),
        &mut |_| {},
        &mut |_, _| {
            waits += 1;
            failing = None;
            Waited::Over
        },
    );
    assert_eq!(end, WatchEnd::Refused(revoked()));
    assert_eq!(waits, 1);
    assert_eq!(host.seen().len(), 1);
}

#[test]
fn only_a_busy_host_is_asked_again() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    // A wait beside any other refusal changes nothing: the host ended it.
    let frozen = json!({ "refused": "frozen", "why": { "retryAfterMs": 1000 } });
    host.then_watch(streams(1, vec![Err(refusal(frozen.clone()))]));

    let watched = watch(&member, &host, &WatchStop::default(), |_| true);
    assert_eq!(watched.end, WatchEnd::Refused(frozen));
    assert!(watched.waits.is_empty());
}

#[test]
fn a_host_not_reached_is_tried_again_until_the_watch_is_stopped() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    host.then_watch(not_reached());
    host.then_watch(not_reached());

    let watched = watch(&member, &host, &WatchStop::default(), |waits| waits < 2);
    assert_eq!(watched.end, WatchEnd::Stopped);
    assert_eq!(watched.waits.len(), 2);
    assert!(watched.news.is_empty());
    assert!(host.seen().is_empty());
}

#[test]
fn a_stop_ends_an_open_stream_without_a_wait() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    host.then_watch(streams(1, vec![watched("c-1"), watched("c-2")]));
    let stop = WatchStop::default();

    let mut news = Vec::new();
    let end = client(&member, &host).watch_waiting(
        &member.kept,
        &stop,
        &mut |told| {
            if matches!(told, WatchNews::Watched(_)) {
                stop.stop();
            }
            news.push(told);
        },
        &mut |_, _| panic!("no wait after a stop"),
    );
    assert_eq!(end, WatchEnd::Stopped);
    assert_eq!(news, [WatchNews::KeyUse(Use::Own), told(1, true)]);
}

#[test]
fn a_stop_from_another_thread_ends_the_wait() {
    let stop = WatchStop::default();
    let stopping = stop.clone();
    let stopper = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        stopping.stop();
    });
    let started = std::time::Instant::now();
    assert_eq!(stop.wait(Duration::from_secs(60), false), Waited::Stopped);
    assert!(started.elapsed() < Duration::from_secs(30));
    stopper.join().unwrap();
}

/// A nudge, as this computer's hub gives when it hosts again, ends a wait
/// that is the watch's own: the host is tried at once, and the waits start
/// over.
#[test]
fn a_nudge_tries_a_lost_host_at_once_and_starts_the_waits_over() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    for _ in 0..5 {
        host.then_watch(not_reached());
    }
    let watched = watch_until(&member, &host, &WatchStop::default(), |waits| match waits {
        4 => Waited::Nudged,
        5 => Waited::Stopped,
        _ => Waited::Over,
    });
    assert_eq!(watched.end, WatchEnd::Stopped);
    assert_eq!(watched.own, [true; 5]);
    let (fourth, after) = (watched.waits[3], watched.waits[4]);
    assert!(fourth >= Duration::from_secs(4), "{fourth:?}");
    assert!(after <= Duration::from_millis(1500), "{after:?}");
}

/// What a host asked for is kept to: a busy one's wait (9.6) and the one
/// after its silence (3.4) are not the watch's own, and no nudge ends them.
#[test]
fn a_wait_the_host_asked_for_is_not_the_watch_s_own() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    let busy = json!({ "refused": "busy", "why": { "retryAfterMs": 5000 } });
    host.then_watch(streams(1, vec![Err(refusal(busy))]));
    host.then_watch(Step {
        signs: true,
        opened: None,
        ended: Err(HubClientError::Silent),
    });
    host.then_watch(not_reached());
    let watched = watch(&member, &host, &WatchStop::default(), |waits| waits < 3);
    assert_eq!(watched.own, [false, false, true]);

    let stop = WatchStop::default();
    stop.nudge();
    let (started, wait) = (std::time::Instant::now(), Duration::from_millis(200));
    assert_eq!(stop.wait(wait, false), Waited::Over);
    assert!(started.elapsed() >= wait);
}

#[test]
fn a_nudge_from_another_thread_ends_the_wait_once() {
    let stop = WatchStop::default();
    let nudging = stop.clone();
    let nudger = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        nudging.nudge();
    });
    let started = std::time::Instant::now();
    assert_eq!(stop.wait(Duration::from_secs(60), true), Waited::Nudged);
    assert!(started.elapsed() < Duration::from_secs(30));
    nudger.join().unwrap();
    // It was for that wait.
    assert_eq!(stop.wait(Duration::from_millis(1), true), Waited::Over);
}

/// How the first wait after a lost stream of `frames` ended, with a nudge
/// that came at the news `at` picks.
fn nudged_at(at: fn(&WatchNews) -> bool, frames: Stream) -> Waited {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    host.then_watch(streams(1, frames));
    let stop = WatchStop::default();
    let mut first = None;
    let end = client(&member, &host).watch_waiting(
        &member.kept,
        &stop,
        &mut |news| {
            if at(&news) {
                stop.nudge();
            }
        },
        &mut |_, own| {
            first = Some(stop.wait(Duration::from_millis(1), own));
            Waited::Stopped
        },
    );
    assert_eq!(end, WatchEnd::Stopped);
    first.expect("the stream was lost")
}

fn a_page(news: &WatchNews) -> bool {
    matches!(news, WatchNews::Watched(_))
}

/// A nudge while the host answers is answered by its next frame. The stream's
/// end, maybe hours later, is a loss like any other.
#[test]
fn a_nudge_on_a_stream_that_works_is_not_kept_for_a_later_loss() {
    let first = nudged_at(a_page, vec![watched("c-1"), quiet("c-2")]);
    assert_eq!(first, Waited::Over);
}

/// A stream whose host is gone gives no more frames, also before this app
/// learns that it ended: the nudge is for it.
#[test]
fn a_nudge_on_a_dead_stream_tries_again_at_once_when_it_ends() {
    let first = nudged_at(a_page, vec![watched("c-1")]);
    assert_eq!(first, Waited::Nudged);
}

/// Nor does a stream that opens and dies before its first frame answer it.
#[test]
fn a_stream_that_opens_and_gives_nothing_does_not_answer_a_nudge() {
    let opened: fn(&WatchNews) -> bool = |news| matches!(news, WatchNews::KeyUse(_));
    assert_eq!(nudged_at(opened, Vec::new()), Waited::Nudged);
}

/// A nudge that comes while a try is under way is kept when that fails. A
/// stop is never taken for one.
#[test]
fn a_nudge_during_a_try_is_kept_and_a_stop_wins_over_it() {
    let stop = WatchStop::default();
    stop.nudge();
    assert_eq!(stop.wait(Duration::from_secs(60), true), Waited::Nudged);
    stop.nudge();
    stop.stop();
    assert_eq!(stop.wait(Duration::from_secs(60), true), Waited::Stopped);
}

#[test]
fn a_device_that_cannot_sign_stops_watching_at_once() {
    let member = member();
    member
        .organizations
        .keys(&member.kept)
        .unwrap()
        .forget()
        .unwrap();
    let host = TestHost::new(&member.organizations, []);
    host.then_watch(streams(1, Vec::new()));

    let watched = watch(&member, &host, &WatchStop::default(), |_| true);
    assert_eq!(watched.end, WatchEnd::Failed(ClientError::NotSigned));
    assert!(watched.waits.is_empty());
}

#[test]
fn a_watch_tells_and_keeps_a_use_somewhere_else() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    host.then_watch(streams(3, vec![Err(refusal(revoked()))]));

    let watched = watch(&member, &host, &WatchStop::default(), |_| true);
    assert_eq!(watched.news, [WatchNews::KeyUse(Use::Elsewhere)]);
    assert_eq!(progress(&member).untold(), 1);
}

#[test]
fn a_frame_the_watch_cannot_read_ends_the_stream_and_keeps_the_cursor() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    let no_cursor = Ok(WatchFrame::Watched(frame(
        json!({ "frame": "watched", "document": { "events": [] } }),
    )));
    host.then_watch(streams(1, vec![quiet("c-1"), no_cursor, watched("c-9")]));
    host.then_watch(streams(2, vec![Err(refusal(revoked()))]));

    let watched = watch(&member, &host, &WatchStop::default(), |_| true);
    assert_eq!(watched.end, WatchEnd::Refused(revoked()));
    // The opening's key use, the gap its quiet frame owes, the next key use.
    assert_eq!(watched.news.len(), 3, "{:?}", watched.news);
    assert_eq!(cursors(&host), [None, Some("c-1".to_owned())]);
}

#[test]
fn the_wait_starts_over_once_a_stream_works() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    for _ in 0..3 {
        host.then_watch(not_reached());
    }
    host.then_watch(streams(1, vec![quiet("c-1")]));
    host.then_watch(streams(2, vec![Err(refusal(revoked()))]));

    let watched = watch(&member, &host, &WatchStop::default(), |_| true);
    let [_, _, third, after] = watched.waits.as_slice() else {
        panic!("four waits: {:?}", watched.waits);
    };
    // A second at first, doubling, each times 0.5 to 1.5.
    assert!(*third >= Duration::from_secs(2), "{third:?}");
    assert!(*after <= Duration::from_millis(1500), "{after:?}");
}

#[test]
fn a_stream_that_went_quiet_too_long_goes_on_from_its_cursor() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    // The hub client's read clocks running out.
    let timed_out = Err(HubClientError::Unreachable("read timed out".into()));
    host.then_watch(streams(1, vec![quiet("c-1"), timed_out]));
    host.then_watch(streams(2, vec![Err(refusal(revoked()))]));

    let watched = watch(&member, &host, &WatchStop::default(), |_| true);
    assert_eq!(watched.end, WatchEnd::Refused(revoked()));
    assert_eq!(watched.waits.len(), 1);
    assert_eq!(cursors(&host), [None, Some("c-1".to_owned())]);
}

#[test]
fn the_cursor_never_leaves_the_watch() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    host.then_watch(streams(1, vec![watched("c-1"), Err(refusal(revoked()))]));

    let watched = watch(&member, &host, &WatchStop::default(), |_| true);
    let told = format!("{:?}", watched.news);
    assert!(!told.contains("c-1") && !told.contains("cursor"), "{told}");
}

#[test]
fn a_silent_host_is_told_and_tried_again_at_the_slowest_pace() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    for _ in 0..2 {
        host.then_watch(Step {
            signs: true,
            opened: None,
            ended: Err(HubClientError::Silent),
        });
    }
    host.then_watch(streams(3, vec![Err(refusal(revoked()))]));

    let watched = watch(&member, &host, &WatchStop::default(), |_| true);
    assert_eq!(watched.end, WatchEnd::Refused(revoked()));
    assert_eq!(
        watched.news,
        [
            WatchNews::Silent,
            WatchNews::Silent,
            WatchNews::KeyUse(Use::Own)
        ]
    );
    assert_eq!(watched.waits.len(), 2);
    assert!(
        watched
            .waits
            .iter()
            .all(|wait| *wait >= Duration::from_secs(60)),
        "{:?}",
        watched.waits
    );
}

#[test]
fn a_refusal_without_a_reason_is_the_host_breaking_the_contract() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    let no_reason = HubClientError::Refused(frame(
        json!({ "frame": "refused", "document": { "why": "revoked" } }),
    ));
    host.then_watch(streams(1, vec![Err(no_reason)]));
    host.then_watch(streams(2, vec![Err(refusal(revoked()))]));

    let watched = watch(&member, &host, &WatchStop::default(), |_| true);
    // Not the end: the watch came back, and only the real refusal ended it.
    assert_eq!(watched.end, WatchEnd::Refused(revoked()));
    assert_eq!(watched.waits.len(), 1);
}

#[test]
fn a_watch_without_a_cursor_starts_with_a_gap_also_when_nothing_happened() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    // Nothing happened yet: a quiet frame first.
    host.then_watch(streams(1, vec![quiet("c-1"), watched("c-2")]));
    // Going on from a cursor, the host's word on the gap stands.
    let mut away = document(4);
    away["gap"] = json!(true);
    away["cursor"] = json!("c-4");
    host.then_watch(streams(
        2,
        vec![Err(HubClientError::Unreachable("gone".into()))],
    ));
    host.then_watch(streams(
        3,
        vec![
            Ok(WatchFrame::Watched(frame(
                json!({ "frame": "watched", "document": away }),
            ))),
            watched("c-5"),
            Err(refusal(revoked())),
        ],
    ));

    let watched = watch(&member, &host, &WatchStop::default(), |_| true);
    let pages: Vec<&WatchNews> = watched
        .news
        .iter()
        .filter(|told| matches!(told, WatchNews::Watched(_)))
        .collect();
    let empty_gap = WatchNews::Watched(WatchedPage {
        gap: true,
        events: Vec::new(),
        more: false,
        unread: 0,
    });
    assert_eq!(
        pages,
        [&empty_gap, &told(2, false), &told(4, true), &told(5, false)]
    );
}

#[test]
fn an_event_this_build_cannot_read_makes_a_gap_and_the_watch_goes_on() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    let mut bad = document(2);
    bad["events"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "event": "posted", "conversation": "not an id!" }));
    bad["cursor"] = json!("c-2");
    let mut long = document(4);
    long["events"] = json!(vec![
        json!({ "event": "purged", "conversation": "general", "through": 4 });
        MAX_PAGE_ITEMS + 10
    ]);
    long["cursor"] = json!("c-4");
    let frame_of = |document: Value| {
        Ok(WatchFrame::Watched(frame(
            json!({ "frame": "watched", "document": document }),
        )))
    };
    host.then_watch(streams(
        1,
        vec![
            watched("c-1"),
            frame_of(bad),
            watched("c-3"),
            frame_of(long),
            Err(refusal(revoked())),
        ],
    ));

    let watched = watch(&member, &host, &WatchStop::default(), |_| true);
    let pages: Vec<&WatchedPage> = watched
        .news
        .iter()
        .filter_map(|told| match told {
            WatchNews::Watched(page) => Some(page),
            _ => None,
        })
        .collect();
    assert_eq!(pages.len(), 4, "{pages:?}");
    // The event it reads stays; the other is counted, and the page is a gap.
    assert!(pages[1].gap);
    assert_eq!(pages[1].events.len(), 1);
    assert_eq!(pages[1].unread, 1);
    assert!(!pages[2].gap);
    // No more than a page holds.
    assert!(pages[3].gap);
    assert_eq!(pages[3].events.len(), MAX_PAGE_ITEMS);
    assert_eq!(pages[3].unread, 10);
    // All on one stream.
    assert_eq!(cursors(&host), [None]);
}

#[test]
fn every_stream_opened_without_a_cursor_owes_a_gap() {
    let member = member();
    let host = TestHost::new(&member.organizations, []);
    // The first stream ends before anything came: still no cursor.
    host.then_watch(streams(
        1,
        vec![Err(HubClientError::Unreachable("gone".into()))],
    ));
    host.then_watch(streams(2, vec![watched("c-2"), Err(refusal(revoked()))]));

    let watched = watch(&member, &host, &WatchStop::default(), |_| true);
    assert!(watched.news.contains(&told(2, true)), "{:?}", watched.news);
    assert_eq!(cursors(&host), [None, None]);
}
