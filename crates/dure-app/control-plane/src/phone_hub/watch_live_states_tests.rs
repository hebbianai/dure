//! The hub's reader of the Host pass for its rows (`live_states.rs`), over
//! the watch's harness: a real store and hub, a scripted pass, and the
//! catalog a phone lists (#1246 S4, #1993).

use super::*;
use crate::phone_hub::live_states::{self, LiveStates};
use crate::phone_hub::team_switch::TeamSwitch;
#[cfg(unix)]
use dure_phone_hub::layout::SessionPlacement;

const DAY_MS: u64 = 24 * 60 * 60 * 1_000;

impl Watched {
    /// The rows' reader. It counts by the rows' clock, which is the watch's
    /// ([`Watched::later`]).
    async fn reader(&self) -> LiveStates {
        LiveStates::new()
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
                Arc::new(NoAgentRecovery),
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
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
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
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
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
/// widens the pass; one that asked longer ago, or never, does not. Its ask
/// after a quiet stretch has the pass read at once.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_phone_that_asked_in_the_last_day_gets_its_rows() {
    let mut watched = Watched::hosting().await;
    watched.quiet_phone();
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", shows("a", 1, "working", 0));
    let mut live = watched.reader().await;
    watched.pass_of(&mut [&mut live]).await;
    assert!(watched.hosts.probes().is_empty(), "nobody asked yet");
    let nudges = watched.hosts.state.phone_hub.nudges();
    assert!(!nudges.pass_asked());

    assert_eq!(watched.rows(&["a"]).await, [row("a", None)]);
    assert!(
        nudges.pass_asked(),
        "the ask asks the pass to read at once, not at its next tick"
    );
    watched.pass_of(&mut [&mut live]).await;
    assert_eq!(watched.hosts.probes(), [["a"]]);
    assert_eq!(watched.rows(&["a"]).await, [row("a", Some("working"))]);

    watched.later(Duration::from_millis(DAY_MS + 1));
    watched.pass_of(&mut [&mut live]).await;
    assert!(watched.hosts.probes().is_empty(), "the ask is a day old");
}

/// Every build reads rows, and says so in `phone_hub.status`.
#[test]
fn every_build_lists_that_it_reads_rows() {
    assert!(crate::phone_hub::FEATURES.contains(&live_states::FEATURE));
    assert!(
        crate::phone_hub::features(TeamSwitch::default(), false).contains(&live_states::FEATURE)
    );
}

/// A turn dates its row at the reading that saw it move, and one pass its
/// Host did not answer in costs the row nothing (`watched_rows` lets a
/// reading go after two passes, never reading the Host as exited).
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_row_is_dated_by_its_turns_and_a_silent_pass_costs_it_nothing() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", shows("a", 1, "waiting", 0));
    let mut live = watched.reader().await;
    watched.pass_of(&mut [&mut live]).await;
    assert_eq!(watched.rows(&["a"]).await, [row("a", Some("waiting"))]);

