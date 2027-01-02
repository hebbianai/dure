//! What the hub's own readers read, as this box's catalog serves it (#1246
//! S4, #1993).

use super::*;
use crate::host::remote_box_fixtures::{REMOTE_BOX, rows_of, sessions_reaching};
use crate::host::{ListedBox, LocalBox, RemoteBoxes, RemoteGateway};
use crate::layout::{RemoteHost, SessionPlacement, SidebarLayout};
use crate::server::{CatalogSource as _, LocalSessions};
use crate::test_hub::BOX_ID;
use dure_hub_protocol::catalog::{HubCatalog, HubCatalogEntry, SessionRead};
use hmux_client::{ClientError, LocalSessionCatalog, SessionDescriptor};
use hmux_session_protocol::AgentApprovalChoice;
use serde_json::{Value, json};
use std::time::Duration;

const WORKSPACE: &str = "workspace";
const EPOCH: &str = "terminal";
const T0: u64 = 1_765_000_000_000;

/// A Host reading of the generation `epoch`, at the Host's `revision`.
fn reading(epoch: &str, activity: &str, attention: &str, turns: u64) -> Reading {
    let mut state = json!({
        "terminal_epoch": epoch,
        "lifecycle": "running",
        "activity": activity,
        "attention": attention,
        "turn_completed_count": turns.to_string(),
    });
    if attention != "none" {
        state["attention_id"] = "attention-1".into();
    }
    serde_json::from_value(state).unwrap()
}

fn idle(turns: u64) -> Reading {
    reading(EPOCH, "waiting", "none", turns)
}

fn working(turns: u64) -> Reading {
    reading(EPOCH, "working", "none", turns)
}

struct Rows {
    layout: Arc<LayoutState>,
    rows: Arc<WatchedRows>,
}

impl Rows {
    fn new() -> Self {
        let layout = Arc::new(LayoutState::default());
        let rows = Arc::new(WatchedRows::new(Arc::clone(&layout)));
        Self { layout, rows }
    }

    fn read(&self, key: &str, revision: u64, reading: Reading, now_ms: u64) {
        self.asking(key, revision, reading, None, now_ms);
    }

    fn asking(
        &self,
        key: &str,
        revision: u64,
        reading: Reading,
        approval: Option<SessionApproval>,
        now_ms: u64,
    ) {
        let terminal_epoch = reading.terminal_epoch.clone();
        self.rows.read(Read {
            key,
            agent_id: &agent(key),
            workspace_id: WORKSPACE,
            terminal_epoch: &terminal_epoch,
            revision,
            reading,
            approval,
            question: None,
            now_ms,
        });
    }

    /// The row of `key` in this box's catalog, as a build that lists
    /// `live_states.v1` serves it at `now_ms`.
    fn served(&self, key: &str, now_ms: u64) -> Option<SessionPresentation> {
        self.served_by(key, now_ms, true)
    }

    fn served_by(&self, key: &str, now_ms: u64, states: bool) -> Option<SessionPresentation> {
        self.serving(key, now_ms, states, &Recovery::default())
    }

    /// As [`Self::served`], with what `recovery` does for the agents.
    fn served_with(
        &self,
        key: &str,
        now_ms: u64,
        recovery: &Recovery,
    ) -> Option<SessionPresentation> {
        self.serving(key, now_ms, true, recovery)
    }

    fn serving(
        &self,
        key: &str,
        now_ms: u64,
        states: bool,
        recovery: &Recovery,
    ) -> Option<SessionPresentation> {
        let mut rows = vec![row(key)];
        self.rows.serve(
            &mut rows,
            &self.layout.get_with_screen().1,
            now_ms,
            states,
            recovery,
            None,
        );
        rows.remove(0).presentation
    }
}

/// The Agent the readers read in the session `key`.
fn agent(key: &str) -> String {
    format!("{key}-agent")
}

/// This box's catalog row of `key`, in the generation the readings name.
fn row(key: &str) -> HubCatalogEntry {
    let mut session = crate::test_hub::descriptor();
    session.session_id = key.into();
    session.workspace_id = WORKSPACE.into();
    session.terminal_epoch = EPOCH.into();
    crate::catalog::entry_from(&session, BOX_ID, "Laptop", None)
}

/// A layout that seats `keys`.
fn seating(keys: &[&str]) -> SidebarLayout {
    SidebarLayout {
        placements: keys
            .iter()
            .enumerate()
            .map(|(order, key)| {
                let seat = SessionPlacement {
                    desktop: "Dure".into(),
                    project: "repo".into(),
                    title: (*key).into(),
                    order: u32::try_from(order).unwrap(),
                    branch: None,
                    presentation: None,
                };
                ((*key).to_owned(), seat)
            })
            .collect(),
        ..SidebarLayout::default()
    }
}

fn state(presentation: Option<&SessionPresentation>) -> Option<&str> {
    presentation.and_then(|presentation| presentation.display_state.as_deref())
}

/// With no screen, a reading fills the row's state, and a turn its activity
/// time, at the reading that saw it move.
#[test]
fn a_reading_fills_the_rows_state_and_activity_with_no_screen() {
    let rows = Rows::new();
    rows.read("a", 1, idle(0), T0);
    let served = rows.served("a", T0).unwrap();
    assert_eq!(served.display_state.as_deref(), Some("waiting"));
    assert_eq!(served.activity_at, None, "a first reading dates nothing");
    let mut manual = idle(0);
    manual.compacting_since_unix_ms = Some(T0);
    rows.read("b", 1, manual, T0);
    let served = rows.served("b", T0).unwrap();
    assert_eq!(served.display_state.as_deref(), Some("waiting"));
    assert_eq!(served.compacting_since_ms, Some(T0));

    rows.read("a", 2, working(0), T0 + 5_000);
    let served = rows.served("a", T0 + 5_000).unwrap();
    assert_eq!(served.display_state.as_deref(), Some("working"));
    assert_eq!(served.activity_at, Some(T0 + 5_000));
    let mut compacting = working(0);
    compacting.compacting_since_unix_ms = Some(T0 + 6_000);
    rows.read("a", 3, compacting, T0 + 6_000);
    let served = rows.served("a", T0 + 6_000).unwrap();
    assert_eq!(served.compacting_since_ms, Some(T0 + 6_000));
    assert_eq!(served.activity_at, Some(T0 + 5_000));
    rows.read("a", 4, working(0), T0 + 7_000);
    assert_eq!(
        rows.served("a", T0 + 7_000).unwrap().compacting_since_ms,
        None
    );
}

/// The flags beside the state are the rule's, as a screen would publish
/// them.
#[test]
fn the_flags_beside_the_state_are_served() {
    let rows = Rows::new();
    let mut sign_in = reading(EPOCH, "waiting", "input_required", 0);
    sign_in.startup_gate = Some(hmux_session_protocol::AgentStartupGate::Login);
    rows.read("a", 1, sign_in, T0);
    let served = rows.served("a", T0).unwrap();
    assert_eq!(served.display_state.as_deref(), Some("input"));
    assert_eq!(served.signed_out, Some(true));
    assert_eq!(served.switching_account, None);
    assert_eq!(served.terminal_dialog, None);
    assert_eq!(served.held_prompts, None);
}

/// A running Host at the provider's sign-in, as the episode
/// `attention_id`.
fn signed_out(attention_id: &str) -> Reading {
    let mut reading = reading(EPOCH, "waiting", "input_required", 0);
    reading.startup_gate = Some(hmux_session_protocol::AgentStartupGate::Login);
    reading.attention_id = Some(attention_id.to_owned());
    reading
}

/// Recovery's record of the agent read in `key`: it moves an expired
/// sign-in in the readings' generation, has taken `moving` and stopped on
/// `stopped`.
fn moves(key: &str, moving: Option<&str>, stopped: Option<&str>) -> Recovery {
    Recovery {
        sign_out_moves: [(
            agent(key),
            row_state::SignOutMove {
                terminal_epoch: EPOCH.into(),
                moving_attention_id: moving.map(str::to_owned),
                stopped_attention_id: stopped.map(str::to_owned),
            },
        )]
        .into(),
        ..Recovery::default()
    }
}

/// A row's state word and the two sign-in flags beside it.
fn signing(served: Option<SessionPresentation>) -> (Option<String>, Option<bool>, Option<bool>) {
    let served = served.expect("a served row");
    (
        served.display_state,
        served.signed_out,
        served.switching_account,
    )
}

fn connecting_to_switch() -> (Option<String>, Option<bool>, Option<bool>) {
    (Some("connecting".into()), None, Some(true))
}

fn signed_out_waits() -> (Option<String>, Option<bool>, Option<bool>) {
    (Some("input".into()), Some(true), None)
}

/// A sign-out recovery lists and has not taken reads connecting, switching
/// account, for 45 s from the readers' first sight of it; then it waits for
/// a person. With no record, it waits at once (design 7).
#[test]
fn a_sign_out_recovery_lists_reads_switching_for_its_grace() {
    let rows = Rows::new();
    let listed = moves("a", None, None);
    rows.read("a", 1, signed_out("attention-1"), T0);
    assert_eq!(
        signing(rows.served_with("a", T0, &listed)),
        connecting_to_switch()
    );
    assert_eq!(
        signing(rows.served_with("a", T0, &Recovery::default())),
        signed_out_waits()
    );

    rows.read("a", 1, signed_out("attention-1"), T0 + 30_000);
    assert_eq!(
        signing(rows.served_with("a", T0 + 44_999, &listed)),
        connecting_to_switch()
    );
    assert_eq!(
        signing(rows.served_with("a", T0 + 45_000, &listed)),
        signed_out_waits(),
        "the grace counts from the first sight, not the last reading"
    );
}

/// A sign-out recovery took reads switching however long it takes; the one
/// it stopped on waits at once, and so does one in another generation or of
/// another agent.
#[test]
fn a_sign_out_recovery_took_reads_switching_until_it_stops() {
    let rows = Rows::new();
    rows.read("a", 1, signed_out("attention-1"), T0);
    rows.read("a", 1, signed_out("attention-1"), T0 + 59_000);
    let took = moves("a", Some("attention-1"), None);
    assert_eq!(
        signing(rows.served_with("a", T0 + 60_000, &took)),
        connecting_to_switch()
    );

    let stopped = moves("a", None, Some("attention-1"));
    assert_eq!(
        signing(rows.served_with("a", T0 + 60_000, &stopped)),
        signed_out_waits()
    );

    let mut elsewhere = moves("a", Some("attention-1"), None);
    for move_ in elsewhere.sign_out_moves.values_mut() {
        move_.terminal_epoch = "terminal-2".into();
    }
    assert_eq!(
        signing(rows.served_with("a", T0 + 60_000, &elsewhere)),
        signed_out_waits()
    );
    assert_eq!(
        signing(rows.served_with("a", T0 + 60_000, &moves("b", Some("attention-1"), None))),
        signed_out_waits()
    );
}

