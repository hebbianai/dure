//! OSC 7501, the Program Status Protocol 0.3, on the terminal side.
//!
//! A program asks whether its terminal speaks the protocol (`OSC 7501;?`) and,
//! once answered, reports its own state. The Host answers and keeps the
//! records the program wrote. They are presentation from the program about
//! itself, as trustworthy as the screen it draws. They never change the
//! provider's lifecycle or the source of its observations. Without hooks,
//! only a known program's own working and done can count a completion.
//! They are published only beside a running agent. They change
//! the agent's activity and attention, and when a reported end settles, only
//! as the last four items below say; nothing else lets them. The one key
//! they ever lead the Host to write is an Enter for a sender: a brief's the
//! program never read (`brief_submit`, below), or that of a message still on
//! its line, where any status will do, or none from a program that this
//! terminal silences (`left_message`). The Host reads them in twelve places:
//! - while the program reports `blocked`, nothing admitted for a sender
//!   answers its dialog: a prompt to a running conversation refuses, and a
//!   fresh brief and draft-guarded input wait
//!   (`TerminalReplay::terminal_dialog_open`);
//! - during a turn it admits a prompt only while the program says `working`;
//! - before the provider's first report it admits a prompt to the conversation
//!   the launch named only while the program says `idle` or `done`
//!   (`TerminalReplay::rests_before_its_first_report`);
//! - before that report it admits a fenced stop only while the program says
//!   `idle`, or a resumed open review was freed as `done` before any input
//!   (`TerminalReplay::is_stop_boundary`);
//! - the person's bare Enter while the program reports `blocked` answers that
//!   dialog, as does a key the dialog surely took
//!   (`TerminalReplay::dialog_awaits_its_answer`), and the program reporting
//!   itself at rest afterwards ends that answer's wait
//!   (`TerminalReplay::program_status_changed`), as does its closing that
//!   dialog with no turn reported in time after (`turnless_submit`);
//! - a dialog the program reports open that nothing else reports is
//!   published as a wait on the person, over the provider's state rather
//!   than folded into it (see `terminal_dialog`);
//! - an Enter that arrived while the program rested, after which it reported
//!   itself neither working nor blocked and is back at its empty prompt,
//!   started no turn, as did one beside background work it said it worked
//!   for, with no turn reported since (`turnless_submit`);
//! - a fresh brief's Enter that reached the program before it reported
//!   itself at rest, after which it rested and was never busy, was never
//!   read, and the Host writes it again once (`brief_submit`);
//! - the one exception that keeps an agent working (#1620): where the
//!   provider reports ordered events and a prompt was submitted while the
//!   program said `working`, the end the provider reports for that turn waits
//!   for the next turn's end, which runs the queued prompt, or for the program
//!   to rest (`idle` or `done`) or stop reporting, whichever comes first. A
//!   program that keeps saying `working` after a turn with nothing submitted
//!   into it changes nothing (`queued_turn`);
//! - a prompt that began while the agent stood at its provider's limit, after
//!   which the program shows its `error` again and the provider reports
//!   nothing more, was dropped, and the agent stands at that limit still
//!   (`dropped_prompt`);
//! - a turn whose end the provider never reports, such as one the person
//!   cancelled, is over once a program known to say so shows itself at rest
//!   (`unreported_end`). For a controller turn the same program's work
//!   holds the lease through silence and only done counts a completion;
//! - where the provider is reported through ordered events, the question or
//!   approval it reported is raised once the program shows a dialog and ends
//!   when that dialog closes. Elsewhere a dialog that closes after key input
//!   reached the prompt leaves it, and the program then being `idle` ends
//!   its attention. The end of a turn ends it too, unless the program still
//!   reports a dialog open (see `provider_prompt`).
//!
//! A `blocked` can also be a review left open at the program's own prompt.
//! Once the provider's report says that the turn asks for nothing, the record
//! says `done`, so every place above reads the same (see `open_review`).
//!
//! When the Host sees an agent start, it keeps only the records that agent
//! can call its own (see `attribution`).
mod attribution;
mod open_review;
mod records;
mod report;

use super::agent_runtime::InputAcknowledgement;
use super::line_reading::LINE_SETTLE;
use super::osc_scanner::{OscFilter, OscScanEvent, OscScanner, OscTerminator};
use super::provider_prompt::REPORT_DELAY;
use super::{InterruptKey, TerminalReplay, TerminalReplayError};
use crate::local_protocol::{
    AgentProvider, AgentRuntimeLifecycle, AgentRuntimeStateProjection, ProgramStatusBlockedKind,
    ProgramStatusProjection, ProgramStatusState,
};
use open_review::OpenReviews;
use records::{ProgramStatusRecords, RootWork};
use report::{ProgramStatusCommand, RecordId};
use std::time::{Duration, Instant};

const PROGRAM_STATUS: usize = 0;
const PROMPT_MARK: usize = 1;
const PROGRAM_STATUS_PREFIX: &[u8] = b"7501;";
const PROMPT_MARK_PREFIX: &[u8] = b"133;";
/// The protocol bounds a whole sequence, from `ESC ]` through its terminator.
const MAX_SEQUENCE_BYTES: usize = 4096;
const OSC_INTRODUCER_BYTES: usize = 2;
const FILTERS: &[OscFilter] = &[
    OscFilter {
        prefix: PROGRAM_STATUS_PREFIX,
        max_payload_bytes: MAX_SEQUENCE_BYTES - OSC_INTRODUCER_BYTES - 1,
    },
    // Only the OSC 133 command letter matters; options may follow it.
    OscFilter {
        prefix: PROMPT_MARK_PREFIX,
        max_payload_bytes: 1024,
    },
];

/// What an adapter that knows a program says of its status.
type ProgramStatusCheck = fn(&ProgramStatusProjection) -> bool;

/// Which provider reports its controller turns, and how long to let it rest.
type ControllerTurn = fn(&str, ProgramStatusState) -> Option<(AgentProvider, Duration)>;