    watched.hosts.show("a", shows("a", 2, "working", 0));
    watched.later(Duration::from_secs(1));
    let before = watched.alerting().rows.now_ms();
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
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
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
#[cfg(unix)]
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
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn rows_follow_the_hosts_while_the_watch_is_behind() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched
        .hosts
        .show("a", approval("a-terminal", 0, "attention-1"));
    let (open, mut held) = watched.pushes.hold();
    let mut live = watched.reader().await;
    let mut watch = AlertWatch::start(&watched.hosts.state, std::sync::Weak::new(), {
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
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn the_quick_pace_needs_no_screen_and_a_phone_that_looks() {
    let mut watched = Watched::hosting().await;
    watched.quiet_phone();
    watched.hosts.add("a", OTHER).await;
    let mut live = watched.reader().await;
    let _ = watched.rows(&[]).await;
    watched.pass_of(&mut [&mut live]).await;
    let state = &watched.hosts.state;
    assert!(live.reads_between(state, Between::Quick));

    watched.later(Duration::from_millis(2 * 60 * 1_000 + 1));
    assert!(!live.reads_between(state, Between::Quick));
    assert!(
        !live.reads_between(state, Between::Nudged),
        "the watch's alone"
    );

    #[cfg(unix)]
    {
        let _ = watched.rows(&[]).await;
        let _screen = watched.attach_screen().await;
        assert!(!live.reads_between(&watched.hosts.state, Between::Quick));
    }
}

/// The rows' reader serves a phone that takes no alerts what an approval
/// asks, beside the row's `blocked` (S4 design 5).
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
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

/// The same reader serves what a question asks, beside the row's `input`
/// (#2011).
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_phone_reads_what_a_question_asks() {
    let mut watched = Watched::hosting().await;
    watched.quiet_phone();
    watched.hosts.add("a", OTHER).await;
    let asked = json!([{ "question": "Which database?", "options": [{ "label": "PostgreSQL" }, { "label": "SQLite" }] }]);
    let mut waiting = question("a-terminal", 0, "attention-1");
    waiting["question_request"] = json!({ "questions": asked });
    watched.hosts.show("a", waiting);
    let mut live = watched.reader().await;
    let _ = watched.rows(&[]).await;
    watched.pass_of(&mut [&mut live]).await;
    let [Some(presentation)] = &watched.presentations(&["a"]).await[..] else {
        panic!("the row has no presentation");
    };
    assert_eq!(presentation["displayState"], "input");
    assert_eq!(
        presentation["question"],
        json!({ "attentionId": "attention-1", "request": { "questions": asked } })
    );
}

/// The watch and the rows' reader write one store. The watch stopping, as
/// when the phone turns its alerts off, costs the rows nothing: not their
/// state and not their times.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn the_watch_stopping_costs_the_rows_nothing() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", shows("a", 1, "waiting", 0));
    let mut live = watched.reader().await;
    let mut watch = AlertWatch::start(&watched.hosts.state, std::sync::Weak::new(), {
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

/// What recovery did for this backend's agents when a test read it.
struct Recorded(dure_phone_hub::watched_rows::Recovery);

impl dure_phone_hub::host::AgentRecovery for Recorded {
    fn read(&self, _: Duration) -> dure_phone_hub::watched_rows::Recovery {
        self.0.clone()
    }
}

impl Watched {
    /// The row of the Agent `name` as a phone lists it, with what recovery
    /// does for it, read as the hub's catalog reads it at the watch's time.
    async fn listing(&self, name: &str) -> SessionPresentation {
        let mut recovery = crate::phone_hub::recovery::recovery(
            &self.hosts.state,
            self.clock.load(Ordering::SeqCst),
        )
        .await;
        recovery.wait_for_leads =
            crate::phone_hub::lead_wait::wait_for_leads(&self.hosts.state, Duration::from_secs(10))
                .await;
        let sessions = {
            let hosting = self.hosts.state.phone_hub.hosting.lock().await;
            let hosting = hosting.as_ref().expect("the hub hosts");
            hosting.local_sessions(
                Arc::new(Census(vec![listed(name)])),
                hosting.kept.layout(),
                Arc::new(NoUnplacedAgents),
                Arc::new(Recorded(recovery)),
            )
        };
        let mut catalog: HubCatalog = tokio::task::spawn_blocking(move || sessions.catalog())
            .await
            .unwrap();
        catalog.sessions.remove(0).presentation.unwrap_or_default()
    }

    /// The row of `name`'s state word and the two sign-in flags beside it.
    async fn signing(&self, name: &str) -> (Option<String>, Option<bool>, Option<bool>) {
        let row = self.listing(name).await;
        (row.display_state, row.signed_out, row.switching_account)
    }
}

/// A sign-out recovery is moving reads connecting, switching account, and
/// raises no alert, for as long as each other: both count its grace from
/// the readers' one first sight of it. Here the rows' reader saw it 30 s
/// before the watch first read the agent (S4 design 7).
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_sign_out_recovery_is_moving_reads_switching_and_raises_no_alert() {
    let mut watched = Watched::new().await;
    watched.hosts.add("r", RECOVERING).await;
    watched.hosts.converse("r").await;
    watched.hosts.show("r", signed_out("attention-1"));
    let mut live = watched.reader().await;
    watched.pass_of(&mut [&mut live]).await;
    let switching = (Some("connecting".to_owned()), None, Some(true));
    assert_eq!(watched.signing("r").await, switching);
    assert_eq!(watched.pushes.take(), [], "the watch has not read it");

    watched.later(Duration::from_secs(30));
    assert_eq!(watched.pass().await, [], "recovery has 15 s left");
    assert_eq!(watched.signing("r").await, switching);

    watched.later(Duration::from_secs(15));
    assert_eq!(
        watched.pass().await,
        [alert("input", "r", "r-terminal:attention:attention-1")],
        "the grace counts from the rows' first sight"
    );
    assert_eq!(
        watched.signing("r").await,
        (Some("input".to_owned()), Some(true), None)
    );
}

/// When recovery continues an agent after its usage limit resets reaches
/// its row beside the Host's `error`, as the desktop's screen publishes it:
/// the phone then leaves the error out of Needs you (S4 design 1).
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_row_says_when_recovery_continues_its_agent() {
    let mut watched = Watched::new().await;
    let store = &watched.hosts.state.store;
    let policy = store
        .provider_recovery_policy(&ProviderIdV1::new(RECOVERING).unwrap())
        .await
        .unwrap()
        .unwrap();
    store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: policy.schema_version,
                provider_id: policy.provider_id,
                expected_revision: policy.revision,
                idempotency_key: "continue-after-reset".into(),
                enabled: false,
                accounts: Vec::new(),
                continue_after_reset: true,
                groups: policy.groups,
                go_on_with: None,
                terminals_go_on_with: None,
            },
            150,
        )
        .await
        .unwrap();
    let agent_id = watched.hosts.add("r", RECOVERING).await;
    let limit = AgentNativeTurnFailureV1 {
        terminal_epoch: "r-terminal".into(),
        attention_id: "attention-1".into(),
        reason: AgentTurnFailureReasonV1::UsageLimit,
        observed_at_ms: 200,
        turn_completed_count: Some(0),
        limit_resets_at_ms: Some(10_000),
        source_credential_generation: None,
        go_on_window: None,
    };
    let store = &watched.hosts.state.store;
    store
        .prepare_agent_recovery(&agent_id, 300, Some((&limit).into()))
        .await
        .unwrap()
        .unwrap();
    let waits = store.agent_recovery_waits().await.unwrap();
    assert_eq!(waits.len(), 1, "{waits:?}");
    let resume_at_ms = u64::try_from(waits[0].resume_at_ms).unwrap();

    watched
        .hosts
        .show("r", state("r-terminal", 0, Some(("error", "attention-1"))));
    let mut live = watched.reader().await;
    watched.pass_of(&mut [&mut live]).await;
    let row = watched.listing("r").await;
    assert_eq!(row.display_state.as_deref(), Some("error"));
    assert_eq!(row.continues_at_ms, Some(resume_at_ms));

    // An agent recovery does not wait for is said nothing of.
    watched.hosts.add("a", OTHER).await;
    watched
        .hosts
        .show("a", state("a-terminal", 0, Some(("error", "attention-1"))));
    watched.pass_of(&mut [&mut live]).await;
    let row = watched.listing("a").await;
    assert_eq!(row.display_state.as_deref(), Some("error"));
    assert_eq!(row.continues_at_ms, None);
}

/// With no screen, a phone's row says that a worker's request is its lead's
/// to answer for a minute from when it began, and no longer once the lead
/// can't answer it (#4149).
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_row_says_that_a_worker_waits_for_its_lead() {
    let mut watched = Watched::with_a_worker().await;
    watched.quiet_phone();
    let mut live = watched.reader().await;
    let mut asks = state(
        "worker-terminal",
        0,
        Some(("approval_required", "attention-1")),
    );
    asks["attention_since_unix_ms"] = watched.clock.load(Ordering::SeqCst).into();
    asks["revision"] = "2".into();
    watched.hosts.show("worker", asks);
    watched.hosts.show("lead", shows("lead", 2, "working", 0));
    // A phone asks, so the rows are read.
    watched.listing("worker").await;
    let said = |row: SessionPresentation| (row.display_state, row.waits_for_lead);
    let blocked = || Some("blocked".to_owned());

    watched.later(40 * SECOND);
    watched.pass_of(&mut [&mut live]).await;
    assert_eq!(
        said(watched.listing("worker").await),
        (blocked(), Some(true))
    );
    assert_eq!(watched.listing("lead").await.waits_for_lead, None);
    watched.later(19 * SECOND);
    watched.pass_of(&mut [&mut live]).await;
    assert_eq!(
        said(watched.listing("worker").await),
        (blocked(), Some(true))
    );

    watched.later(SECOND);
    assert_eq!(said(watched.listing("worker").await), (blocked(), None));

    // The next request is its lead's again, until the lead fails.
    let mut next = state(
        "worker-terminal",
        0,
        Some(("approval_required", "attention-2")),
    );
    next["attention_since_unix_ms"] = watched.clock.load(Ordering::SeqCst).into();
    next["revision"] = "3".into();
    watched.hosts.show("worker", next);
    watched.pass_of(&mut [&mut live]).await;
    assert_eq!(
        said(watched.listing("worker").await),
        (blocked(), Some(true))
    );
    let mut failed = state("lead-terminal", 0, Some(("error", "failed-1")));
    failed["revision"] = "3".into();
    watched.hosts.show("lead", failed);
    watched.pass_of(&mut [&mut live]).await;
    assert_eq!(said(watched.listing("worker").await), (blocked(), None));

    // The person was called for it: it stays theirs once the lead works again.
    watched.pass().await;
    watched.hosts.show("lead", shows("lead", 4, "working", 0));
    watched.pass_of(&mut [&mut live]).await;
    assert_eq!(said(watched.listing("worker").await), (blocked(), None));
}