/// The first sight of a sign-out stands while the readings show that
/// episode, whatever their revision. Another episode, or one seen again after
/// a reading that showed none, is seen anew.
#[test]
fn a_sign_outs_first_sight_stands_while_its_episode_does() {
    let rows = Rows::new();
    let first = signed_out("attention-1");
    assert_eq!(rows.rows.wait_age("a", &first, T0), 0, "never read");
    rows.read("a", 1, first.clone(), T0);
    rows.read("a", 2, first.clone(), T0 + 30_000);
    assert_eq!(rows.rows.wait_age("a", &first, T0 + 45_000), 45_000);
    assert_eq!(
        signing(rows.served_with("a", T0 + 45_000, &moves("a", None, None))),
        signed_out_waits()
    );

    let second = signed_out("attention-2");
    assert_eq!(
        rows.rows.wait_age("a", &second, T0 + 50_000),
        0,
        "the store holds another episode"
    );
    rows.read("a", 3, second.clone(), T0 + 50_000);
    assert_eq!(rows.rows.wait_age("a", &second, T0 + 60_000), 10_000);
    assert_eq!(rows.rows.wait_age("a", &first, T0 + 60_000), 0);

    rows.read("a", 4, idle(0), T0 + 65_000);
    rows.read("a", 5, second.clone(), T0 + 70_000);
    assert_eq!(rows.rows.wait_age("a", &second, T0 + 75_000), 5_000);
    assert_eq!(rows.rows.wait_age("a", &idle(0), T0 + 75_000), 0);
}

/// A wait began when its Host says, and at the latest when it was first read:
/// a Host that says nothing, or whose clock is ahead, counts from there.
#[test]
fn a_wait_began_when_its_host_says_and_no_later_than_it_was_read() {
    let rows = Rows::new();
    let wait = |since: Option<u64>| Reading {
        attention_since_unix_ms: since,
        ..blocked()
    };
    rows.read("a", 1, wait(None), T0);
    let began = |since| rows.rows.wait_began_ms("a", &wait(since), T0 + 30_000);
    assert_eq!(began(None), T0);
    assert_eq!(began(Some(T0 - 40_000)), T0 - 40_000);
    assert_eq!(began(Some(T0 + 3_600_000)), T0);
}

/// A row let go keeps its sign-out's first sight, so the grace still ends:
/// one let go for newer rows, for a reading the rule cannot read, or while
/// nobody writes. A complete pass that no longer lists the agent lets go of
/// it too.
#[test]
fn a_sign_outs_first_sight_outlasts_its_row() {
    let rows = Rows::new();
    let sign_out = signed_out("attention-1");
    rows.read("a", 1, sign_out.clone(), T0);
    for other in 0..MAX_HELD {
        rows.read(&format!("other-{other}"), 1, idle(0), T0 + 1_000);
    }
    assert_eq!(rows.served("a", T0 + 1_000), None, "let go for newer rows");
    rows.read("a", 1, sign_out.clone(), T0 + 30_000);
    assert_eq!(rows.rows.wait_age("a", &sign_out, T0 + 45_000), 45_000);
    assert_eq!(
        signing(rows.served_with("a", T0 + 45_000, &moves("a", None, None))),
        signed_out_waits()
    );

    rows.rows.forget("a");
    assert_eq!(
        rows.served("a", T0 + 45_000),
        None,
        "let go of what it read"
    );
    rows.read("a", 2, sign_out.clone(), T0 + 50_000);
    assert_eq!(rows.rows.wait_age("a", &sign_out, T0 + 50_000), 50_000);

    rows.rows.joins(Writer::Rows);
    rows.rows.leaves(Writer::Rows);
    assert_eq!(rows.served("a", T0 + 50_000), None, "nobody writes");
    rows.read("a", 3, sign_out.clone(), T0 + 55_000);
    assert_eq!(rows.rows.wait_age("a", &sign_out, T0 + 55_000), 55_000);

    rows.rows.keep_only(&BTreeSet::new());
    assert_eq!(rows.rows.wait_age("a", &sign_out, T0 + 55_000), 0);
}

/// An agent that waits to go on after a passing fault reads waiting, with why
/// it was cut off and, unless it waits for the provider, when it goes on
/// (#4529). A wait listed for one that finished a turn since says nothing.
#[test]
fn a_wait_after_a_passing_fault_is_served_as_a_quiet_row() {
    let rows = Rows::new();
    rows.read("a", 1, cut_off(), T0);
    let waits = |continues_at_ms| Recovery {
        fault_waits: [(
            agent("a"),
            FaultWait {
                fault: SessionRecoveryFault {
                    cause: Some("overloaded".into()),
                    attempt_id: None,
                },
                continues_at_ms,
            },
        )]
        .into(),
        ..Recovery::default()
    };
    let serve = |recovery: &Recovery| {
        let shown = rows.served_with("a", T0, recovery).unwrap();
        let cause = shown.recovery_fault.map(|fault| fault.cause.unwrap());
        (shown.display_state.unwrap(), shown.continues_at_ms, cause)
    };
    let timed = waits(Some(T0 + 15_000));
    let overloaded = Some("overloaded".to_owned());
    assert_eq!(
        serve(&timed),
        ("waiting".into(), Some(T0 + 15_000), overloaded.clone())
    );
    assert_eq!(serve(&waits(None)), ("waiting".into(), None, overloaded));

    rows.read("a", 2, idle(1), T0);
    assert_eq!(serve(&timed), ("waiting".into(), None, None));
}

/// A failed turn waits for what recovery says of it only where recovery was
/// read and can tell its provider's faults apart; what it said then holds.
#[test]
fn a_failed_turn_is_an_error_once_recovery_says_so() {
    let rows = Rows::new();
    rows.read("a", 1, cut_off(), T0);
    rows.read("a", 1, cut_off(), T0 + 50_000);
    let state = |provider: &str, now_ms: u64, over: Option<Option<bool>>| {
        let recovery = Recovery {
            faults_over: over.map(|over| {
                let over = over.map(|went_on| {
                    let over = row_state::FaultOver {
                        terminal_epoch: EPOCH.into(),
                        attention_id: "attention-1".into(),
                        went_on,
                    };
                    (agent("a"), over)
                });
                over.into_iter().collect()
            }),
            ..Recovery::default()
        };
        let mut listed = vec![row("a")];
        listed[0].provider_id = provider.into();
        let screen = rows.layout.get_with_screen().1;
        rows.rows
            .serve(&mut listed, &screen, now_ms, true, &recovery, None);
        listed
            .remove(0)
            .presentation
            .unwrap()
            .display_state
            .unwrap()
    };
    let (soon, late) = (T0 + 1_000, T0 + 50_000);
    assert_eq!(state("claude", soon, Some(None)), "waiting");
    assert_eq!(state("claude", late, Some(None)), "error");
    assert_eq!(state("codex", soon, Some(None)), "waiting");
    assert_eq!(state("gemini", soon, Some(None)), "error");
    assert_eq!(state("claude", soon, None), "error");
    assert_eq!(state("claude", soon, Some(Some(false))), "error");
    assert_eq!(state("claude", late, Some(Some(true))), "waiting");
}

/// A turn that settled on a provider error.
fn cut_off() -> Reading {
    let mut failed = reading(EPOCH, "waiting", "error", 0);
    failed.turn_failure = Some(hmux_session_protocol::AgentTurnFailure::ProviderError);
    failed
}

/// When recovery continues the agent after its usage limit resets is served
/// beside its state, as the desktop's screen publishes it: only on the row
/// of that agent, only with states, and never on a row the screen holds.
#[test]
fn when_recovery_continues_is_served_beside_the_state() {
    let rows = Rows::new();
    rows.read("a", 1, reading(EPOCH, "waiting", "error", 0), T0);
    let waits = Recovery {
        continues_at_ms: [(agent("a"), T0 + 3_600_000)].into(),
        held: [(agent("a"), ("outside_group".into(), Some("Work".into())))].into(),
        ..Recovery::default()
    };
    let served = rows.served_with("a", T0, &waits).unwrap();
    assert_eq!(served.display_state.as_deref(), Some("error"));
    assert_eq!(served.continues_at_ms, Some(T0 + 3_600_000));
    assert_eq!(served.held_reason.as_deref(), Some("outside_group"));
    assert_eq!(served.held_account.as_deref(), Some("Work"));

    let another = Recovery {
        continues_at_ms: [(agent("b"), T0 + 3_600_000)].into(),
        ..Recovery::default()
    };
    let served_a = rows.served_with("a", T0, &another).unwrap();
    assert_eq!(served_a.continues_at_ms, None);
    assert_eq!(served_a.held_reason, None);
    assert_eq!(served_a.held_account, None);
    // A row a build without live states serves, for its approval.
    rows.asking("b", 1, blocked(), Some(asks("attention-1")), T0);
    let waits_b = Recovery {
        continues_at_ms: [(agent("b"), T0 + 3_600_000)].into(),
        ..moves("b", Some("attention-1"), None)
    };
    let served = rows.serving("b", T0, false, &waits_b).unwrap();
    assert!(served.approval.is_some());
    assert_eq!(
        (served.display_state, served.continues_at_ms),
        (None, None),
        "a build without live states serves no recovery"
    );

    rows.layout.publish(seating(&["a"]));
    assert_eq!(rows.served_with("a", T0, &waits), None);
}

/// Issue #2056: beside its state, a row says how far its agent was read,
/// by the backend's mark in the generation the reading is of: a mark in
/// another generation says nothing of this one, and nor does a host that
/// keeps no marks. A row the screen holds is the screen's, and a row whose
/// seat names another agent says nothing: the phone marks the one it names.
#[test]
fn a_row_says_how_far_it_was_read_by_the_backends_marks() {
    let rows = Rows::new();
    rows.read("a", 1, idle(3), T0);
    let seated = |agent: Option<&str>, marks: Option<&crate::agent_read::Marks>| {
        let mut served = row("a");
        served.presentation = agent.map(|agent| SessionPresentation {
            agent_id: Some(agent.to_owned()),
            ..SessionPresentation::default()
        });
        let mut served = vec![served];
        rows.rows.serve(
            &mut served,
            &rows.layout.get_with_screen().1,
            T0,
            true,
            &Recovery::default(),
            marks,
        );
        served.remove(0).presentation.and_then(|shown| shown.read)
    };
    let read = |marks: Option<&crate::agent_read::Marks>| seated(None, marks);
    let at = |count: &str, read_through: u64| -> crate::agent_read::Marks {
        [(agent("a"), [(count.to_owned(), read_through)].into())].into()
    };
    assert_eq!(
        read(Some(&at(EPOCH, 2))),
        Some(SessionRead {
            terminal_epoch: EPOCH.into(),
            turns: 3,
            read_through: Some(2),
        })
    );
    assert_eq!(
        read(Some(&at("terminal-before", 3))),
        Some(SessionRead {
            terminal_epoch: EPOCH.into(),
            turns: 3,
            read_through: None,
        })
    );
    assert_eq!(read(None), None, "a host that keeps no marks");
    assert_eq!(
        seated(Some(&agent("a")), Some(&at(EPOCH, 2)))
            .unwrap()
            .read_through,
        Some(2)
    );
    assert_eq!(seated(Some("another-agent"), Some(&at(EPOCH, 2))), None);
    assert_eq!(rows.served("a", T0).unwrap().read, None);

    rows.layout.publish(seating(&["a"]));
    assert_eq!(read(Some(&at(EPOCH, 2))), None, "the screen's row");
}

