//! OSC 7501, the Program Status Protocol 0.3, on the terminal side.
//!
//! A program asks whether its terminal speaks the protocol (`OSC 7501;?`) and,
//! once answered, reports its own state. The Host answers and keeps the
//! records the program wrote. They are presentation from the program about
//! itself, as trustworthy as the screen it draws: they never change what the
//! provider reported (its lifecycle, activity, attention or completed turns),
//! and they are published only beside a running agent. The Host reads them
//! in four places:
//! - while the program reports `blocked`, nothing admitted for a sender
//!   answers its dialog: a prompt to a running conversation refuses, and a
//!   fresh brief and draft-guarded input wait
//!   (`TerminalReplay::program_reports_blocked`);
//! - during a turn it admits a prompt only while the program says `working`;
//! - the person's bare Enter while the program reports `blocked` answers that
//!   dialog, and the program reporting itself at rest afterwards ends that
//!   Enter's wait (`TerminalReplay::program_status_changed`);
//! - a dialog the program reports open that nothing else reports is
//!   published as a wait on the person, over the provider's state rather
//!   than folded into it (see `terminal_dialog`).
//!
//! When the Host sees an agent start, it keeps only the records that agent
//! can call its own (see `attribution`).
mod attribution;
mod records;
mod report;

use super::agent_runtime::InputAcknowledgement;
use super::osc_scanner::{OscFilter, OscScanEvent, OscScanner, OscTerminator};
use super::{TerminalReplay, TerminalReplayError};
use crate::local_protocol::{
    AgentRuntimeLifecycle, AgentRuntimeStateProjection, ProgramStatusBlockedKind,
    ProgramStatusProjection, ProgramStatusState,
};
use records::ProgramStatusRecords;
use report::ProgramStatusCommand;
use std::time::Instant;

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

pub(super) struct ProgramStatus {
    scanner: OscScanner,
    records: ProgramStatusRecords,
    /// The dialog the root record reports open, while it does.
    open_dialog: Option<OpenDialog>,
}

/// One dialog the program reports open: of which kind, and since when.
#[derive(Clone, Copy, Debug)]
struct OpenDialog {
    kind: Option<ProgramStatusBlockedKind>,
    since: Instant,
}

impl Default for ProgramStatus {
    fn default() -> Self {
        Self {
            scanner: OscScanner::new(FILTERS),
            records: ProgramStatusRecords::default(),
            open_dialog: None,
        }
    }
}

#[derive(Debug, Default, Eq, PartialEq)]
pub(super) struct ProgramStatusIngest {
    /// The support reply owed to the program, if it asked in this read.
    pub probe_reply: Vec<u8>,
    pub records_changed: bool,
}

impl ProgramStatus {
    /// Applies one serialized PTY read in stream order, received at `now`.
    pub(super) fn ingest(&mut self, bytes: &[u8], now: Instant) -> ProgramStatusIngest {
        let Self {
            scanner, records, ..
        } = self;
        let mut ingest = ProgramStatusIngest::default();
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
                    Some(ProgramStatusCommand::Query) if ingest.probe_reply.is_empty() => {
                        ingest.probe_reply = probe_reply(terminator);
                        records.mark_probe_answered();
                    }
                    Some(ProgramStatusCommand::Query) | None => {}
                    Some(ProgramStatusCommand::Report { id, record }) => {
                        ingest.records_changed |= records.report(id, record);
                    }
                    Some(ProgramStatusCommand::Clear { id }) => {
                        ingest.records_changed |= records.clear(&id);
                    }
                }
            }
            OscScanEvent::Osc {
                filter: PROMPT_MARK,
                payload,
                ..
            } => {
                if is_prompt_start(&payload[PROMPT_MARK_PREFIX.len()..]) {
                    ingest.records_changed |= records.end_activity();
                }
            }
            OscScanEvent::Osc { .. } => {}
            OscScanEvent::FullReset => ingest.records_changed |= records.clear_all(),
        });
        if ingest.records_changed {
            self.follow_blocked(now);
        }
        ingest
    }

    pub(super) fn root(&self) -> Option<ProgramStatusProjection> {
        self.records.root()
    }

    fn state(&self) -> Option<ProgramStatusState> {
        self.records.root_state()
    }

    /// The terminal's provider is the agent itself, its first and only
    /// program.
    pub(super) fn direct_launch(&mut self) {
        self.records.mark_direct_launch();
    }

    /// Process inspection found no agent in the terminal. The finding stays
    /// current until `current_until`.
    pub(super) fn seen_without_agent(&mut self, current_until: Instant) {
        self.records.mark_seen_without_agent(current_until);
    }

    /// An agent started, possibly after it reported (#901). Removes what an
    /// earlier command may have reported and returns whether any record was
    /// removed.
    pub(super) fn agent_started(&mut self, now: Instant) -> bool {
        self.records.keep_for_starting_agent(now)
    }

    /// Since when the program has reported its current dialog open
    /// (`blocked`), while it still does. A blocked report of the same kind
    /// keeps the time; one of another kind is another dialog, such as the
    /// permission prompt a program draws once the person answered the last.
    pub(super) fn blocked_since(&self) -> Option<Instant> {
        self.open_dialog.map(|dialog| dialog.since)
    }

    /// The person's keys reached the program while it reported a dialog
    /// open. They may have answered it and the program may already show the
    /// next one under the same report, so the dialog still reported is dated
    /// from now.
    pub(super) fn restart_dialog(&mut self, now: Instant) {
        if let Some(dialog) = &mut self.open_dialog {
            dialog.since = now;
        }
    }

    /// The agent exited and took its status along. Returns whether any
    /// record was removed.
    pub(super) fn clear(&mut self) -> bool {
        self.open_dialog = None;
        self.records.clear_all()
    }

    fn follow_blocked(&mut self, now: Instant) {
        let kind = self
            .records
            .root()
            .filter(|root| root.state == ProgramStatusState::Blocked)
            .map(|root| root.blocked_kind);
        self.open_dialog = kind.map(|kind| match self.open_dialog {
            Some(open) if open.kind == kind => open,
            _ => OpenDialog { kind, since: now },
        });
    }
}

impl TerminalReplay {
    /// What the program last reported about itself, if anything.
    pub(super) fn program_state(&self) -> Option<ProgramStatusState> {
        self.program_status.state()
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
    /// One the program goes on working from may have started a turn, and a
    /// cleared or unchanged record says nothing, so neither settles it.
    /// Nothing the provider reported changes, so semantic idle age stays put.
    pub(super) fn program_status_changed(
        &mut self,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, TerminalReplayError> {
        let projection = self.republish_presentation(now)?;
        if matches!(
            self.program_state(),
            Some(ProgramStatusState::Idle | ProgramStatusState::Done | ProgramStatusState::Error)
        ) {
            self.acknowledge_controller_submit(InputAcknowledgement::ProgramAtRest);
        }
        Ok(projection)
    }

    /// Whether the program reports itself blocked on its person (OSC 7501
    /// `state=blocked`): a dialog of its own takes the terminal's keys, so
    /// text and Enter written now would answer it, whatever it has selected.
    /// Writes the Host admits for a sender do not go out while it holds: a
    /// prompt to a running conversation refuses, and a fresh agent's brief
    /// and a draft-guarded write wait. Ordinary input is not admitted, so it
    /// still answers the dialog: what the person types, and also `dure
    /// enter` and `hmux send-keys` (#910). It reads the record whether or not
    /// an agent is observed, since holding writes back is its only use here.
    #[must_use]
    pub fn program_reports_blocked(&self) -> bool {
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
            "the person's keys date the dialog still reported anew"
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
    }
}