/// The same of the menus of a provider's program.
type MenuRow = fn(&str) -> Option<&'static str>;

/// A matcher for a full-screen startup dialog a provider draws without
/// reporting OSC 7501 `blocked`.
type StartupDialog = fn(&str) -> Option<fn(&str) -> bool>;

/// How the Host is to read what this terminal's program reports, from the
/// adapter that knows the program.
#[derive(Clone, Copy, Debug)]
pub struct ProgramStatusAdapter {
    /// The status only says that the program left a review open
    /// (`open_review`).
    pub is_open_review: ProgramStatusCheck,
    /// The status says that the program's turn is over, though the provider
    /// may never report its end (`unreported_end`).
    pub ends_turn: ProgramStatusCheck,
    /// The program can confirm work and completion without provider hooks.
    pub controller_turn: ControllerTurn,
    /// The program reports a status, but this terminal keeps it from doing so,
    /// so its silence does not set it apart (`left_message`).
    pub silenced: bool,
    /// How the row begins that a provider's program draws under each menu it
    /// reports no status for (`terminal_dialog`).
    pub menu_row: MenuRow,
    /// How a row begins inside the provider's usage-limit menu, beside
    /// `menu_row`, so the Host tells that menu apart from `/model` and its
    /// other panels (`terminal_dialog`).
    pub limit_menu_heading: MenuRow,
    /// Matcher for a startup dialog a provider draws without reporting OSC
    /// 7501 `blocked` (`terminal_dialog`).
    pub startup_dialog: StartupDialog,
}

pub(super) struct ProgramStatus {
    ends_turn: ProgramStatusCheck,
    controller_turn: ControllerTurn,
    silenced: bool,
    menu_row: MenuRow,
    limit_menu_heading: MenuRow,
    startup_dialog: StartupDialog,
    scanner: OscScanner,
    open_reviews: OpenReviews,
    records: ProgramStatusRecords,
    /// The launch itself starts an empty turn for this provider. A submit
    /// gives it content, even if the program merges the input into that turn.
    empty_launch_turn: Option<AgentProvider>,
    /// The dialog the root record reports open, while it does.
    open_dialog: Option<OpenDialog>,
    /// How many changes left the root record busy (`working` or
    /// `blocked`), so a reader can tell whether the program took anything
    /// up since it last looked.
    busy_reports: u64,
}

/// One dialog the program reports open: of which kind, since when, and
/// under which name.
#[derive(Clone, Debug)]
struct OpenDialog {
    kind: Option<ProgramStatusBlockedKind>,
    since: Instant,
    named: NamedDialog,
}

/// The same of the name the program gives its dialog (`msg`), and how many
/// keys that may answer or dismiss it reached the terminal since the program
/// reported it under that name: after one, the program may have closed it
/// before the Host read so. A program can go from one dialog to the next
/// without closing any, and only the name then says so: two background
/// agents that ask at once, say (#2705).
#[derive(Clone, Debug)]
struct NamedDialog {
    name: Option<String>,
    since: Instant,
    keys: u32,
}

impl Default for ProgramStatus {
    fn default() -> Self {
        Self {
            ends_turn: |_| false,
            controller_turn: |_, _| None,
            silenced: false,
            menu_row: |_| None,
            limit_menu_heading: |_| None,
            startup_dialog: |_| None,
            scanner: OscScanner::new(FILTERS),
            open_reviews: OpenReviews::default(),
            records: ProgramStatusRecords::default(),
            empty_launch_turn: None,
            open_dialog: None,
            busy_reports: 0,
        }
    }
}

/// Since when the program has shown what it shows, and how many times it had
/// reported itself busy by then: a rest it left for work and came back to
/// is another one, however short that work was.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ShownSince {
    busy_reports: u64,
    since: Instant,
}

impl ShownSince {
    pub(super) fn deadline(self, duration: Duration) -> Option<Instant> {
        self.since.checked_add(duration)
    }

    /// Whether that is as long ago as a provider's report may take.
    pub(super) fn outlasts_a_report(self, now: Instant) -> bool {
        now.saturating_duration_since(self.since) >= REPORT_DELAY
    }
}

#[derive(Debug, Default, Eq, PartialEq)]
pub(super) struct ProgramStatusIngest {
    /// The support reply owed to the program, if it asked in this read.
    pub probe_reply: Vec<u8>,
    pub records_changed: bool,
    /// A dialog the program reported open closed in this read, whatever
    /// the program went on to report.
    pub dialog_closed: bool,
}