/// A turn dates the row once: a reading that shows nothing new keeps the
/// time, and the turn's end dates it again.
#[test]
fn a_turn_dates_its_row_once() {
    let rows = Rows::new();
    rows.read("a", 1, idle(0), T0);
    rows.read("a", 2, working(0), T0 + 1_000);
    rows.read("a", 3, working(0), T0 + 2_000);
    assert_eq!(
        rows.served("a", T0 + 2_000).unwrap().activity_at,
        Some(T0 + 1_000)
    );
    rows.read("a", 4, idle(1), T0 + 3_000);
    assert_eq!(
        rows.served("a", T0 + 3_000).unwrap().activity_at,
        Some(T0 + 3_000)
    );
    rows.read("a", 4, idle(1), T0 + 18_000);
    assert_eq!(
        rows.served("a", T0 + 18_000).unwrap().activity_at,
        Some(T0 + 3_000)
    );
}

/// A new Host generation starts with no time: its first reading began
/// before anyone read it.
#[test]
fn a_new_generation_dates_nothing() {
    let rows = Rows::new();
    rows.read("a", 1, idle(0), T0);
    rows.read("a", 2, working(0), T0 + 1_000);
    rows.read(
        "a",
        1,
        reading("terminal-2", "working", "none", 0),
        T0 + 2_000,
    );
    let mut row = row("a");
    row.terminal_epoch = "terminal-2".into();
    let mut served = vec![row];
    rows.rows.serve(
        &mut served,
        &rows.layout.get_with_screen().1,
        T0 + 2_000,
        true,
        &Recovery::default(),
        None,
    );
    let served = served.remove(0).presentation.unwrap();
    assert_eq!(served.display_state.as_deref(), Some("working"));
    assert_eq!(served.activity_at, None);
}

/// An older revision of the same generation is not news, and the same one
/// read again keeps the row fresh without dating it.
#[test]
fn readings_count_in_the_hosts_order() {
    let rows = Rows::new();
    rows.read("a", 5, working(0), T0);
    rows.read("a", 4, idle(1), T0 + 1_000);
    assert_eq!(
        state(rows.served("a", T0 + 1_000).as_ref()),
        Some("working")
    );
    rows.read("a", 5, working(0), T0 + 30_000);
    assert_eq!(
        state(rows.served("a", T0 + 60_000).as_ref()),
        Some("working")
    );
    assert_eq!(rows.served("a", T0 + 60_000).unwrap().activity_at, None);
}

/// Only a fresh reading of the row's own generation and workspace is
/// served. Without one, nothing is invented: no state, and never exited.
#[test]
fn nothing_is_invented_for_a_row_the_reader_cannot_vouch_for() {
    let rows = Rows::new();
    rows.read("stale", 1, working(0), T0);
    assert_eq!(
        rows.served("stale", T0 + FRESH_MS),
        rows.served("stale", T0)
    );
    assert_eq!(rows.served("stale", T0 + FRESH_MS + 1), None);

    rows.read(
        "old-generation",
        1,
        reading("terminal-0", "working", "none", 0),
        T0,
    );
    assert_eq!(rows.served("old-generation", T0), None);

    rows.rows.read(Read {
        key: "elsewhere",
        agent_id: "elsewhere-agent",
        workspace_id: "another-workspace",
        terminal_epoch: EPOCH,
        revision: 1,
        reading: working(0),
        approval: None,
        question: None,
        now_ms: T0,
    });
    assert_eq!(rows.served("elsewhere", T0), None);

    // A Host whose state names another generation than its binding does.
    rows.rows.read(Read {
        key: "misnamed",
        agent_id: "misnamed-agent",
        workspace_id: WORKSPACE,
        terminal_epoch: EPOCH,
        revision: 1,
        reading: reading("terminal-0", "working", "none", 0),
        approval: None,
        question: None,
        now_ms: T0,
    });
    assert_eq!(rows.served("misnamed", T0), None);

    assert_eq!(rows.served("never-read", T0), None);

    rows.read("forgotten", 1, working(0), T0);
    rows.rows.forget("forgotten");
    assert_eq!(rows.served("forgotten", T0), None);
}

/// An exit the Host reported is the Host's fact, and is served as one.
#[test]
fn an_exit_the_host_reported_is_served() {
    let rows = Rows::new();
    let mut exited = idle(2);
    exited.lifecycle = hmux_session_protocol::AgentRuntimeLifecycle::Exited;
    rows.read("a", 1, exited, T0);
    assert_eq!(state(rows.served("a", T0).as_ref()), Some("exited"));
}

/// The screen's first published layout takes the rows it seats over,
/// whole. Before it (a kept layout, as while a screen attaches) and after it
/// leaves, the reader's stand. A row it does not seat keeps the reader's.
#[test]
fn a_screens_published_layout_takes_its_rows_over_whole() {
    let rows = Rows::new();
    rows.layout.set(seating(&["a"]));
    rows.read("a", 1, working(0), T0);
    rows.read("b", 1, working(0), T0);
    assert_eq!(state(rows.served("a", T0).as_ref()), Some("working"));

    rows.layout.publish(seating(&["a"]));
    assert_eq!(
        rows.served("a", T0),
        None,
        "the screen's row is left as it is"
    );
    assert_eq!(state(rows.served("b", T0).as_ref()), Some("working"));

    rows.layout.set(seating(&["a"]).kept());
    assert_eq!(state(rows.served("a", T0).as_ref()), Some("working"));
}

/// A turn the screen dated is not dated again: not while the screen held
/// the row, and not at the first reading after it, so a result the person
/// dismissed does not come back when the app quits.
#[test]
fn a_turn_the_screen_held_is_never_dated_again() {
    let rows = Rows::new();
    rows.read("a", 1, idle(0), T0);
    rows.read("a", 2, working(0), T0 + 1_000);
    assert_eq!(
        rows.served("a", T0 + 1_000).unwrap().activity_at,
        Some(T0 + 1_000)
    );

    rows.layout.publish(seating(&["a"]));
    rows.read("a", 3, idle(1), T0 + 2_000);
    rows.layout.set(seating(&["a"]).kept());
    assert_eq!(rows.served("a", T0 + 2_000).unwrap().activity_at, None);

    rows.read("a", 4, working(1), T0 + 3_000);
    assert_eq!(
        rows.served("a", T0 + 3_000).unwrap().activity_at,
        None,
        "the first reading after the screen held the row"
    );
    rows.read("a", 5, idle(2), T0 + 4_000);
    assert_eq!(
        rows.served("a", T0 + 4_000).unwrap().activity_at,
        Some(T0 + 4_000)
    );
}

/// A layout the screen publishes, seating `key` dated at `activity_at`.
fn seating_dated(key: &str, activity_at: u64) -> SidebarLayout {
    let mut layout = seating(&[key]);
    for seat in layout.placements.values_mut() {
        seat.presentation = Some(SessionPresentation {
            activity_at: Some(activity_at),
            ..SessionPresentation::default()
        });
    }
    layout
}

/// The time the screen last dated a row stays with it when the app quits:
/// the hub serves it, never dates that turn again, and dates the next one. A
/// result the person dismissed with the app open, keyed by that time, does
/// not come back, and the row keeps its age.
#[test]
fn the_screens_last_time_stays_with_its_row_at_quit() {
    let rows = Rows::new();
    rows.read("a", 1, idle(0), T0);
    rows.layout.publish(seating_dated("a", T0 - 60_000));
    rows.read("a", 2, working(0), T0 + 1_000);
    rows.read("a", 3, idle(1), T0 + 2_000);
    rows.layout.publish(seating_dated("a", T0 + 2_500));
    rows.read("a", 3, idle(1), T0 + 3_000);

    rows.layout.set(seating_dated("a", T0 + 2_500).kept());
    assert_eq!(
        rows.served("a", T0 + 3_000).unwrap().activity_at,
        Some(T0 + 2_500),
        "the screen's last time"
    );
    rows.read("a", 4, idle(1), T0 + 15_000);
    assert_eq!(
        rows.served("a", T0 + 15_000).unwrap().activity_at,
        Some(T0 + 2_500),
        "the turn the screen dated is not dated again"
    );
    rows.read("a", 5, working(1), T0 + 30_000);
    assert_eq!(
        rows.served("a", T0 + 30_000).unwrap().activity_at,
        Some(T0 + 30_000),
        "the next turn dates the row"
    );
}

/// What the screen published after the hub's last reading is what stays:
/// the app may quit between two passes. A screen that held the row only
/// between two readings leaves its time too.
#[test]
fn the_screens_time_published_after_the_last_reading_stays() {
    let rows = Rows::new();
    rows.layout.publish(seating_dated("a", T0));
    rows.read("a", 1, idle(0), T0 + 1_000);
    rows.layout.publish(seating_dated("a", T0 + 5_000));
    rows.layout.set(seating_dated("a", T0 + 5_000).kept());
    assert_eq!(
        rows.served("a", T0 + 6_000).unwrap().activity_at,
        Some(T0 + 5_000),
        "served before any reading after the quit"
    );
    rows.read("a", 2, idle(0), T0 + 15_000);
    assert_eq!(
        rows.served("a", T0 + 15_000).unwrap().activity_at,
        Some(T0 + 5_000)
    );

    rows.layout.publish(seating_dated("a", T0 + 20_000));
    rows.layout.set(seating_dated("a", T0 + 20_000).kept());
    rows.read("a", 3, idle(0), T0 + 30_000);
    assert_eq!(
        rows.served("a", T0 + 30_000).unwrap().activity_at,
        Some(T0 + 20_000)
    );
}

/// The screen's time holds for the Host generation the hub read then: a new
/// generation starts with no time, as a first reading does.
#[test]
fn a_new_generation_forgets_the_screens_time() {
    let rows = Rows::new();
    rows.layout.publish(seating_dated("a", T0));
    rows.read("a", 1, idle(0), T0 + 1_000);
    rows.layout.set(seating_dated("a", T0).kept());
    assert_eq!(rows.served("a", T0 + 1_000).unwrap().activity_at, Some(T0));

    rows.asking(
        "a",
        1,
        reading("terminal-2", "waiting", "none", 0),
        None,
        T0 + 2_000,
    );
    let mut row = row("a");
    row.terminal_epoch = "terminal-2".into();
    let mut served = vec![row];
    rows.rows.serve(
        &mut served,
        &rows.layout.get_with_screen().1,
        T0 + 2_000,
        true,
        &Recovery::default(),
        None,
    );
    let served = served.remove(0).presentation.unwrap();
    assert_eq!(served.display_state.as_deref(), Some("waiting"));
    assert_eq!(served.activity_at, None);
}

/// A screen that held the row only between two readings dated the turn it
/// saw: the reading after it does not date it again.
#[test]
fn a_screen_held_between_two_readings_is_not_dated_again() {
    let rows = Rows::new();
    rows.read("a", 1, working(0), T0);
    rows.layout.publish(seating(&["a"]));
    rows.layout.set(seating(&["a"]).kept());
    rows.read("a", 2, idle(1), T0 + 15_000);
    assert_eq!(rows.served("a", T0 + 15_000).unwrap().activity_at, None);
    rows.read("a", 3, working(1), T0 + 30_000);
    assert_eq!(
        rows.served("a", T0 + 30_000).unwrap().activity_at,
        Some(T0 + 30_000),
        "a turn after that dates the row again"
    );
}

