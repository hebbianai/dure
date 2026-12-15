//! The hub's reader of the Host pass for its rows (`live_states.rs`), over
//! the watch's harness: a real store and hub, a scripted pass, and the
//! catalog a phone lists (#1246 S4, #1993).

use super::*;
use crate::phone_hub::live_states::{self, LiveStates};
use crate::phone_hub::team_switch::TeamSwitch;
use dure_phone_hub::layout::SessionPlacement;

const DAY_MS: u64 = 24 * 60 * 60 * 1_000;

impl Watched {
    /// The reader of a build that lists `live_states.v1`, on the wall clock
    /// the catalog serves by.
    async fn reader(&self) -> LiveStates {
        let mut hosting = self.hosts.state.phone_hub.hosting.lock().await;
        hosting.as_mut().expect("the hub hosts").live_states_on = true;
        LiveStates::start(true, Arc::new(crate::phone_hub::alerts::now_ms))
    }
}

/// The Agent `name`'s state in its own Host generation, at the Host's
/// `revision`.
fn shows(name: &str, revision: u64, activity: &str, turns: u64) -> Value {
    let mut state = state(&format!("{name}-terminal"), turns, None);
    state["revision"] = revision.to_string().into();
    state["activity"] = activity.into();
    state
}

impl Watched {
    /// One pass of `readers`.
    async fn pass_of(&mut self, readers: &mut [&mut dyn HostReader]) {
        self.pass.read(&self.hosts.state, readers).await.unwrap();
    }

    /// Pair a phone that takes no alerts.
    fn quiet_phone(&self) {
        self.alerting().registry.register("phone".into()).unwrap();
    }

    /// The rows of the Agents `names` as a phone lists them: each row's
    /// state and activity time, by session. Listing it is a phone asking.
    async fn rows(&self, names: &[&str]) -> Vec<(String, Option<String>, Option<u64>)> {
        let sessions = {
            let hosting = self.hosts.state.phone_hub.hosting.lock().await;
            let hosting = hosting.as_ref().expect("the hub hosts");
            hosting.local_sessions(
                Arc::new(Census(names.iter().map(|name| listed(name)).collect())),
                hosting.kept.layout(),
                Arc::new(NoUnplacedAgents),
            )
        };
        let catalog: HubCatalog = tokio::task::spawn_blocking(move || sessions.catalog())
            .await
            .unwrap();
        catalog
            .sessions
            .into_iter()
            .map(|row| {
                let presentation = row.presentation.unwrap_or_default();
                (
                    row.session_id,
                    presentation.display_state,
                    presentation.activity_at,
                )
            })
            .collect()
    }
}

fn row(name: &str, state: Option<&str>) -> (String, Option<String>, Option<u64>) {
    (format!("{name}-session"), state.map(str::to_owned), None)
}

/// No phone, nothing read: the pass is not widened for the rows, and the
/// catalog is what it is without the reader.
#[tokio::test(flavor = "multi_thread")]
async fn with_no_phone_the_reader_reads_nothing() {
    let mut watched = Watched::hosting().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", shows("a", 1, "working", 0));
    let mut live = watched.reader().await;
    watched.pass_of(&mut [&mut live]).await;
    assert!(watched.hosts.probes().is_empty());
    assert_eq!(watched.rows(&["a"]).await, [row("a", None)]);
}

/// A phone that takes alerts looks at this computer: the reader reads every
/// agent, and the catalog serves each row its Host's state.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_that_takes_alerts_gets_its_rows() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.add("b", OTHER).await;
    watched.hosts.show("a", shows("a", 1, "working", 0));
    watched
        .hosts
        .show("b", approval("b-terminal", 0, "attention-1"));
    let mut live = watched.reader().await;
    watched.pass_of(&mut [&mut live]).await;
    assert_eq!(
        watched.rows(&["a", "b"]).await,
        [row("a", Some("working")), row("b", Some("blocked"))]
    );
}

/// A phone that takes no alerts but asked for the catalog in the last day
/// widens the pass; one that asked longer ago, or never, does not.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_that_asked_in_the_last_day_gets_its_rows() {
    let mut watched = Watched::hosting().await;
    watched.quiet_phone();
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", shows("a", 1, "working", 0));
    let mut live = watched.reader().await;
    watched.pass_of(&mut [&mut live]).await;
    assert!(watched.hosts.probes().is_empty(), "nobody asked yet");

    assert_eq!(watched.rows(&["a"]).await, [row("a", None)]);
    watched.pass_of(&mut [&mut live]).await;
    assert_eq!(watched.hosts.probes(), [["a"]]);
    assert_eq!(watched.rows(&["a"]).await, [row("a", Some("working"))]);

    let rows = Arc::clone(&watched.alerting().rows);
    rows.asked(crate::phone_hub::alerts::now_ms() - DAY_MS - 1);
    watched.pass_of(&mut [&mut live]).await;
    assert!(watched.hosts.probes().is_empty(), "the ask is a day old");
}