impl ProgramStatus {
    /// Applies one serialized PTY read in stream order, received at `now`.
    pub(super) fn ingest(&mut self, bytes: &[u8], now: Instant) -> ProgramStatusIngest {
        let Self {
            ends_turn: _,
            controller_turn: _,
            silenced: _,
            menu_row: _,
            limit_menu_heading: _,
            startup_dialog: _,
            scanner,
            open_reviews,
            records,
            empty_launch_turn: _,
            open_dialog,
            busy_reports,
        } = self;
        let mut ingest = ProgramStatusIngest::default();
        // Each change is followed on its own, so a dialog that closes and
        // opens again within one read is a new dialog, its close is noted
        // even when another opens later in the read, and work that starts
        // and ends within one read was still reported.
        let mut changed = |records: &ProgramStatusRecords, changed: bool| {
            if changed {
                ingest.records_changed = true;
                ingest.dialog_closed |= follow_blocked(records, open_dialog, now);
                if records.root_state().is_some_and(|state| !at_rest(state)) {
                    *busy_reports = busy_reports.saturating_add(1);
                }
            }
        };
        let mut probe_reply_owed = None;
        scanner.ingest(bytes, |event| match event {
            OscScanEvent::Osc {
                filter: PROGRAM_STATUS,
                payload,
                terminator,
            } => {
                if OSC_INTRODUCER_BYTES + payload.len() + terminator.bytes().len()
                    > MAX_SEQUENCE_BYTES
                {
                    return;
                }
                match report::parse(&payload[PROGRAM_STATUS_PREFIX.len()..]) {
                    // One reply per read at most: replayed or pasted probes
                    // cannot amplify into more PTY input than they occupy.
                    Some(ProgramStatusCommand::Query) if probe_reply_owed.is_none() => {
                        probe_reply_owed = Some(probe_reply(terminator));
                        records.mark_probe_answered();
                    }
                    Some(ProgramStatusCommand::Query) | None => {}
                    Some(ProgramStatusCommand::Report { id, record }) => {
                        // Only the root record speaks of the agent's turn.
                        let record = if id == RecordId::root() {
                            open_reviews.reported(record)
                        } else {
                            record
                        };
                        let report = records.report(id, record, now);
                        changed(records, report);
                    }
                    Some(ProgramStatusCommand::Clear { id }) => {
                        if id == RecordId::root() {
                            open_reviews.clear_resumed_review();
                        }
                        let clear = records.clear(&id);
                        changed(records, clear);
                    }
                }
            }
            OscScanEvent::Osc {
                filter: PROMPT_MARK,
                payload,
                ..
            } => {
                if is_prompt_start(&payload[PROMPT_MARK_PREFIX.len()..]) {
                    let ended = records.end_activity();
                    changed(records, ended);
                }
            }
            OscScanEvent::Osc { .. } => {}
            OscScanEvent::FullReset => {
                open_reviews.clear_resumed_review();
                let cleared = records.clear_all();
                changed(records, cleared);
            }
        });
        if let Some(reply) = probe_reply_owed {
            ingest.probe_reply = reply;
        }
        ingest
    }

    pub(super) fn root(&self) -> Option<ProgramStatusProjection> {
        self.records.root()
    }

    fn state(&self) -> Option<ProgramStatusState> {
        self.records.root_state()
    }

    /// A queued message or dialog answer shares the running turn. A new
    /// turn must see its own work, even when startup or resume said done.
    pub(super) fn controller_submitted(&mut self, continuing: bool) {
        self.empty_launch_turn = None;
        if !continuing || self.turn_state().is_none_or(at_rest) {
            self.records.work = None;
        } else if let Some(RootWork::Drawn { interrupted_at, .. }) = &mut self.records.work {
            *interrupted_at = None;
        }
    }

    pub(super) fn settle_controller_turn(&mut self) {
        self.empty_launch_turn = None;
        // A retry can go straight from error to done. Every other settled
        // outcome consumes the working report exactly once.
        if self.state() != Some(ProgramStatusState::Error) {
            self.records.work = None;
        }
    }

    pub(super) fn turn_state(&self) -> Option<ProgramStatusState> {
        match self.records.work {
            Some(RootWork::Drawn {
                state,
                unreadable_since,
                ..
            }) => unreadable_since.is_none().then_some(state),
            _ => self.state(),
        }
    }

    pub(super) fn drawn_work(&self) -> bool {
        matches!(self.records.work, Some(RootWork::Drawn { .. }))
    }

    pub(super) fn forget_drawn_work(&mut self) {
        if self.drawn_work() {
            self.records.work = None;
        }
    }

    /// A split repaint hides the reading and interrupts rest. Repeated
    /// fragments cannot renew it. A real dialog instead reports Blocked.
    pub(super) fn drawn_unreadable(&mut self, now: Instant) {
        if let Some(RootWork::Drawn {
            unreadable_since, ..
        }) = &mut self.records.work
        {
            unreadable_since.get_or_insert(now);
        }
    }

    pub(super) fn expire_drawn_repaint(&mut self, now: Instant) {
        if let Some(RootWork::Drawn {
            unreadable_since: Some(start),
            ..
        }) = self.records.work
            && now.saturating_duration_since(start) >= LINE_SETTLE
        {
            self.records.work = None;
        }
    }

    /// Cline clears a draft on Ctrl+C (or exits without one). Continue
    /// draws an explicit interrupted outcome. Only these combinations
    /// paint a cancellation like an ordinary answer.
    pub(super) fn drawn_interrupt(
        &mut self,
        key: InterruptKey,
        dialog: Option<ProgramStatusBlockedKind>,
        now: Instant,
    ) {
        use AgentProvider::{Cline, CommandCode};
        use InterruptKey::Escape;
        use ProgramStatusState::{Blocked, Working};

        self.expire_drawn_repaint(now);
        if let Some(RootWork::Drawn {
            provider,
            state,
            interrupted_at,
            ..
        }) = &mut self.records.work
            && matches!(
                (*provider, *state, key, dialog),
                (Cline, Working, Escape, None)
                    | (CommandCode, Working, _, None)
                    // Escape dismisses the approval with the usual finish.
                    // Ctrl+C leaves the menu up.
                    | (CommandCode, Blocked, Escape, Some(ProgramStatusBlockedKind::Permission))
            )
        {
            *interrupted_at = Some(now);
        }
    }

    pub(super) fn drawn_interrupted(&self) -> bool {
        matches!(
            self.records.work,
            Some(RootWork::Drawn {
                interrupted_at: Some(_),
                ..
            })
        )
    }

    /// A standing answer, including one on resume, cannot start a turn.
    pub(super) fn drawn(
        &mut self,
        provider: AgentProvider,
        state: ProgramStatusState,
        now: Instant,
    ) {
        // A complete screen may arrive before the next periodic tick.
        self.expire_drawn_repaint(now);
        if let Some(RootWork::Drawn {
            working_at,
            state: previous,
            unreadable_since,
            interrupted_at,
            ..
        }) = &mut self.records.work
        {
            *previous = state;
            *unreadable_since = None;
            if state == ProgramStatusState::Working {
                *working_at = now;
                // Even a denied approval finished repainting within 145 ms
                // under load. A spinner that persists can mean the key
                // just closed a menu.
                if interrupted_at.is_some_and(|key| {
                    now.saturating_duration_since(key) >= Duration::from_millis(250)
                }) {
                    *interrupted_at = None;
                }
            }
        } else if state == ProgramStatusState::Working {
            self.records.work = Some(RootWork::Drawn {
                provider,
                working_at: now,
                state,
                unreadable_since: None,
                interrupted_at: None,
            });
        }
    }