/// The rows a catalog serves are held by the layout it presented them with:
/// a screen that publishes meanwhile does not split one row between two
/// owners.
#[test]
fn a_catalog_serves_by_the_layout_it_read() {
    let rows = Rows::new();
    rows.read("a", 1, working(0), T0);
    let (_, before) = rows.layout.get_with_screen();
    rows.layout.publish(seating(&["a"]));
    let mut served = vec![row("a")];
    rows.rows
        .serve(&mut served, &before, T0, true, &Recovery::default(), None);
    assert_eq!(state(served[0].presentation.as_ref()), Some("working"));
    let mut served = vec![row("a")];
    rows.rows.serve(
        &mut served,
        &rows.layout.get_with_screen().1,
        T0,
        true,
        &Recovery::default(),
        None,
    );
    assert_eq!(served[0].presentation, None);
}

/// A phone that asks while no reader writes the rows wakes the readers, at
/// each such ask; while one writes, an ask wakes nobody.
#[test]
fn a_phone_asking_while_nobody_reads_wakes_the_readers() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let rows = Rows::new();
    let woken = Arc::new(AtomicUsize::new(0));
    rows.rows.wakes({
        let woken = Arc::clone(&woken);
        Arc::new(move || {
            woken.fetch_add(1, Ordering::SeqCst);
        })
    });
    rows.rows.asked(T0);
    assert_eq!(woken.load(Ordering::SeqCst), 1);
    rows.rows.joins(Writer::Rows);
    rows.rows.asked(T0 + 1_000);
    assert_eq!(woken.load(Ordering::SeqCst), 1, "a reader writes them");
    rows.rows.leaves(Writer::Rows);
    rows.rows.asked(T0 + 2_000);
    assert_eq!(woken.load(Ordering::SeqCst), 2);
}

/// A complete pass keeps only the agents it listed.
#[test]
fn a_pass_keeps_only_what_it_listed() {
    let rows = Rows::new();
    rows.read("a", 1, working(0), T0);
    rows.read("b", 1, working(0), T0);
    rows.rows.keep_only(&BTreeSet::from(["a".to_owned()]));
    assert!(rows.served("a", T0).is_some());
    assert_eq!(rows.served("b", T0), None);
}

/// The rows stand, with their times, while either writer writes them: the
/// alert watch stopping costs the rows' reader nothing. Once neither writes
/// them, nothing is held, and the next reading is a first one.
#[test]
fn the_rows_stand_while_a_writer_writes_them() {
    let rows = Rows::new();
    rows.rows.joins(Writer::Alerts);
    rows.rows.joins(Writer::Rows);
    rows.read("a", 1, idle(0), T0);
    rows.read("a", 2, working(0), T0 + 1_000);
    rows.rows.leaves(Writer::Alerts);
    assert_eq!(
        rows.served("a", T0 + 1_000).unwrap().activity_at,
        Some(T0 + 1_000)
    );

    rows.rows.joins(Writer::Alerts);
    rows.rows.leaves(Writer::Rows);
    assert!(rows.served("a", T0 + 1_000).is_some());
    rows.rows.leaves(Writer::Alerts);
    assert_eq!(rows.served("a", T0 + 1_000), None);
    rows.read("a", 3, idle(1), T0 + 2_000);
    assert_eq!(rows.served("a", T0 + 2_000).unwrap().activity_at, None);
}

/// Whether a phone asked for the catalog lately, which the reader paces by.
#[test]
fn a_phones_last_ask_is_kept() {
    let rows = Rows::new();
    assert!(!rows.rows.asked_within(120_000, T0));
    rows.rows.asked(T0);
    assert!(rows.rows.asked_within(120_000, T0 + 120_000));
    assert!(!rows.rows.asked_within(120_000, T0 + 120_001));
}

/// At most [`MAX_HELD`] agents are held, the oldest read let go first.
#[test]
fn the_oldest_read_goes_first() {
    let rows = Rows::new();
    for number in 0..=MAX_HELD {
        rows.read(&format!("agent-{number}"), 1, working(0), T0);
    }
    assert_eq!(rows.served("agent-0", T0), None);
    assert!(rows.served(&format!("agent-{MAX_HELD}"), T0).is_some());
}

/// An approval as the desktop publishes it.
fn asks(attention_id: &str) -> SessionApproval {
    SessionApproval {
        attention_id: attention_id.into(),
        request: SessionApprovalRequest {
            tool_name: "Bash".into(),
            summary: Some("ls -la".into()),
            choices: vec!["approve".into(), "deny".into()],
            dialog_name: Some("approve Bash: ls -la".into()),
            whole: true,
        },
    }
}

fn blocked() -> Reading {
    reading(EPOCH, "waiting", "approval_required", 0)
}

/// A row says that its agent waits for its lead only beside a request a lead
/// can answer: the reading may be newer than what was decided of it (#4149).
#[test]
fn a_wait_for_a_lead_is_served_beside_the_request_alone() {
    let rows = Rows::new();
    let waits = Recovery {
        wait_for_leads: [agent("a"), "chat-a".to_owned()].into(),
        ..Recovery::default()
    };
    rows.read("a", 1, blocked(), T0);
    rows.read("b", 1, blocked(), T0);
    let asked = rows.rows.asking();
    let mut asked: Vec<_> = asked.iter().map(|(key, id, _)| (key, id)).collect();
    asked.sort();
    assert_eq!(
        asked,
        [
            (&"a".to_owned(), &agent("a")),
            (&"b".to_owned(), &agent("b"))
        ]
    );
    let said = |key| rows.served_with(key, T0, &waits).unwrap().waits_for_lead;
    assert_eq!((said("a"), said("b")), (Some(true), None));
    rows.read("a", 2, idle(0), T0 + 1_000);
    assert_eq!(said("a"), None, "it was answered since");

    rows.rows.chat_joins(Writer::Rows);
    let chat = |attention: &str| {
        rows.rows
            .chat_read("chat-a", &chat_activity("waiting", attention), Some(T0));
        rows.chat_served("chat-a", true, &waits)
            .unwrap()
            .waits_for_lead
    };
    assert_eq!(chat("input_required"), Some(true));
    assert_eq!(chat("error"), None);
}

/// A build that does not list `live_states.v1` serves a row only the
/// approval its reading holds: no state, no time, and a row whose reading
/// holds none is left as it is. A stale one is not served.
#[test]
fn without_live_states_a_row_gets_its_approval_alone() {
    let rows = Rows::new();
    rows.read("idle", 1, idle(0), T0);
    rows.asking("asking", 1, blocked(), Some(asks("attention-1")), T0);
    assert_eq!(rows.served_by("idle", T0, false), None);
    assert_eq!(
        rows.served_by("asking", T0, false),
        Some(SessionPresentation {
            approval: Some(asks("attention-1")),
            ..SessionPresentation::default()
        })
    );
    assert_eq!(rows.served_by("asking", T0 + FRESH_MS + 1, false), None);

    let served = rows.served("asking", T0).unwrap();
    assert_eq!(served.display_state.as_deref(), Some("blocked"));
    assert_eq!(served.approval, Some(asks("attention-1")));
}

/// An approval follows the generation the agent's binding names, as S3's
/// did: a reading whose state names another generation still serves it, and
/// no state.
#[test]
fn an_approval_follows_the_generation_its_binding_names() {
    let rows = Rows::new();
    rows.rows.read(Read {
        key: "a",
        agent_id: "a-agent",
        workspace_id: WORKSPACE,
        terminal_epoch: EPOCH,
        revision: 1,
        reading: reading("e1", "waiting", "approval_required", 0),
        approval: Some(asks("attention-1")),
        question: None,
        now_ms: T0,
    });
    assert_eq!(
        rows.served("a", T0),
        Some(SessionPresentation {
            approval: Some(asks("attention-1")),
            ..SessionPresentation::default()
        })
    );
}

/// A question is served as an approval is, with or without states, until the
/// next reading holds none (#2011).
#[test]
fn a_row_gets_the_question_its_reading_holds() {
    let rows = Rows::new();
    let asked: SessionQuestion = serde_json::from_value(json!({
        "attentionId": "attention-1",
        "request": { "questions": [{ "question": "Which?", "options": [{ "label": "A" }] }] },
    }))
    .unwrap();
    let read = |revision, reading, question| {
        rows.rows.read(Read {
            key: "a",
            agent_id: "a-agent",
            workspace_id: WORKSPACE,
            terminal_epoch: EPOCH,
            revision,
            reading,
            approval: None,
            question,
            now_ms: T0,
        });
    };
    read(
        1,
        reading(EPOCH, "waiting", "input_required", 0),
        Some(asked.clone()),
    );
    for states in [false, true] {
        let served = rows.served_by("a", T0, states).unwrap();
        assert_eq!(served.question.as_ref(), Some(&asked), "{states}");
    }
    read(2, working(0), None);
    assert_eq!(rows.served("a", T0).unwrap().question, None);
}

/// A reading after the request was answered takes it away.
#[test]
fn an_answered_request_goes_with_the_next_reading() {
    let rows = Rows::new();
    rows.asking("a", 1, blocked(), Some(asks("attention-1")), T0);
    rows.read("a", 2, working(0), T0 + 1_000);
    assert_eq!(rows.served_by("a", T0 + 1_000, false), None);
    assert_eq!(rows.served("a", T0 + 1_000).unwrap().approval, None);
}

/// The screen's published layout takes the approval with the rest of each
/// row it seats: before it publishes, and on a row it does not seat, the
/// hub's approval is served.
#[test]
fn the_screen_takes_an_approval_with_its_row() {
    let rows = Rows::new();
    rows.asking("seated", 1, blocked(), Some(asks("attention-1")), T0);
    rows.asking("unseated", 1, blocked(), Some(asks("attention-2")), T0);
    rows.layout.set(seating(&["seated"]));
    let approval = |key: &str| {
        rows.served_by(key, T0, false)
            .and_then(|presentation| presentation.approval)
            .map(|approval| approval.attention_id)
    };
    assert_eq!(approval("seated").as_deref(), Some("attention-1"));

    rows.layout.publish(seating(&["seated"]));
    assert_eq!(approval("seated"), None, "the screen's row is the screen's");
    assert_eq!(approval("unseated").as_deref(), Some("attention-2"));

    rows.layout.set(seating(&["seated"]).kept());
    assert_eq!(approval("seated").as_deref(), Some("attention-1"));
}

/// The request a reading holds that a person can answer now: the agent
/// runs and waits on an approval, its Host reported a valid request, and an
/// alert can name its attention id and generation.
#[test]
fn a_pending_request_is_one_that_can_be_answered_now() {
    // The Host's whole state, of which only the request is read here.
    let reported = json!({
        "approval_request": {
            "tool_name": "Bash",
            "summary": "ls",
            "choices": ["approve", "deny"],
            "dialog_name": "approve Bash: ls",
        },
    });
    let asking = blocked();
    let (attention_id, request) = pending(&asking, &reported).unwrap();
    assert_eq!(attention_id, "attention-1");
    assert_eq!(request.tool_name, "Bash");

    let mut invalid = reported.clone();
    invalid["approval_request"]["choices"] = json!(["approve"]);
    for state in [json!({}), invalid] {
        assert!(pending(&asking, &state).is_none(), "{state}");
    }

    let mut exited = blocked();
    exited.lifecycle = AgentRuntimeLifecycle::Exited;
    let mut unnamed = blocked();
    unnamed.attention_id = Some("attention 1".into());
    let mut unnamed_generation = blocked();
    unnamed_generation.terminal_epoch = String::new();
    for reading in [idle(0), exited, unnamed, unnamed_generation] {
        assert!(pending(&reading, &reported).is_none(), "{reading:?}");
    }
}