/// The reader is off in a build that does not list the feature: it never
/// widens the pass, whoever looks.
#[tokio::test(flavor = "multi_thread")]
async fn an_off_reader_reads_nothing() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", shows("a", 1, "working", 0));
    let mut live = LiveStates::start(false, Arc::new(crate::phone_hub::alerts::now_ms));
    let _ = watched.hosts.probes();
    watched.pass_of(&mut [&mut live]).await;
    assert!(watched.hosts.probes().is_empty());
    assert_eq!(watched.presentations(&["a"]).await, [None]);
    assert!(
        !crate::phone_hub::features(TeamSwitch::default(), false, false)
            .contains(&live_states::FEATURE)
    );
}

/// A build that reads rows says so in `phone_hub.status`.
#[test]
fn a_build_that_reads_rows_lists_it() {
    assert!(
        crate::phone_hub::features(TeamSwitch::default(), false, true)
            .contains(&live_states::FEATURE)
    );
}

/// A turn dates its row at the reading that saw it move, and one pass its
/// Host did not answer in costs the row nothing (`watched_rows` lets a
/// reading go after two passes, never reading the Host as exited).
#[tokio::test(flavor = "multi_thread")]
async fn a_row_is_dated_by_its_turns_and_a_silent_pass_costs_it_nothing() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", shows("a", 1, "waiting", 0));
    let mut live = watched.reader().await;
    watched.pass_of(&mut [&mut live]).await;
    assert_eq!(watched.rows(&["a"]).await, [row("a", Some("waiting"))]);

    watched.hosts.show("a", shows("a", 2, "working", 0));
    let before = crate::phone_hub::alerts::now_ms();
    watched.pass_of(&mut [&mut live]).await;
    let rows = watched.rows(&["a"]).await;
    assert_eq!(rows[0].1.as_deref(), Some("working"));
    assert!(rows[0].2.is_some_and(|at| at >= before), "{rows:?}");

    watched.hosts.silence("a");
    watched.pass_of(&mut [&mut live]).await;
    assert_eq!(
        watched.rows(&["a"]).await[0].1.as_deref(),
        Some("working"),
        "one pass without an answer costs the row nothing"
    );
}

/// A reading the rule cannot read takes the row's state away.
#[tokio::test(flavor = "multi_thread")]
async fn what_the_reader_cannot_vouch_for_is_not_served() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", shows("a", 1, "working", 0));
    let mut live = watched.reader().await;
    watched.pass_of(&mut [&mut live]).await;
    assert_eq!(watched.rows(&["a"]).await, [row("a", Some("working"))]);

    // The pass takes any revision; one that orders nothing is not read.
    let mut unreadable = shows("a", 2, "working", 0);
    unreadable["revision"] = "not-a-number".into();
    watched.hosts.show("a", unreadable);
    watched.pass_of(&mut [&mut live]).await;
    assert_eq!(watched.rows(&["a"]).await, [row("a", None)]);
}

/// The screen takes the rows it seats over at its first published layout,
/// not as it attaches; once it leaves, the reader's rows stand again, at
/// once.
#[tokio::test(flavor = "multi_thread")]
async fn a_screens_layout_takes_its_rows_and_gives_them_back() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.add("b", OTHER).await;
    watched.hosts.show("a", shows("a", 1, "working", 0));
    watched.hosts.show("b", shows("b", 1, "working", 0));
    let mut live = watched.reader().await;
    watched.pass_of(&mut [&mut live]).await;
    let _screen = watched.attach_screen().await;
    assert_eq!(
        watched.rows(&["a", "b"]).await,
        [row("a", Some("working")), row("b", Some("working"))],
        "an attached screen that published nothing yet holds no row"
    );
    let kept = watched.hosts.state.phone_hub.kept_layout().await.unwrap();
    kept.publish(SidebarLayout {
        placements: [(
            "a-session".to_owned(),
            SessionPlacement {
                desktop: "Workspace".into(),
                project: "dure".into(),
                title: "A".into(),
                order: 0,
                branch: None,
                presentation: Some(SessionPresentation {
                    display_state: Some("waiting".into()),
                    ..SessionPresentation::default()
                }),
            },
        )]
        .into(),
        desktop_order: vec!["Workspace".into()],
        ..SidebarLayout::default()
    });
    assert_eq!(
        watched.rows(&["a", "b"]).await,
        [row("a", Some("waiting")), row("b", Some("working"))],
        "the screen's row is the screen's; the one it does not seat is the reader's"
    );
    kept.screen_left();
    assert_eq!(
        watched.rows(&["a", "b"]).await,
        [row("a", Some("working")), row("b", Some("working"))]
    );
}