    fn controller_work(&self, provider: AgentProvider) -> Option<(Instant, Duration)> {
        let (expected, working_at, rest) = match self.records.work? {
            RootWork::Reported(at) => {
                let (expected, rest) =
                    (self.controller_turn)(self.records.root_app()?, self.state()?)?;
                (expected, at, rest)
            }
            // Linux PTY: up to 105 ms between queued messages, 688 ms
            // to the last repaint and 427 ms on resize. Use the same
            // one-second interval for rest and incomplete repaints.
            RootWork::Drawn {
                provider,
                working_at,
                ..
            } => (provider, working_at, LINE_SETTLE),
        };
        (provider == expected).then_some((working_at, rest))
    }

    pub(super) fn controller_rest(
        &self,
        provider: AgentProvider,
        now: Instant,
    ) -> Option<Duration> {
        let (working_at, rest) = self.controller_work(provider)?;
        let bound = Duration::from_millis(super::AGENT_STATE_REPORT_MAX_WORKING_TTL_MS);
        (now.saturating_duration_since(working_at) < bound).then_some(rest)
    }

    /// Whether the program says that its turn is over
    /// (`ProgramStatusAdapter::ends_turn`).
    pub(super) fn ends_turn(&self, controller: bool) -> bool {
        if controller && self.drawn_work() {
            return self.turn_state().is_some_and(at_rest);
        }
        self.root().is_some_and(|root| {
            if !(self.ends_turn)(&root) {
                return false;
            }
            // A controller-only program cannot end a turn owned by hooks.
            controller
                || root
                    .app
                    .as_deref()
                    .and_then(|app| (self.controller_turn)(app, root.state))
                    .is_none()
        })
    }

    /// Since when the program shows what it shows `now`: since `before`, if it
    /// was not busy in between.
    pub(super) fn shown_since(&self, before: Option<ShownSince>, now: Instant) -> ShownSince {
        before
            .filter(|before| before.busy_reports == self.busy_reports)
            .unwrap_or(ShownSince {
                busy_reports: self.busy_reports,
                since: now,
            })
    }

    /// How many times the program has reported itself busy (`working` or
    /// `blocked`) so far.
    pub(super) fn busy_reports(&self) -> u64 {
        self.busy_reports
    }

    /// The terminal's provider is the agent itself, its first and only
    /// program.
    pub(super) fn direct_launch(&mut self) {
        self.records.mark_direct_launch();
    }

    pub(super) fn managed_shell(&mut self, provider: AgentProvider) {
        self.records.mark_managed_shell(provider);
    }

    /// Process inspection found no agent in the terminal. The finding stays
    /// current until `current_until`.
    pub(super) fn seen_without_agent(&mut self, current_until: Instant) {
        self.records.mark_seen_without_agent(current_until);
    }

    /// An agent started, possibly after it reported (#901). Removes what an
    /// earlier command may have reported and returns whether any record was
    /// removed. A dialog the agent kept stays dated from its report; one that
    /// was removed is no longer open.
    pub(super) fn agent_started(&mut self, now: Instant, observed: Option<AgentProvider>) -> bool {
        let removed = self.records.keep_for_starting_agent(now, observed);
        if self.records.root_state() != Some(ProgramStatusState::Done) {
            self.open_reviews.clear_resumed_review();
        }
        // A dialog that closes here was an earlier command's, not one the
        // agent closed.
        let _ = follow_blocked(&self.records, &mut self.open_dialog, now);
        removed
    }

    /// Since when the program has reported its current dialog open
    /// (`blocked`), while it still does. A blocked report of the same kind
    /// keeps the time; one of another kind is another dialog, such as the
    /// permission prompt a program draws once the person answered the last.
    pub(super) fn blocked_since(&self) -> Option<Instant> {
        self.open_dialog.as_ref().map(|dialog| dialog.since)
    }

    /// Since when the program has reported its current dialog open under the
    /// name it gives it now.
    pub(super) fn dialog_named_since(&self) -> Option<Instant> {
        self.open_dialog.as_ref().map(|dialog| dialog.named.since)
    }

    /// The person submitted, pressed Escape or typed a key the dialog took
    /// as its answer while the program reported a dialog open. That may have
    /// answered it, and the program may already show the next one under the
    /// same report, so the dialog still reported is dated from now.
    pub(super) fn restart_dialog(&mut self, now: Instant) {
        if let Some(dialog) = &mut self.open_dialog {
            dialog.since = now;
        }
        self.dialog_may_be_answered();
    }

    /// A key that may answer or dismiss a dialog reached the terminal: a
    /// submit, Escape, or a key such as Ctrl+C or the Host's own answer to
    /// an approval. No key is surely the open dialog's until the program
    /// reports again.
    pub(super) fn dialog_may_be_answered(&mut self) {
        if let Some(dialog) = &mut self.open_dialog {
            dialog.named.keys = dialog.named.keys.saturating_add(1);
        }
    }

    /// Whether the program reports a dialog open that no key may have
    /// answered or dismissed since it reported it under the name it gives it
    /// now.
    pub(super) fn dialog_unanswered(&self) -> bool {
        self.open_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.named.keys == 0)
    }

    /// The agent exited and took its status along. Returns whether any
    /// record was removed.
    pub(super) fn clear(&mut self) -> bool {
        self.empty_launch_turn = None;
        self.forget_turn();
        self.open_dialog = None;
        self.records.clear_all()
    }
}