/// The approval is what the desktop publishes of the Host's request: the
/// characters that only format text are dropped, so no request reads as
/// another, and a summary with nothing left is none. Dropping any, it no longer
/// says the whole request.
#[test]
fn the_approval_is_what_the_desktop_publishes() {
    let asks = |tool_name: &str, summary: &str| AgentApprovalRequest {
        tool_name: tool_name.into(),
        summary: summary.into(),
        choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
        dialog: None,
        dialog_name: Some("approve Bash: x".into()),
        whole: true,
        always: None,
        reason: None,
    };
    let request = |summary: &str| asks("Ba\u{200B}sh", summary);
    let shown = approval("attention-1", &request("rm -rf\u{202E}gpj.exe\n\tbuild"));
    assert_eq!(
        shown,
        SessionApproval {
            attention_id: "attention-1".into(),
            request: SessionApprovalRequest {
                tool_name: "Bash".into(),
                summary: Some("rm -rfgpj.exe\n\tbuild".into()),
                choices: vec!["approve".into(), "deny".into()],
                dialog_name: Some("approve Bash: x".into()),
                whole: false,
            },
        }
    );
    for (tool_name, summary, whole) in [
        ("Bash", "rm -rf build\n\tls", true),
        ("Bash", "", true),
        ("Bash", "rm -rf\u{202E}gpj.exe", false),
        ("Bash", "\u{FEFF}", false),
        ("Ba\u{200B}sh", "ls", false),
    ] {
        let shown = approval("attention-1", &asks(tool_name, summary));
        assert_eq!(shown.request.whole, whole, "{tool_name:?} {summary:?}");
    }
    let partial = AgentApprovalRequest {
        whole: false,
        ..asks("Write", "/tmp/a")
    };
    assert!(!approval("attention-1", &partial).request.whole);
    // Without its dialog on the terminal, no choice can be given.
    let elsewhere = AgentApprovalRequest {
        dialog_name: None,
        ..request("ls")
    };
    let shown = approval("attention-1", &elsewhere).request;
    assert_eq!((shown.choices, shown.dialog_name), (vec![], None));
    for nothing in ["", "\u{200B}\u{FEFF}"] {
        assert_eq!(
            approval("attention-1", &request(nothing)).request.summary,
            None
        );
    }
}

/// This box, with these sessions.
struct ThisBox(Vec<SessionDescriptor>);

impl LocalBox for ThisBox {
    fn catalog(&self) -> Result<LocalSessionCatalog, ClientError> {
        unreachable!("the list opens no session")
    }

    fn census(&self, _: Duration) -> Result<Vec<SessionDescriptor>, String> {
        Ok(self.0.clone())
    }

    fn process_started_unix_ms(&self, _: u32) -> Option<u64> {
        None
    }
}

/// The remote box `rows_of` lists, with sessions of the same ids as this
/// box's.
struct TheRemoteBox;

impl RemoteBoxes for TheRemoteBox {
    fn catalog(&self, host: &RemoteHost, _: Duration) -> Result<ListedBox, String> {
        rows_of(&host.id).map(ListedBox::from)
    }

    fn gateway(
        &self,
        _: &RemoteHost,
        _: bool,
        _: &crate::permission::PhonePermission,
    ) -> Result<RemoteGateway, crate::host::GatewayError> {
        unreachable!("no phone attaches")
    }
}

/// One of this box's sessions, in the Host generation the readings name.
fn session(session_id: &str) -> SessionDescriptor {
    let mut session = crate::test_hub::descriptor();
    session.session_id = session_id.into();
    session.workspace_id = WORKSPACE.into();
    session.terminal_epoch = EPOCH.into();
    session
}

/// This box's `sessions` and the remote box's, as a phone lists them from a
/// build without `live_states.v1`.
fn listed(rows: Option<&Rows>, sessions: Vec<SessionDescriptor>) -> HubCatalog {
    listed_by(
        rows,
        sessions,
        false,
        Arc::new(crate::host::NoAgentRecovery),
    )
}

/// The list keeps its questions within the budget, whoever read them (#2011).
#[test]
fn the_list_carries_no_more_question_text_than_its_budget() {
    let rows = Rows::new();
    let now = rows.rows.now_ms();
    let names: Vec<_> = (0..12).map(|n| format!("agent-{n}")).collect();
    for name in &names {
        let options: Vec<_> = (0..7)
            .map(|n| json!({ "label": n.to_string(), "description": "d".repeat(1_000) }))
            .collect();
        rows.rows.read(Read {
            key: name,
            agent_id: name,
            workspace_id: WORKSPACE,
            terminal_epoch: EPOCH,
            revision: 1,
            reading: reading(EPOCH, "waiting", "input_required", 0),
            approval: None,
            question: serde_json::from_value(json!({
                "attentionId": "attention-1",
                "request": { "questions": [{ "question": "Which?", "options": options }] },
            }))
            .ok(),
            now_ms: now,
        });
    }
    let catalog = listed(
        Some(&rows),
        names.iter().map(|name| session(name)).collect(),
    );
    let carried: Vec<_> = catalog
        .sessions
        .iter()
        .filter_map(|row| row.presentation.as_ref()?.question.as_ref())
        .map(SessionQuestion::text_bytes)
        .collect();
    assert_eq!(carried.len(), 9);
    assert!(carried.iter().sum::<usize>() <= crate::questions::MAX_CATALOG_TEXT_BYTES);
}

/// As [`listed`], from a build that lists `live_states.v1` or not, where
/// `recovery` says what recovery does.
fn listed_by(
    rows: Option<&Rows>,
    sessions: Vec<SessionDescriptor>,
    live_states: bool,
    recovery: Arc<dyn crate::host::AgentRecovery>,
) -> HubCatalog {
    let LocalSessions {
        box_id,
        box_label,
        layout,
        chats,
        remotes,
        unplaced,
        ..
    } = sessions_reaching(Arc::new(TheRemoteBox));
    LocalSessions {
        box_id,
        box_label,
        layout,
        chats,
        local: Arc::new(ThisBox(sessions)),
        remotes,
        unplaced,
        rows: rows.map(|rows| Arc::clone(&rows.rows)),
        live_states,
        recovery,
        reads: None,
        questions: Default::default(),
    }
    .catalog()
}