/// While the alert watch's task sits passes out behind a slow push service,
/// the rows still follow the Hosts, and both readers share one batch.
#[tokio::test(flavor = "multi_thread")]
async fn rows_follow_the_hosts_while_the_watch_is_behind() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched
        .hosts
        .show("a", approval("a-terminal", 0, "attention-1"));
    let (open, mut held) = watched.pushes.hold();
    let mut live = watched.reader().await;
    let mut watch = AlertWatch::start(&watched.hosts.state, true, {
        let clock = Arc::clone(&watched.clock);
        Arc::new(move || clock.load(Ordering::SeqCst))
    });
    let _ = watched.hosts.probes();
    watched
        .pass_of(&mut [&mut watch as &mut dyn HostReader, &mut live])
        .await;
    assert_eq!(watched.hosts.probes(), [["a"]], "both read one batch");
    assert_eq!(watched.rows(&["a"]).await, [row("a", Some("blocked"))]);
    // The watch's task is on that approval's push, which is held.
    held.recv().await.unwrap();

    watched.hosts.show("a", shows("a", 2, "working", 0));
    watched
        .pass_of(&mut [&mut watch as &mut dyn HostReader, &mut live])
        .await;
    assert_eq!(
        watched.hosts.probes(),
        [["a"]],
        "the pass is read for the rows"
    );
    assert_eq!(
        watched.rows(&["a"]).await[0].1.as_deref(),
        Some("working"),
        "the watch's task sat this pass out; the rows did not"
    );
    open.send(()).unwrap();
    watch.settled().await;
    *watched.pushes.gate.lock().unwrap() = None;
}

/// Between passes the reader reads the working agents only while no screen
/// is attached and a phone looks: it takes alerts, or asked in the last two
/// minutes. Nudged reads wait for the alert watch, so it takes none.
#[tokio::test(flavor = "multi_thread")]
async fn the_quick_pace_needs_no_screen_and_a_phone_that_looks() {
    let mut watched = Watched::hosting().await;
    watched.quiet_phone();
    watched.hosts.add("a", OTHER).await;
    let mut live = watched.reader().await;
    let _ = watched.rows(&[]).await;
    watched.pass_of(&mut [&mut live]).await;
    let state = &watched.hosts.state;
    assert!(live.reads_between(state, Between::Quick));

    let rows = Arc::clone(&watched.alerting().rows);
    rows.asked(crate::phone_hub::alerts::now_ms() - 2 * 60 * 1_000 - 1);
    assert!(!live.reads_between(state, Between::Quick));
    assert!(
        !live.reads_between(state, Between::Nudged),
        "the watch's alone"
    );

    let _ = watched.rows(&[]).await;
    let _screen = watched.attach_screen().await;
    assert!(!live.reads_between(&watched.hosts.state, Between::Quick));
}

/// The rows' reader serves a phone that takes no alerts what an approval
/// asks, beside the row's `blocked` (S4 design 5).
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_that_takes_no_alerts_reads_what_an_approval_asks() {
    let mut watched = Watched::hosting().await;
    watched.quiet_phone();
    watched.hosts.add("a", OTHER).await;
    watched
        .hosts
        .show("a", asking("a-terminal", "attention-1", "Bash", &BOTH));
    let mut live = watched.reader().await;
    let _ = watched.rows(&[]).await;
    watched.pass_of(&mut [&mut live]).await;
    let [Some(presentation)] = &watched.presentations(&["a"]).await[..] else {
        panic!("the row has no presentation");
    };
    assert_eq!(presentation["displayState"], "blocked");
    assert_eq!(presentation["approval"], asks("attention-1", "Bash", &BOTH));
}

/// The watch and the rows' reader write one store. The watch stopping, as
/// when the phone turns its alerts off, costs the rows nothing: not their
/// state and not their times.
#[tokio::test(flavor = "multi_thread")]
async fn the_watch_stopping_costs_the_rows_nothing() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", shows("a", 1, "waiting", 0));
    let mut live = watched.reader().await;
    let mut watch = AlertWatch::start(&watched.hosts.state, true, {
        let clock = Arc::clone(&watched.clock);
        Arc::new(move || clock.load(Ordering::SeqCst))
    });
    watched
        .pass_of(&mut [&mut watch as &mut dyn HostReader, &mut live])
        .await;
    watched.hosts.show("a", shows("a", 2, "working", 0));
    watched
        .pass_of(&mut [&mut watch as &mut dyn HostReader, &mut live])
        .await;
    let dated = watched.rows(&["a"]).await;
    assert!(dated[0].2.is_some(), "{dated:?}");

    // Caught up, so the next pass is its own and it stops there.
    watch.settled().await;
    watch.on = false;
    watched
        .pass_of(&mut [&mut watch as &mut dyn HostReader, &mut live])
        .await;
    assert_eq!(watched.rows(&["a"]).await, dated);
    watch.settled().await;
}