/// Follows the root record after one change: the dialog it reports open,
/// dated from its first report and from any change of kind, and its name from
/// any change of that too. The program read at most one of the keys that may
/// have answered a dialog before it showed the next, so the rest may reach
/// that one. Returns whether the change closed it.
fn follow_blocked(
    records: &ProgramStatusRecords,
    open_dialog: &mut Option<OpenDialog>,
    now: Instant,
) -> bool {
    let root = records
        .root()
        .filter(|root| root.state == ProgramStatusState::Blocked);
    let before = open_dialog.take();
    let closed = before.is_some() && root.is_none();
    let keys_in_flight = before
        .as_ref()
        .map_or(0, |open| open.named.keys.saturating_sub(1));
    *open_dialog = root.map(|root| {
        let kind = root.blocked_kind;
        let named = NamedDialog {
            name: root.message,
            since: now,
            keys: keys_in_flight,
        };
        match before.filter(|open| open.kind == kind) {
            Some(open) if open.named.name == named.name => open,
            Some(open) => OpenDialog { named, ..open },
            None => OpenDialog {
                kind,
                since: now,
                named,
            },
        }
    });
    closed
}

/// Neither working nor waiting on the person: idle, done or failed.
fn at_rest(state: ProgramStatusState) -> bool {
    matches!(
        state,
        ProgramStatusState::Idle | ProgramStatusState::Done | ProgramStatusState::Error
    )
}

impl TerminalReplay {
    pub(crate) fn observe_empty_launch_turn(&mut self, provider: AgentProvider) {
        self.program_status.empty_launch_turn = Some(provider);
    }

    pub(super) fn empty_launch_turn(&self) -> bool {
        self.program_status
            .empty_launch_turn
            .is_some_and(|provider| self.current_agent_provider() == Some(provider))
    }

    /// Has the Host read this terminal's program as `adapter` knows it, from
    /// now on.
    pub fn read_program_status_with(&mut self, adapter: ProgramStatusAdapter) {
        self.program_status.open_reviews.is_one = adapter.is_open_review;
        self.program_status.ends_turn = adapter.ends_turn;
        self.program_status.controller_turn = adapter.controller_turn;
        self.program_status.silenced = adapter.silenced;
        self.program_status.menu_row = adapter.menu_row;
        self.program_status.limit_menu_heading = adapter.limit_menu_heading;
        self.program_status.startup_dialog = adapter.startup_dialog;
    }

    fn running_provider_id(&self) -> Option<&str> {
        match self.current_agent_provider() {
            Some(agent) => Some(agent.as_str()),
            None => Some(
                self.provider_conversation_identity
                    .as_ref()?
                    .provider_id
                    .as_str(),
            ),
        }
    }

    /// How the row begins that the running provider's program draws under
    /// its menus.
    pub(super) fn menu_row(&self) -> Option<&'static str> {
        (self.program_status.menu_row)(self.running_provider_id()?)
    }

    /// How a row begins inside the running provider's usage-limit menu.
    pub(super) fn limit_menu_heading(&self) -> Option<&'static str> {
        (self.program_status.limit_menu_heading)(self.running_provider_id()?)
    }

    /// The screen matcher for an unreported startup dialog of this terminal's
    /// provider, if its adapter knows one. Falls back to `launch_provider` so
    /// a managed launch is guarded before the first process-inspection sample
    /// or conversation identity arrives.
    pub(super) fn startup_dialog_matcher(&self) -> Option<fn(&str) -> bool> {
        let provider = if let Some(agent) = self.current_agent_provider() {
            agent.as_str()
        } else if let Some(identity) = self.provider_conversation_identity.as_ref() {
            identity.provider_id.as_str()
        } else {
            self.launch_provider?.as_str()
        };
        (self.program_status.startup_dialog)(provider)
    }

    /// Whether the program is one that reports its status: it has, or only
    /// this terminal keeps it from doing so.
    pub(super) fn program_speaks_status(&self) -> bool {
        self.program_status.silenced || self.program_state().is_some()
    }

    /// What the program last reported about itself, if anything.
    pub(super) fn program_state(&self) -> Option<ProgramStatusState> {
        self.program_status.state()
    }

    /// A matching working report can veto a stop even beside an older
    /// provider event. The lease bound never gives permission to stop.
    pub(super) fn program_reports_work(&self) -> bool {
        self.program_state() == Some(ProgramStatusState::Working)
            && self
                .current_agent_provider()
                .and_then(|provider| self.program_status.controller_work(provider))
                .is_some()
    }

    /// Whether the program last reported itself at rest (see `at_rest`).
    pub(super) fn program_rests(&self) -> bool {
        self.program_state().is_some_and(at_rest)
    }

    /// Both reported and drawn work use the same lease and continuous
    /// rest, dated at the PTY read. A different outcome restarts the grace.
    pub(super) fn program_work_changed(
        &mut self,
        previous: Option<ProgramStatusState>,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let started = self.follow_program_work(now)?;
        if self.controller_rest(now).is_some() {
            self.may_have_left_work |= !self.empty_launch_turn();
            let state = self.program_status.turn_state();
            if self.program_status.drawn_work() && state == Some(ProgramStatusState::Working) {
                self.working_deadline = self.default_working_deadline(now);
            }
            let before = self.rest_beside_turn.filter(|_| state == previous);
            self.rest_beside_turn = state
                .is_some_and(at_rest)
                .then(|| self.program_status.shown_since(before, now));
        }
        Ok(started)
    }

    /// Publishes the program's changed records. A program that reports
    /// itself at rest (idle, done or failed: neither working nor waiting on
    /// the person) has closed the dialog it reported open, so the person's
    /// Enter that answered that dialog was taken up. The dialog was open when
    /// that Enter arrived and these records were ingested after it, but that
    /// is the order the Host ingests, not the order the program wrote: a rest
    /// written just before the program read the Enter can settle it too. That
    /// is why only a bare Enter, with no text the Host counted, answers a
    /// dialog: had the dialog already closed, it submitted an empty prompt.
    /// One the program goes on working from may have started a turn, so it
    /// does not settle it at once: leaving the dialog for that work starts
    /// the time in which that turn is reported (`turnless_submit`). A
    /// cleared or unchanged record says nothing, so neither settles it.
    /// Such work also ends a confirmation of a sign-in the person answered.
    /// Any change moves the start of an agent whose brief is held
    /// (`held_brief`).
    /// Nothing the provider reported changes, so semantic idle age stays put,
    /// unless the program shows the provider's own question or approval or
    /// is past it (`follow_provider_prompt`).
    pub(super) fn program_status_changed(
        &mut self,
        dialog_closed: bool,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        if self.program_state() == Some(ProgramStatusState::Working) {
            self.program_works_past_sign_in_confirmation();
        }
        let previous = self
            .running_agent()
            .and_then(|state| state.program_status.as_ref())
            .map(|root| root.state);
        let started = self.program_work_changed(previous, now)?;
        self.program_reported_past_start();
        self.held_brief_start_moved(now);
        // A manual /compact may be cancelled without a provider hook.
        // Use a fresh program report, never an idle record from before it.
        if self.compacting_since().is_some()
            && self.program_rests()
            && self
                .agent_runtime_state
                .as_ref()
                .is_some_and(|state| state.activity == super::AgentRuntimeActivity::Waiting)
        {
            self.finish_compaction();
        }
        self.program_rest_ends_queue(now);
        // The fold that raises a prompt or ends its episode publishes the
        // program's records with it.
        let projection = match self.follow_provider_prompt(dialog_closed, now)? {
            Some(projection) => Some(projection),
            None => self.republish_presentation(now)?,
        };
        if self.program_rests() {
            self.acknowledge_controller_submit(InputAcknowledgement::ProgramAtRest);
        } else if dialog_closed && self.program_state().is_some() {
            self.answered_dialog_left(now);
        }
        self.follow_brief_submit(now);
        Ok(projection.or(started))
    }

    /// Whether the program reports itself blocked on its person (OSC 7501
    /// `state=blocked`): a dialog of its own takes the terminal's keys, so
    /// text and Enter written now would answer it, whatever it has selected.
    /// Writes read it through `terminal_dialog_open`, with the other dialog
    /// that holds the keys. Ordinary input is not admitted, so it still
    /// answers the dialog: what the person types, and also `dure enter` and
    /// `hmux send-keys` (#910). It reads the record whether or not an agent
    /// is observed, since holding writes back is its only use here.
    #[must_use]
    pub(super) fn program_reports_blocked(&self) -> bool {
        self.program_state() == Some(ProgramStatusState::Blocked)
    }

    /// Program status is published only beside a running agent.
    pub(super) fn program_status_projection(
        &self,
        lifecycle: AgentRuntimeLifecycle,
    ) -> Option<Box<ProgramStatusProjection>> {
        (lifecycle == AgentRuntimeLifecycle::Running)
            .then(|| self.program_status.root())
            .flatten()
            .map(Box::new)
    }
}