/// Each listed row's presentation that holds an approval, as the phone reads
/// it, by box and session.
fn approvals(catalog: &HubCatalog) -> Vec<(String, String, Value)> {
    let catalog = serde_json::to_value(catalog).unwrap();
    catalog["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| !row["presentation"]["approval"].is_null())
        .map(|row| {
            let field = |name: &str| row[name].as_str().unwrap().to_owned();
            (
                field("box_id"),
                field("session_id"),
                row["presentation"].clone(),
            )
        })
        .collect()
}

/// The approval read of a session reaches that session's row on this box,
/// read in its Host generation: not its neighbour, not the remote box's row
/// of the same id, and not a row of another workspace or terminal epoch.
#[test]
fn the_catalog_serves_an_approval_on_its_sessions_row_alone() {
    let rows = Rows::new();
    let now = rows.rows.now_ms();
    rows.asking("seated", 1, blocked(), Some(asks("attention-1")), now);
    let before = reading("terminal-before", "waiting", "approval_required", 0);
    rows.asking("unseated", 1, before, Some(asks("attention-2")), now);
    rows.rows.read(Read {
        key: "other",
        agent_id: "other-agent",
        workspace_id: "another-workspace",
        terminal_epoch: EPOCH,
        revision: 1,
        reading: blocked(),
        approval: Some(asks("attention-3")),
        question: None,
        now_ms: now,
    });
    let sessions = ["seated", "unseated", "other", "neighbour"].map(session);

    let catalog = listed(Some(&rows), sessions.into());
    assert_eq!(
        catalog
            .sessions
            .iter()
            .filter(|row| row.box_id == REMOTE_BOX)
            .count(),
        2
    );
    // The presentation the phone's `approval_detail` reads: the attention id
    // its alert names, and what that request asks.
    assert_eq!(
        approvals(&catalog),
        [(
            BOX_ID.to_owned(),
            "seated".to_owned(),
            json!({
                "approval": {
                    "attentionId": "attention-1",
                    "request": {
                        "toolName": "Bash",
                        "summary": "ls -la",
                        "choices": ["approve", "deny"],
                        "dialogName": "approve Bash: ls -la",
                        "whole": true,
                    },
                },
            }),
        )]
    );
}

/// Without an approval read of its sessions, the catalog of a build without
/// `live_states.v1` is as it is where nothing reads: none was read, the last
/// reading held none, it showed only a state, or it is of a session this box
/// does not list.
#[test]
fn without_an_approval_read_the_catalog_is_as_where_nothing_reads() {
    let sessions = || vec![session("seated"), session("unseated")];
    let nothing_reads = listed(None, sessions());
    assert!(approvals(&nothing_reads).is_empty());

    let rows = Rows::new();
    assert_eq!(listed(Some(&rows), sessions()), nothing_reads);
    let now = rows.rows.now_ms();
    rows.asking("seated", 1, blocked(), Some(asks("attention-1")), now);
    rows.read("seated", 2, idle(0), now);
    rows.read("unseated", 1, working(0), now);
    rows.asking("elsewhere", 1, blocked(), Some(asks("attention-2")), now);
    assert_eq!(listed(Some(&rows), sessions()), nothing_reads);
}

/// What recovery does, counting how often the catalog asked.
struct Asked {
    times: std::sync::atomic::AtomicUsize,
    recovery: Recovery,
}

impl crate::host::AgentRecovery for Asked {
    fn read(&self, _: Duration) -> Recovery {
        self.times.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.recovery.clone()
    }
}

/// Only a build that lists `live_states.v1` asks what recovery does, once a
/// list, and its rows say it; a build without it never asks, so its catalog
/// costs no read of recovery's records.
#[test]
fn only_a_build_with_live_states_asks_what_recovery_does() {
    let rows = Rows::new();
    let now = rows.rows.now_ms();
    rows.read("unseated", 1, signed_out("attention-1"), now);
    let asked = Arc::new(Asked {
        times: std::sync::atomic::AtomicUsize::new(0),
        recovery: moves("unseated", None, None),
    });
    let ours = |catalog: HubCatalog| {
        catalog
            .sessions
            .into_iter()
            .find(|row| row.box_id == BOX_ID && row.session_id == "unseated")
            .and_then(|row| row.presentation)
    };

    let off = listed_by(Some(&rows), vec![session("unseated")], false, asked.clone());
    assert_eq!(asked.times.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(state(ours(off).as_ref()), None);

    let on = listed_by(Some(&rows), vec![session("unseated")], true, asked.clone());
    assert_eq!(asked.times.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(signing(ours(on)), connecting_to_switch());
}

/// The chat agent `agent_id` as this box's catalog lists it.
fn chat_session(agent_id: &str) -> dure_hub_protocol::agent_chat::HubChatSession {
    dure_hub_protocol::agent_chat::HubChatSession {
        runs_on: None,
        agent_id: agent_id.into(),
        provider_id: "claude".into(),
        display_title: None,
        presentation: None,
        box_id: BOX_ID.into(),
        box_label: "Laptop".into(),
        watch: true,
        mark_read: false,
    }
}

/// A chat agent's activity as the backend's feed tells it.
fn chat_activity(activity: &str, attention: &str) -> row_state::ChatActivity {
    row_state::ChatActivity {
        attention_since_ms: None,
        compacting_since_ms: None,
        interaction_session_id: "conversation-1".into(),
        timeline_epoch: "epoch-1".into(),
        lifecycle: hmux_session_protocol::AgentRuntimeLifecycle::Running,
        activity: activity.into(),
        attention: attention.into(),
        attention_id: (attention != "none").then(|| "request-1".into()),
        turn_completed_sequence: "0".into(),
        turn_failure: None,
        cloud_turn_unconfirmed: false,
        at_limit: false,
    }
}

impl Rows {
    /// The chat row of `agent_id` as this box's catalog serves it.
    fn chat_served(
        &self,
        agent_id: &str,
        states: bool,
        recovery: &Recovery,
    ) -> Option<SessionPresentation> {
        let mut rows = vec![chat_session(agent_id)];
        self.rows.serve_chats(
            &mut rows,
            &self.layout.get_with_screen().1,
            states,
            recovery,
            None,
        );
        rows.remove(0).presentation
    }
}

/// An agent that rests has no provider, so nothing is read of it (#3928): its
/// row still says since when, unless the screen holds the row, and a build
/// without live states says nothing.
#[test]
fn a_row_says_since_when_its_agent_rests_with_no_reading_of_it() {
    let rows = Rows::new();
    let resting = |after_failure, at_limit| Recovery {
        resting_sessions: [(
            crate::seats::SessionKey {
                session_id: "a".into(),
                workspace_id: WORKSPACE.into(),
            },
            Rest {
                since_ms: T0,
                after_failure,
                at_limit,
            },
        )]
        .into(),
        ..Recovery::default()
    };
    let terminal = |recovery: &Recovery, states| {
        let mut rows_served = vec![row("a")];
        rows_served[0].presentation = Some(SessionPresentation {
            settled_at_ms: Some(T0 - 1),
            ..SessionPresentation::default()
        });
        rows.rows.serve(
            &mut rows_served,
            &rows.layout.get_with_screen().1,
            T0,
            states,
            recovery,
            None,
        );
        let shown = rows_served.remove(0).presentation?;
        let state = shown.display_state?;
        assert_eq!(shown.settled_at_ms, (state != "error").then_some(T0 - 1));
        Some((state, shown.at_limit, shown.resting_since_ms?))
    };
    let shows = |state: &str, at_limit| Some((state.to_owned(), at_limit, T0));
    assert_eq!(
        terminal(&resting(false, false), true),
        shows("exited", None)
    );
    // Its last turn had failed, and the row still says so — including when a limit stopped it.
    assert_eq!(terminal(&resting(true, false), true), shows("error", None));
    assert_eq!(
        terminal(&resting(true, true), true),
        shows("error", Some(true))
    );
    assert_eq!(terminal(&resting(true, false), false), None);
    assert_eq!(terminal(&Recovery::default(), true), None);

    rows.layout.publish(seating(&["a"]));
    assert_eq!(terminal(&resting(true, false), true), None);
}

/// A resting chat agent's feed says that it exited; its listing knows more.
#[test]
fn a_chat_that_rests_after_a_failure_still_shows_it() {
    let rows = Rows::new();
    rows.rows.chat_joins(Writer::Rows);
    let exited = chat_activity("waiting", "none");
    rows.rows.chat_read("chat-a", &exited, Some(T0));
    let mut listed = vec![chat_session("chat-a")];
    listed[0].presentation = Some(SessionPresentation {
        display_state: Some("error".into()),
        at_limit: Some(true),
        resting_since_ms: Some(T0),
        ..SessionPresentation::default()
    });
    let screen = rows.layout.get_with_screen().1;
    rows.rows
        .serve_chats(&mut listed, &screen, true, &Recovery::default(), None);
    let shown = listed.remove(0).presentation.unwrap();
    assert_eq!(shown.display_state.as_deref(), Some("error"));
    assert_eq!(shown.at_limit, Some(true));
    assert_eq!(shown.activity_at, Some(T0));
}

/// Terminal and chat rows stopped by a usage or rate limit carry `at_limit`
/// beside `error`, and clear it once the agent is no longer at a limit (#4724).
#[test]
fn rows_carry_at_limit_beside_error_for_terminal_and_chat_agents() {
    let rows = Rows::new();
    let limited: Reading = serde_json::from_value(json!({
        "terminal_epoch": EPOCH,
        "lifecycle": "running",
        "activity": "waiting",
        "attention": "error",
        "attention_id": "attention-limit",
        "turn_failure": "usage_limit",
    }))
    .unwrap();
    rows.read("a", 1, limited, T0);
    let served = rows.served("a", T0).unwrap();
    assert_eq!(served.display_state.as_deref(), Some("error"));
    assert_eq!(served.at_limit, Some(true));

    rows.read("a", 2, working(0), T0 + 1_000);
    let served = rows.served("a", T0 + 1_000).unwrap();
    assert_eq!(served.display_state.as_deref(), Some("working"));
    assert_eq!(served.at_limit, None);

    rows.rows.chat_joins(Writer::Rows);
    let mut chat_limit = chat_activity("waiting", "error");
    chat_limit.at_limit = true;
    rows.rows.chat_read("chat-a", &chat_limit, Some(T0));
    let served = rows
        .chat_served("chat-a", true, &Recovery::default())
        .unwrap();
    assert_eq!(served.display_state.as_deref(), Some("error"));
    assert_eq!(served.at_limit, Some(true));

    rows.rows.chat_read(
        "chat-a",
        &chat_activity("waiting", "error"),
        Some(T0 + 1_000),
    );
    let served = rows
        .chat_served("chat-a", true, &Recovery::default())
        .unwrap();
    assert_eq!(served.display_state.as_deref(), Some("error"));
    assert_eq!(served.at_limit, None);

    // Even while the desktop screen holds a local Chat row and publishes plain
    // `"error"`, the hub fills `at_limit` from this backend's own chat reading.
    rows.layout.publish(seating(&["chat-held"]));
    let mut held_limit = chat_activity("waiting", "error");
    held_limit.at_limit = true;
    rows.rows.chat_read("chat-held", &held_limit, Some(T0));
    let serve_held = |display_state: &str, runs_on: Option<&str>| {
        let mut listed = vec![chat_session("chat-held")];
        listed[0].runs_on = runs_on.map(str::to_owned);
        listed[0].presentation = Some(SessionPresentation {
            display_state: Some(display_state.into()),
            ..SessionPresentation::default()
        });
        let screen = rows.layout.get_with_screen().1;
        rows.rows
            .serve_chats(&mut listed, &screen, true, &Recovery::default(), None);
        listed.remove(0).presentation.unwrap()
    };
    assert_eq!(serve_held("error", None).at_limit, Some(true));
    assert_eq!(serve_held("working", None).at_limit, None);
    assert_eq!(serve_held("error", Some("build")).at_limit, None);
}

#[test]
fn a_screen_held_chat_only_borrows_a_missing_local_turn_failure() {
    let rows = Rows::new();
    rows.rows.chat_joins(Writer::Rows);
    rows.layout.publish(seating(&["chat-held"]));
    let mut activity = chat_activity("waiting", "error");
    let failure = SessionTurnFailure {
        reason: "authentication_failed".into(),
        ..SessionTurnFailure::default()
    };
    activity.turn_failure = Some(failure.clone());
    rows.rows.chat_read("chat-held", &activity, Some(T0));
    let serve = |state: &str, remote: bool, reason| {
        let mut row = chat_session("chat-held");
        row.runs_on = remote.then(|| "build".into());
        row.presentation = Some(SessionPresentation {
            display_state: Some(state.into()),
            at_limit: Some(true),
            turn_failure: reason,
            ..SessionPresentation::default()
        });
        let screen = rows.layout.get_with_screen().1;
        rows.rows.serve_chats(
            std::slice::from_mut(&mut row),
            &screen,
            true,
            &Recovery::default(),
            None,
        );
        row.presentation.unwrap().turn_failure
    };
    assert_eq!(serve("error", false, None), Some(failure));
    assert_eq!(serve("working", false, None), None);
    assert_eq!(serve("error", true, None), None);
    let own = SessionTurnFailure {
        reason: "usage_limit".into(),
        ..SessionTurnFailure::default()
    };
    assert_eq!(serve("error", false, Some(own.clone())), Some(own));
}

/// A chat agent's row shows what its feed told: the state by the rule a
/// Host's reading goes by, the time its timeline was last active, and when
/// recovery continues it. It carries no approval, as on the desktop.
#[test]
fn a_chat_agents_row_shows_what_its_feed_told() {
    let rows = Rows::new();
    rows.rows.chat_joins(Writer::Rows);
    rows.rows
        .chat_read("chat-a", &chat_activity("working", "none"), Some(T0));
    let served = rows
        .chat_served("chat-a", true, &Recovery::default())
        .unwrap();
    assert_eq!(served.display_state.as_deref(), Some("working"));
    assert_eq!(served.activity_at, Some(T0));

    let mut compacting = chat_activity("working", "none");
    compacting.compacting_since_ms = Some(T0 + 1_000);
    rows.rows.chat_read("chat-a", &compacting, Some(T0));
    let served = rows
        .chat_served("chat-a", true, &Recovery::default())
        .unwrap();
    assert_eq!(served.compacting_since_ms, Some(T0 + 1_000));

    rows.rows.chat_read(
        "chat-a",
        &chat_activity("waiting", "approval_required"),
        Some(T0 + 5_000),
    );
    let waits = Recovery {
        continues_at_ms: [("chat-a".to_owned(), T0 + 3_600_000)].into(),
        ..Recovery::default()
    };
    let served = rows.chat_served("chat-a", true, &waits).unwrap();
    assert_eq!(served.display_state.as_deref(), Some("blocked"));
    assert_eq!(served.activity_at, Some(T0 + 5_000));
    assert_eq!(served.continues_at_ms, Some(T0 + 3_600_000));

    // Only a Host raises these: a chat row says none of them, whatever its
    // presentation held.
    let mut kept = vec![chat_session("chat-a")];
    kept[0].presentation = Some(SessionPresentation {
        signed_out: Some(true),
        switching_account: Some(true),
        terminal_dialog: Some(true),
        held_prompts: Some(2),
        ..SessionPresentation::default()
    });
    rows.rows.serve_chats(
        &mut kept,
        &rows.layout.get_with_screen().1,
        true,
        &Recovery::default(),
        None,
    );
    let served = kept.remove(0).presentation.unwrap();
    assert_eq!(
        (
            served.signed_out,
            served.switching_account,
            served.terminal_dialog,
            served.held_prompts
        ),
        (None, None, None, None)
    );

    // Within one timeline the time never goes back, as a read that failed
    // would have it; an agent whose provider exited is let go.
    rows.rows
        .chat_read("chat-a", &chat_activity("working", "none"), None);
    assert_eq!(
        rows.chat_served("chat-a", true, &Recovery::default())
            .unwrap()
            .activity_at,
        Some(T0 + 5_000)
    );
    let mut exited = chat_activity("waiting", "none");
    exited.lifecycle = hmux_session_protocol::AgentRuntimeLifecycle::Exited;
    rows.rows.chat_read("chat-a", &exited, Some(T0 + 6_000));
    assert_eq!(rows.chat_served("chat-a", true, &Recovery::default()), None);
}

/// A chat agent that goes on by itself after a passing fault says so while it
/// waits (#4529), and not beside another state.
#[test]
fn a_chat_agents_row_says_that_it_goes_on_after_a_passing_fault() {
    let rows = Rows::new();
    rows.rows.chat_joins(Writer::Rows);
    let fault = SessionRecoveryFault {
        cause: Some("overloaded".into()),
        attempt_id: Some("attempt-1".into()),
    };
    let recovery = Recovery {
        fault_waits: [(
            "chat-a".to_owned(),
            FaultWait {
                fault: fault.clone(),
                continues_at_ms: Some(T0),
            },
        )]
        .into(),
        ..Recovery::default()
    };
    for (activity, attention, state, waits) in [
        ("waiting", "none", "waiting", true),
        ("working", "none", "working", false),
        ("waiting", "error", "error", false),
    ] {
        rows.rows
            .chat_read("chat-a", &chat_activity(activity, attention), Some(T0));
        let served = rows.chat_served("chat-a", true, &recovery).unwrap();
        assert_eq!(served.display_state.as_deref(), Some(state));
        assert_eq!(served.recovery_fault, waits.then(|| fault.clone()));
        assert_eq!(served.continues_at_ms, waits.then_some(T0));
    }
}

/// A chat agent its usage limit stopped says when that limit resets, only
/// beside the failure (#4588): not once it goes on, nor what an earlier
/// screen said. One that rests after it says so with no reading of it.
#[test]
fn a_chat_agents_row_says_when_the_limit_that_stopped_it_resets() {
    let rows = Rows::new();
    rows.rows.chat_joins(Writer::Rows);
    let resets = |at| Recovery {
        limit_resets_at_ms: [("chat-a".to_owned(), at)].into(),
        ..Recovery::default()
    };
    let says = |state: &str, at| Some((state.to_owned(), at));
    let served = |presentation: Option<SessionPresentation>, recovery: &Recovery| {
        let mut listed = vec![chat_session("chat-a")];
        listed[0].presentation = presentation;
        let screen = rows.layout.get_with_screen().1;
        rows.rows
            .serve_chats(&mut listed, &screen, true, recovery, None);
        let shown = listed.remove(0).presentation?;
        Some((shown.display_state?, shown.limit_resets_at_ms))
    };
    let kept = || SessionPresentation {
        limit_resets_at_ms: Some(1),
        ..SessionPresentation::default()
    };
    let reads = |activity, attention| {
        rows.rows
            .chat_read("chat-a", &chat_activity(activity, attention), Some(T0));
    };

    reads("waiting", "error");
    assert_eq!(served(None, &resets(T0)), says("error", Some(T0)));
    assert_eq!(
        served(Some(kept()), &Recovery::default()),
        says("error", None)
    );
    reads("working", "none");
    assert_eq!(served(Some(kept()), &resets(T0)), says("working", None));

    rows.rows.chat_left("chat-a");
    let rests = |state: &str| {
        Some(SessionPresentation {
            display_state: Some(state.into()),
            resting_since_ms: Some(T0),
            ..kept()
        })
    };
    assert_eq!(served(rests("error"), &resets(T0)), says("error", Some(T0)));
    assert_eq!(served(rests("exited"), &resets(T0)), says("exited", None));
    rows.layout.publish(seating(&["chat-a"]));
    assert_eq!(
        served(rests("error"), &resets(T0)),
        says("error", Some(1)),
        "a row the screen holds is the screen's"
    );
}

/// The row of a terminal agent that stands at its account's limit, as the
/// wire carries it (#4708).
fn at_limit(rows: &Rows, now_ms: u64, recovery: &Recovery) -> Value {
    serde_json::to_value(rows.served_with("a", now_ms, recovery)).unwrap()
}

/// The backend's list of the agent `a` at the limit episode `attention_id` of
/// the terminal `epoch`, which resets an hour after `T0`.
fn limited(epoch: &str, attention_id: &str) -> Recovery {
    let limit = row_state::LimitReached {
        terminal_epoch: epoch.into(),
        attention_id: attention_id.into(),
        resets_at_ms: T0 + 3_600_000,
    };
    Recovery {
        limits_reached: [(agent("a"), limit)].into(),
        ..Recovery::default()
    }
}

#[test]
fn resume_choice_names_only_the_current_dialog_and_keeps_the_terminal_fallback() {
    let rows = Rows::new();
    let mut menu = reading(EPOCH, "waiting", "input_required", 0);
    menu.input_reason = Some(hmux_session_protocol::AgentInputReason::ResumeChoice);
    rows.read("a", 1, menu, T0);
    assert_eq!(
        serde_json::to_value(rows.served_with("a", T0, &Recovery::default())).unwrap(),
        json!({"displayState": "input", "terminalDialog": true, "resumeChoice": "attention-1",
            "rememberResume": crate::conversation::REMEMBERS_RESUME})
    );
    rows.read("a", 2, working(0), T0);
    assert_eq!(
        rows.served_with("a", T0, &Recovery::default())
            .unwrap()
            .resume_choice,
        None
    );
}

/// A terminal agent at Claude's own limit dialog travels as a turn that
/// failed at the limit does, in the fields a phone already out reads: the
/// error, its reset and no dialog. Any other episode or terminal, and a reset
/// that passed, leave the dialog as an older computer sends it.
#[test]
fn a_terminal_agents_row_says_the_limit_its_backend_lists_it_at() {
    let rows = Rows::new();
    let mut dialog = reading(EPOCH, "waiting", "input_required", 0);
    dialog.input_reason = Some(hmux_session_protocol::AgentInputReason::TerminalDialog);
    rows.read("a", 1, dialog, T0);
    let limit = limited(EPOCH, "attention-1");
    let as_limit =
        json!({"displayState": "error", "atLimit": true, "limitResetsAtMs": T0 + 3_600_000});
    let as_dialog = json!({"displayState": "input", "terminalDialog": true});
    assert_eq!(at_limit(&rows, T0, &limit), as_limit);
    for none in [
        Recovery::default(),
        limited(EPOCH, "attention-2"),
        limited("another-terminal", "attention-1"),
    ] {
        assert_eq!(at_limit(&rows, T0, &none), as_dialog, "{none:?}");
    }
    let passed = T0 + 3_600_000;
    rows.rows.forget("a");
    let mut dialog = reading(EPOCH, "waiting", "input_required", 0);
    dialog.input_reason = Some(hmux_session_protocol::AgentInputReason::TerminalDialog);
    rows.read("a", 2, dialog, passed);
    assert_eq!(at_limit(&rows, passed, &limit), as_dialog);

    // A turn that failed, with the reset the backend lists and without.
    rows.read("a", 3, reading(EPOCH, "waiting", "error", 0), T0);
    assert_eq!(at_limit(&rows, T0, &limit), as_limit);
    let failed = json!({"displayState": "error"});
    assert_eq!(at_limit(&rows, T0, &Recovery::default()), failed);
    // The agent goes on, also before its backend's next look.
    rows.read("a", 4, working(0), T0);
    assert_eq!(at_limit(&rows, T0, &limit)["limitResetsAtMs"], Value::Null);
    assert_eq!(at_limit(&rows, T0, &limit)["displayState"], "working");
}

/// The backend's word on an unconfirmed cloud turn stands beside what the
/// screen shows of a row, which it doesn't change, until the turn is settled
/// (#4607). An agent of another backend is not this one's to speak of.
#[test]
fn a_row_says_that_its_cloud_turn_is_unconfirmed_until_it_is_settled() {
    let rows = Rows::new();
    rows.rows.chat_joins(Writer::Rows);
    rows.layout.publish(seating(&["held"]));
    let ended = |unconfirmed| row_state::ChatActivity {
        lifecycle: AgentRuntimeLifecycle::Exited,
        cloud_turn_unconfirmed: unconfirmed,
        ..chat_activity("waiting", "none")
    };
    let screen = SessionPresentation {
        display_state: Some("exited".into()),
        activity_at: Some(T0),
        ..SessionPresentation::default()
    };
    let told = SessionPresentation {
        cloud_turn_unconfirmed: Some(true),
        ..screen.clone()
    };
    let shows = |agent: &str, states, runs_on: Option<&str>| {
        let mut listed = vec![chat_session(agent)];
        listed[0].runs_on = runs_on.map(str::to_owned);
        listed[0].presentation = Some(screen.clone());
        let (_, held) = rows.layout.get_with_screen();
        let recovery = Recovery::default();
        rows.rows
            .serve_chats(&mut listed, &held, states, &recovery, None);
        listed.remove(0).presentation.unwrap()
    };
    for agent in ["held", "unheld"] {
        rows.rows.chat_read(agent, &ended(true), Some(T0));
        assert_eq!(shows(agent, true, None), told, "{agent}");
        assert_eq!(shows(agent, false, None), screen, "no states");
        assert_eq!(shows(agent, true, Some("build")), screen, "elsewhere");
        rows.rows.chat_read(agent, &ended(false), Some(T0));
        assert_eq!(shows(agent, true, None), screen, "settled");
    }

    let unconfirmed = || rows.rows.chat_read("held", &ended(true), Some(T0));
    unconfirmed();
    rows.rows.chat_left("held");
    assert_eq!(shows("held", true, None), screen, "it left");
    unconfirmed();
    rows.rows.chat_listed(&BTreeSet::from(["other".to_owned()]));
    assert_eq!(shows("held", true, None), screen, "no longer listed");
    unconfirmed();
    rows.rows.chat_leaves(Writer::Rows);
    rows.rows.chat_joins(Writer::Rows);
    assert_eq!(shows("held", true, None), screen, "the feed ended");
}

/// A chat row is served only while a feed writes it, in a build with
/// states, of an agent the feed told, and never on a row the screen holds.
#[test]
fn a_chat_row_is_served_only_while_a_feed_tells_it() {
    let rows = Rows::new();
    let none = Recovery::default();
    rows.rows
        .chat_read("chat-a", &chat_activity("working", "none"), Some(T0));
    assert_eq!(rows.chat_served("chat-a", true, &none), None, "no feed");

    rows.rows.chat_joins(Writer::Alerts);
    rows.rows
        .chat_read("chat-a", &chat_activity("working", "none"), Some(T0));
    assert!(rows.chat_served("chat-a", true, &none).is_some());
    assert_eq!(rows.chat_served("chat-a", false, &none), None, "no states");
    assert_eq!(rows.chat_served("chat-b", true, &none), None, "never told");

    rows.rows.chat_joins(Writer::Rows);
    rows.rows.chat_leaves(Writer::Alerts);
    assert!(
        rows.chat_served("chat-a", true, &none).is_some(),
        "another feed still writes it"
    );
    assert!(rows.rows.chats_written_by(Writer::Rows));
    assert!(!rows.rows.chats_written_by(Writer::Alerts));

    rows.rows.chat_left("chat-a");
    assert_eq!(rows.chat_served("chat-a", true, &none), None, "it left");
    rows.rows
        .chat_read("chat-a", &chat_activity("working", "none"), Some(T0));
    rows.rows
        .chat_read("chat-b", &chat_activity("waiting", "none"), None);
    rows.rows
        .chat_listed(&BTreeSet::from(["chat-b".to_owned()]));
    assert_eq!(rows.chat_served("chat-a", true, &none), None, "not listed");
    let served = rows.chat_served("chat-b", true, &none).unwrap();
    assert_eq!(served.display_state.as_deref(), Some("waiting"));
    assert_eq!(served.activity_at, None, "no committed row marks activity");

    rows.layout.publish(seating(&["chat-b"]));
    assert_eq!(
        rows.chat_served("chat-b", true, &none),
        None,
        "the screen's"
    );

    rows.rows.chat_leaves(Writer::Rows);
    rows.layout.publish(seating(&[]));
    rows.rows.chat_joins(Writer::Rows);
    assert_eq!(
        rows.chat_served("chat-b", true, &none),
        None,
        "what a feed told goes with the last one"
    );
}

#[test]
fn catalog_turn_failures_are_structured_and_only_for_phones_that_ask() {
    use crate::server::{CatalogSource, HubServices};
    use crate::test_hub::{NoSessions, TestHub};
    use dure_hub_protocol::{
        frame,
        hello::{self, HubRequest},
    };

    struct Failed;
    impl CatalogSource for Failed {
        fn catalog(&self) -> HubCatalog {
            let mut catalog = NoSessions.catalog();
            let mut terminal = row("terminal");
            let mut chat = chat_session("chat");
            let shown: SessionPresentation = serde_json::from_value(json!({
                "displayState": "error",
                "turnFailure": {
                    "reason": "provider_error", "error": "server_error", "status": 503,
                    "words": "private provider text"
                }
            }))
            .unwrap();
            terminal.presentation = Some(shown.clone());
            chat.presentation = Some(shown);
            catalog.sessions.push(terminal);
            catalog.chat_sessions.push(chat);
            catalog
        }
    }

    let hub = TestHub::start(|_| HubServices::catalog_only(Arc::new(Failed)));
    let old = hello::encode_hello_for(hub.token(), HubRequest::Catalog).unwrap();
    let mut stream = hub.send(&old);
    hello::read_ack(&mut stream).unwrap();
    let before: Value = frame::read(&mut stream, frame::MAX_CATALOG_BYTES).unwrap();
    let after: Value =
        frame::read(&mut hub.ask(HubRequest::Catalog), frame::MAX_CATALOG_BYTES).unwrap();
    for (catalog, requested) in [(before, false), (after, true)] {
        for rows in ["sessions", "chat_sessions"] {
            let wire = &catalog[rows][0]["presentation"];
            assert_eq!(wire["displayState"], "error");
            if !requested {
                assert!(wire.get("turnFailure").is_none());
            } else {
                assert_eq!(
                    wire["turnFailure"],
                    json!({
                        "reason": "provider_error", "error": "server_error", "status": 503
                    })
                );
            }
        }
    }
}

/// The names are about half of a row, and Work reads the list every 2 seconds
/// (#5590). The field stays on the wire, empty: no phone reads a row without it.
#[test]
fn a_phone_that_reads_no_capabilities_gets_rows_without_their_names() {
    use crate::server::{CatalogSource, HubServices};
    use crate::test_hub::{NoSessions, TestHub};
    use dure_hub_protocol::{
        frame,
        hello::{self, HubRequest},
    };

    const NAMES: usize = 60;
    struct Busy;
    impl CatalogSource for Busy {
        fn catalog(&self) -> HubCatalog {
            let mut catalog = NoSessions.catalog();
            catalog.sessions = (0..80)
                .map(|agent| {
                    let mut row = row(&format!("agent-{agent}"));
                    row.prompt_while_working = true;
                    row.capabilities = (0..NAMES)
                        .map(|name| format!("terminal_capability_name_{name}_v1"))
                        .collect();
                    row
                })
                .collect();
            catalog
        }
    }

    let hub = TestHub::start(|_| HubServices::catalog_only(Arc::new(Busy)));
    let older = hello::encode_hello_for(hub.token(), HubRequest::Catalog).unwrap();
    let mut stream = hub.send(&older);
    hello::read_ack(&mut stream).unwrap();
    let before = frame::read_bytes(&mut stream, frame::MAX_CATALOG_BYTES).unwrap();
    let after =
        frame::read_bytes(&mut hub.ask(HubRequest::Catalog), frame::MAX_CATALOG_BYTES).unwrap();
    assert!(
        after.len() * 2 < before.len(),
        "{} of {} bytes",
        after.len(),
        before.len()
    );

    let mut older: Value = serde_json::from_slice(&before).unwrap();
    let mut newer: Value = serde_json::from_slice(&after).unwrap();
    for row in older["sessions"].as_array_mut().unwrap() {
        let names = row["capabilities"].as_array_mut().unwrap();
        assert_eq!(names.len(), NAMES, "an older phone gets them");
        names.clear();
    }
    for list in [&mut older, &mut newer] {
        list["now_unix_ms"] = Value::Null;
    }
    assert_eq!(newer, older, "nothing else differs");
}

#[test]
fn watched_turn_failures_clear_with_the_error() {
    let rows = Rows::new();
    let mut terminal = reading(EPOCH, "waiting", "error", 1);
    terminal.turn_failure = Some(hmux_session_protocol::AgentTurnFailure::RateLimit);
    rows.read("a", 1, terminal, T0);
    let shown = || json!(rows.served("a", T0));
    assert_eq!(shown()["turnFailure"], json!({"reason": "rate_limit"}));
    rows.read("a", 2, working(1), T0);
    assert!(shown().get("turnFailure").is_none());

    rows.rows.chat_joins(Writer::Rows);
    let failure = json!({"reason": "authentication_failed"});
    let chat = serde_json::from_value(json!({
        "interactionSessionId": "c", "timelineEpoch": "t", "lifecycle": "running",
        "activity": "waiting", "attention": "error", "turnCompletedSequence": "1",
        "turnFailure": failure
    }))
    .unwrap();
    let shown = || json!(rows.chat_served("chat", true, &Recovery::default()));
    rows.rows.chat_read("chat", &chat, Some(T0));
    assert_eq!(shown()["turnFailure"], failure);
    rows.rows
        .chat_read("chat", &chat_activity("working", "none"), Some(T0));
    assert!(shown().get("turnFailure").is_none());
}

#[test]
fn a_newer_reading_keeps_the_quiet_time_only_for_a_working_turn() {
    let rows = Rows::new();
    rows.rows.chat_joins(Writer::Rows);
    let quiet = || SessionPresentation {
        display_state: Some("working".into()),
        quiet_since_ms: Some(T0),
        ..SessionPresentation::default()
    };
    let serve = |activity, recovery: &Recovery| {
        rows.rows.chat_read("chat-a", &activity, Some(T0));
        let mut chat = chat_session("chat-a");
        chat.presentation = Some(quiet());
        rows.rows.serve_chats(
            std::slice::from_mut(&mut chat),
            &rows.layout.get_with_screen().1,
            true,
            recovery,
            None,
        );
        chat.presentation.unwrap().quiet_since_ms
    };
    let plain = Recovery::default();
    let working = || chat_activity("working", "none");
    assert_eq!(serve(working(), &plain), Some(T0));
    assert_eq!(serve(chat_activity("waiting", "none"), &plain), None);
    assert_eq!(
        serve(chat_activity("waiting", "approval_required"), &plain),
        None
    );
    let mut done = chat_activity("waiting", "none");
    done.turn_completed_sequence = "1".into();
    assert_eq!(serve(done, &plain), None);
    let mut compacting = working();
    compacting.compacting_since_ms = Some(T0 + 1);
    assert_eq!(serve(compacting, &plain), None);
    let wait = dure_hub_protocol::catalog::HeavyTurnWait {
        program: None,
        ahead: 1,
        since_ms: T0,
    };
    let heavy = Recovery {
        heavy_turn_waits: [("chat-a".to_owned(), wait)].into(),
        ..Recovery::default()
    };
    assert_eq!(serve(working(), &heavy), None);
    let mut resting = quiet();
    Rest {
        since_ms: T0,
        after_failure: false,
        at_limit: false,
    }
    .present(&mut resting);
    assert!(
        serde_json::to_value(resting)
            .unwrap()
            .get("quietSinceMs")
            .is_none()
    );
}

#[test]
fn heavy_turn_wait_reaches_working_and_waiting_rows_but_never_hides_attention_or_rest() {
    let rows = Rows::new();
    rows.rows.chat_joins(Writer::Rows);
    let wait = dure_hub_protocol::catalog::HeavyTurnWait {
        program: Some("cargo".to_owned()),
        ahead: 2,
        since_ms: T0,
    };
    let recovery = Recovery {
        heavy_turn_waits: [("chat-a".to_owned(), wait.clone())].into(),
        ..Recovery::default()
    };

    rows.rows
        .chat_read("chat-a", &chat_activity("working", "none"), Some(T0));
    let working = rows.chat_served("chat-a", true, &recovery).unwrap();
    assert_eq!(working.heavy_turn_wait, Some(wait.clone()));

    rows.rows.chat_read(
        "chat-a",
        &chat_activity("waiting", "approval_required"),
        Some(T0 + 5_000),
    );
    let blocked = rows.chat_served("chat-a", true, &recovery).unwrap();
    assert_eq!(blocked.display_state.as_deref(), Some("blocked"));
    assert_eq!(blocked.heavy_turn_wait, None);

    let mut resting = vec![chat_session("chat-a")];
    resting[0].presentation = Some(SessionPresentation {
        resting_since_ms: Some(T0),
        heavy_turn_wait: Some(wait),
        ..SessionPresentation::default()
    });
    rows.rows
        .chat_read("chat-a", &chat_activity("working", "none"), Some(T0));
    rows.rows.serve_chats(
        &mut resting,
        &rows.layout.get_with_screen().1,
        true,
        &recovery,
        None,
    );
    assert_eq!(
        resting[0].presentation.as_ref().unwrap().heavy_turn_wait,
        None
    );

    // An automatic recovery continuation on a waiting row must not be masked
    // by a queued heavy turn.
    let recovering = Recovery {
        continues_at_ms: [("chat-a".to_owned(), T0 + 60_000)].into(),
        ..recovery
    };
    rows.rows.chat_read(
        "chat-a",
        &chat_activity("waiting", "none"),
        Some(T0 + 6_000),
    );
    let waiting = rows.chat_served("chat-a", true, &recovering).unwrap();
    assert_eq!(waiting.continues_at_ms, Some(T0 + 60_000));
    assert_eq!(waiting.heavy_turn_wait, None);
}
