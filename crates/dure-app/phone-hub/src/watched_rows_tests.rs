//! What the hub's own reader read, as this box's catalog serves it (#1993).

use super::*;
use crate::layout::{SessionPlacement, SidebarLayout};
use crate::test_hub::BOX_ID;
use dure_hub_protocol::catalog::HubCatalogEntry;
use serde_json::json;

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
    rows: WatchedRows,
}

impl Rows {
    fn new() -> Self {
        let layout = Arc::new(LayoutState::default());
        let rows = WatchedRows::new(Arc::clone(&layout));
        Self { layout, rows }
    }

    fn read(&self, key: &str, revision: u64, reading: Reading, now_ms: u64) {
        self.rows.read(Read {
            key,
            workspace_id: WORKSPACE,
            revision,
            reading,
            now_ms,
        });
    }

    /// The row of `key` in this box's catalog, as served at `now_ms`.
    fn served(&self, key: &str, now_ms: u64) -> Option<SessionPresentation> {
        let mut rows = vec![row(key)];
        self.rows
            .serve(&mut rows, &self.layout.get_with_screen().1, now_ms);
        rows.remove(0).presentation
    }
}

/// This box's catalog row of `key`, in the generation the readings name.
fn row(key: &str) -> HubCatalogEntry {
    let mut session = crate::test_hub::descriptor();
    session.session_id = key.into();
    session.workspace_id = WORKSPACE.into();
    session.terminal_epoch = EPOCH.into();
    crate::catalog::entry_from(&session, BOX_ID, "Laptop")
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

    rows.read("a", 2, working(0), T0 + 5_000);
    let served = rows.served("a", T0 + 5_000).unwrap();
    assert_eq!(served.display_state.as_deref(), Some("working"));
    assert_eq!(served.activity_at, Some(T0 + 5_000));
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
    rows.rows
        .serve(&mut served, &rows.layout.get_with_screen().1, T0 + 2_000);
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
        workspace_id: "another-workspace",
        revision: 1,
        reading: working(0),
        now_ms: T0,
    });
    assert_eq!(rows.served("elsewhere", T0), None);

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
    rows.rows.serve(&mut served, &before, T0);
    assert_eq!(state(served[0].presentation.as_ref()), Some("working"));
    let mut served = vec![row("a")];
    rows.rows
        .serve(&mut served, &rows.layout.get_with_screen().1, T0);
    assert_eq!(served[0].presentation, None);
}

/// A complete pass keeps only the agents it listed, and a stopped reader
/// keeps nothing.
#[test]
fn a_pass_keeps_only_what_it_listed() {
    let rows = Rows::new();
    rows.read("a", 1, working(0), T0);
    rows.read("b", 1, working(0), T0);
    rows.rows.keep_only(&BTreeSet::from(["a".to_owned()]));
    assert!(rows.served("a", T0).is_some());
    assert_eq!(rows.served("b", T0), None);
    rows.rows.clear();
    assert_eq!(rows.served("a", T0), None);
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