/// The supporting terminal echoes the query body with the query's terminator.
fn probe_reply(terminator: OscTerminator) -> Vec<u8> {
    [b"\x1b]7501;?".as_slice(), terminator.bytes()].concat()
}

/// OSC 133 `A` (prompt start), with or without options.
fn is_prompt_start(command: &[u8]) -> bool {
    command == b"A" || command.starts_with(b"A;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_protocol::{ProgramStatusBlockedKind, ProgramStatusState};

    fn at() -> Instant {
        Instant::now()
    }

    fn state(status: &ProgramStatus) -> Option<ProgramStatusState> {
        status.root().map(|root| root.state)
    }

    #[test]
    fn drawn_interrupts_belong_to_one_program_and_one_repaint() {
        use AgentProvider::{Cline, CommandCode, Continue};
        use InterruptKey::{ControlC, Escape};
        use ProgramStatusState::{Done, Working};

        for (provider, key, cancels) in [
            (Cline, Escape, true),
            (Cline, ControlC, false),
            (CommandCode, Escape, true),
            (CommandCode, ControlC, true),
            (Continue, ControlC, false),
        ] {
            let mut status = ProgramStatus::default();
            let now = Instant::now();
            status.drawn(provider, Working, now);
            status.drawn_unreadable(now);
            status.drawn_interrupt(key, None, now);
            status.drawn(provider, Working, now + Duration::from_millis(20));
            assert_eq!(status.drawn_interrupted(), cancels);
            let later = now + Duration::from_millis(500);
            status.drawn(provider, Working, later);
            status.drawn(provider, Done, later);
            assert!(!status.drawn_interrupted());
            status.drawn_interrupt(key, None, later);
            assert!(!status.drawn_interrupted());
        }
    }

    #[test]
    fn only_escape_at_a_visible_command_code_approval_cancels() {
        use ProgramStatusBlockedKind::{Permission, Question};

        let mut status = ProgramStatus::default();
        let now = Instant::now();
        status.drawn(AgentProvider::CommandCode, ProgramStatusState::Working, now);
        status.drawn(AgentProvider::CommandCode, ProgramStatusState::Blocked, now);
        status.drawn_interrupt(InterruptKey::ControlC, Some(Permission), now);
        assert!(!status.drawn_interrupted());
        status.drawn_interrupt(InterruptKey::Escape, Some(Question), now);
        assert!(!status.drawn_interrupted());
        status.drawn_unreadable(now);
        status.drawn_interrupt(InterruptKey::Escape, None, now);
        assert!(!status.drawn_interrupted());
        status.drawn(AgentProvider::CommandCode, ProgramStatusState::Blocked, now);
        status.drawn_interrupt(InterruptKey::Escape, Some(Permission), now);
        assert!(status.drawn_interrupted());
    }

    #[test]
    fn unreadable_frames_cannot_extend_a_repaint_or_confirm_a_stale_finish() {
        let mut status = ProgramStatus::default();
        let now = Instant::now();
        let provider = AgentProvider::Cline;
        status.drawn(provider, ProgramStatusState::Working, now);
        status.drawn_unreadable(now);
        status.drawn_unreadable(now + Duration::from_millis(800));
        assert!(status.drawn_work());
        assert_eq!(status.turn_state(), None);
        status.drawn(
            provider,
            ProgramStatusState::Done,
            now + Duration::from_secs(1),
        );
        assert!(!status.drawn_work());
    }

    #[test]
    fn a_probe_is_answered_once_per_read_with_its_own_terminator() {
        let mut status = ProgramStatus::default();
        assert_eq!(
            status.ingest(b"\x1b]7501;?\x1b\\", at()).probe_reply,
            b"\x1b]7501;?\x1b\\"
        );
        assert_eq!(
            status.ingest(b"\x1b]7501;?\x07", at()).probe_reply,
            b"\x1b]7501;?\x07"
        );
        let repeated = status.ingest(&b"\x1b]7501;?\x07".repeat(50), at());
        assert_eq!(repeated.probe_reply, b"\x1b]7501;?\x07");
        assert!(!repeated.records_changed);
        assert!(status.ingest(b"plain output", at()).probe_reply.is_empty());
    }

    #[test]
    fn each_change_that_leaves_the_program_busy_is_counted() {
        let mut status = ProgramStatus::default();
        status.ingest(b"\x1b]7501;state=idle\x07", at());
        assert_eq!(status.busy_reports(), 0);
        // Work that starts and ends within one read was still reported.
        status.ingest(b"\x1b]7501;state=working\x07\x1b]7501;state=done\x07", at());
        assert_eq!(status.busy_reports(), 1);
        // A dialog is busy too; the same report again changes nothing.
        let blocked = b"\x1b]7501;state=blocked:kind=permission\x07";
        status.ingest(&[blocked.as_slice(), blocked].concat(), at());
        assert_eq!(status.busy_reports(), 2);
    }

    #[test]
    fn reports_prompts_and_resets_apply_in_stream_order() {
        let mut status = ProgramStatus::default();
        let ingest = status.ingest(
            b"\x1b]7501;state=working:app=claude-code\x07\x1b]133;A;redraw=0\x07\x1b]7501;state=blocked:kind=permission\x1b\\",
            at(),
        );
        assert!(ingest.records_changed);
        let root = status.root().unwrap();
        assert_eq!(root.state, ProgramStatusState::Blocked);
        assert_eq!(
            root.blocked_kind,
            Some(ProgramStatusBlockedKind::Permission)
        );

        assert!(status.ingest(b"\x1b]133;A\x07", at()).records_changed);
        assert_eq!(state(&status), None, "a new prompt ends a blocked record");

        status.ingest(b"\x1b]7501;state=done\x07\x1b]133;A\x07", at());
        assert_eq!(state(&status), Some(ProgramStatusState::Done));
        assert!(
            !status
                .ingest(b"\x1b]133;B\x07\x1b]133;D;0\x07", at())
                .records_changed
        );

        assert!(status.ingest(b"\x1bc", at()).records_changed);
        assert_eq!(state(&status), None, "RIS removes every record");
    }

    #[test]
    fn a_sequence_over_the_protocol_limit_is_discarded() {
        let mut status = ProgramStatus::default();
        let report = |terminator: &[u8], length: usize| {
            let mut sequence = b"\x1b]7501;state=idle:pad=".to_vec();
            sequence.resize(length - terminator.len(), b'x');
            sequence.extend_from_slice(terminator);
            sequence
        };
        for terminator in [b"\x07".as_slice(), b"\x1b\\"] {
            assert!(
                !status
                    .ingest(&report(terminator, MAX_SEQUENCE_BYTES + 1), at())
                    .records_changed
            );
            assert!(
                status
                    .ingest(&report(terminator, MAX_SEQUENCE_BYTES), at())
                    .records_changed
            );
            status.clear();
        }
    }

    #[test]
    fn clearing_reports_whether_anything_was_removed() {
        let mut status = ProgramStatus::default();
        assert!(!status.clear());
        status.ingest(b"\x1b]7501;state=error\x07", at());
        assert!(status.clear());
        assert_eq!(state(&status), None);
    }

    #[test]
    fn a_dialog_is_dated_from_its_first_blocked_report_until_it_ends() {
        let mut status = ProgramStatus::default();
        let opened = at();
        status.ingest(b"\x1b]7501;state=working\x07", opened);
        assert_eq!(status.blocked_since(), None);

        status.ingest(b"\x1b]7501;state=blocked\x07", opened);
        assert_eq!(status.blocked_since(), Some(opened));
        let later = opened + std::time::Duration::from_secs(5);
        status.ingest(b"\x1b]7501;state=blocked:msg=YWdhaW4=\x07", later);
        assert_eq!(
            status.blocked_since(),
            Some(opened),
            "another report of the same dialog keeps its time"
        );
        status.ingest(b"plain output", later);
        assert_eq!(status.blocked_since(), Some(opened));
        status.ingest(b"\x1b]7501;state=blocked:kind=permission\x07", later);
        assert_eq!(
            status.blocked_since(),
            Some(later),
            "a dialog of another kind is another dialog"
        );
        let answered = later + std::time::Duration::from_secs(1);
        status.restart_dialog(answered);
        assert_eq!(
            status.blocked_since(),
            Some(answered),
            "a submit or Escape dates the dialog still reported anew"
        );

        status.ingest(b"\x1b]7501;state=done\x07", later);
        assert_eq!(status.blocked_since(), None);
        status.ingest(b"\x1b]7501;state=blocked\x07", later);
        assert_eq!(status.blocked_since(), Some(later), "a new dialog");
        status.ingest(b"\x1b]133;A\x07", later);
        assert_eq!(status.blocked_since(), None, "a new prompt ends it");

        status.ingest(b"\x1b]7501;state=blocked\x07", later);
        status.clear();
        assert_eq!(status.blocked_since(), None);

        // Its name is dated on its own.
        status.ingest(b"\x1b]7501;state=blocked:msg=YQ==\x07", opened);
        status.ingest(b"\x1b]7501;state=blocked:msg=YQ==\x07", later);
        assert_eq!(status.dialog_named_since(), Some(opened));
        status.ingest(b"\x1b]7501;state=blocked:msg=Yg==\x07", later);
        assert_eq!(status.dialog_named_since(), Some(later));
        assert_eq!(status.blocked_since(), Some(opened));
        status.clear();

        // A dialog that closes and opens again within one read is new.
        status.ingest(b"\x1b]7501;state=blocked\x07", opened);
        status.ingest(
            b"\x1b]7501;state=done\x07\x1b]7501;state=blocked\x07",
            later,
        );
        assert_eq!(status.blocked_since(), Some(later));
    }

    /// A key that may answer or dismiss the dialog leaves it answered until
    /// the program reports a dialog anew: the same one reported again stays
    /// answered, another name, another kind or one after rest is new. Of two
    /// such keys the program read at most one before it showed the next
    /// dialog, which the other may reach.
    #[test]
    fn a_dialog_stays_answered_until_the_program_reports_a_new_one() {
        let mut status = ProgramStatus::default();
        assert!(!status.dialog_unanswered(), "no dialog");
        status.dialog_may_be_answered();
        status.ingest(b"\x1b]7501;state=blocked:msg=b25l\x07", at());
        assert!(status.dialog_unanswered(), "a key before it opened");

        status.restart_dialog(at());
        assert!(!status.dialog_unanswered(), "a submit or Escape");
        status.ingest(b"\x1b]7501;state=working:id=task\x07", at());
        assert!(!status.dialog_unanswered(), "the same dialog again");
        status.ingest(b"\x1b]7501;state=blocked:msg=YWdhaW4=\x07", at());
        assert!(status.dialog_unanswered(), "under another name");
        status.dialog_may_be_answered();
        assert!(!status.dialog_unanswered(), "a key under that name");
        status.dialog_may_be_answered();
        status.ingest(b"\x1b]7501;state=blocked:msg=dGhpcmQ=\x07", at());
        assert!(
            !status.dialog_unanswered(),
            "a second key may reach the next"
        );
        status.ingest(b"\x1b]7501;state=blocked:msg=Zm91cnRo\x07", at());
        assert!(status.dialog_unanswered(), "the one after that");
        status.ingest(b"\x1b]7501;state=blocked:kind=permission\x07", at());
        assert!(status.dialog_unanswered(), "a dialog of another kind");

        status.dialog_may_be_answered();
        assert!(!status.dialog_unanswered(), "Ctrl+C or the Host's answer");
        status.ingest(b"\x1b]7501;state=working\x07", at());
        assert!(!status.dialog_unanswered(), "no dialog");
        status.ingest(b"\x1b]7501;state=blocked:kind=permission\x07", at());
        assert!(status.dialog_unanswered(), "a new dialog after work");
    }

    /// A dialog closes when the program reports anything but `blocked` for
    /// it, or nothing, and that close is noted even when another dialog
    /// opens later in the same read. A dialog of another kind, or a report
    /// with no dialog open, closes nothing.
    #[test]
    fn a_closed_dialog_is_noted_per_change() {
        const BLOCKED: &[u8] = b"\x1b]7501;state=blocked:kind=permission\x07";
        let closed = |reads: &[&[u8]]| {
            let mut status = ProgramStatus::default();
            reads
                .iter()
                .map(|read| status.ingest(read, at()).dialog_closed)
                .collect::<Vec<_>>()
        };
        let idle = b"\x1b]7501;state=idle\x07".as_slice();
        for next in [
            idle,
            b"\x1b]7501;state=done\x07",
            b"\x1b]7501;state=error\x07",
            b"\x1b]7501;state=working\x07",
            b"\x1b]7501;state=clear\x07",
            b"\x1b]133;A\x07",
        ] {
            assert_eq!(closed(&[BLOCKED, next]), [false, true], "{next:?}");
        }
        assert_eq!(
            closed(&[&[BLOCKED, idle].concat()]),
            [true],
            "a dialog drawn and closed within one read"
        );
        assert_eq!(
            closed(&[BLOCKED, &[idle, BLOCKED].concat()]),
            [false, true],
            "the next dialog opening in the same read does not undo the close"
        );
        assert_eq!(
            closed(&[BLOCKED, b"\x1b]7501;state=blocked:kind=question\x07"]),
            [false, false],
            "another dialog replaced it"
        );
        assert_eq!(
            closed(&[idle, b"\x1b]7501;state=working\x07", idle]),
            [false, false, false],
            "no dialog was open"
        );
    }

    /// A starting agent keeps what it reported before the Host saw it start
    /// (#901), and with it the time its dialog opened. A dialog an earlier
    /// command reported goes with that command's records.
    #[test]
    fn a_starting_agent_keeps_its_dialogs_time_and_drops_an_earlier_commands() {
        const PROBE: &[u8] = b"\x1b]7501;?\x1b\\";
        const BLOCKED: &[u8] = b"\x1b]7501;state=blocked\x07";
        let opened = at();
        let started = opened + std::time::Duration::from_secs(1);

        let mut direct = ProgramStatus::default();
        direct.direct_launch();
        direct.ingest(PROBE, opened);
        direct.ingest(BLOCKED, opened);
        direct.agent_started(started, None);
        assert_eq!(
            direct.blocked_since(),
            Some(opened),
            "the agent's own dialog keeps its time"
        );

        // `tool; claude`: the tool probed and reported before the agent's
        // own probe.
        let mut chained = ProgramStatus::default();
        chained.seen_without_agent(started + std::time::Duration::from_secs(2));
        chained.ingest(PROBE, opened);
        chained.ingest(BLOCKED, opened);
        chained.ingest(PROBE, opened);
        assert!(chained.agent_started(started, None));
        assert_eq!(
            chained.blocked_since(),
            None,
            "the tool's dialog went with its records"
        );
        let reported = started + std::time::Duration::from_secs(5);
        chained.ingest(BLOCKED, reported);
        assert_eq!(
            chained.blocked_since(),
            Some(reported),
            "the agent's dialog is dated from its own report"
        );
    }
}
