//! Whether key input interrupted the program.
//!
//! A program that finishes or fails its work says so (`done`, `error`). One
//! that goes from `working` to `idle` has neither to report: its work
//! stopped. When key input reached the terminal since the program was last
//! at rest, those keys interrupted it, such as an Escape. The program may
//! read a key later than the Host wrote it, so keys that came while a dialog
//! was still open count for the work that followed it.
//!
//! A dialog that closes straight for `idle` was dismissed, and its work with
//! it, when the keys reached that dialog: while it was open, or just before
//! the Host read that it was (`DIALOG_REPORT_DELAY`). Earlier keys say
//! nothing of it.
use crate::local_protocol::ProgramStatusState;
use std::time::{Duration, Instant};

/// How long before the Host reads a dialog open the program may already take
/// keys in it.
const DIALOG_REPORT_DELAY: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Interrupt {
    /// No key input since the program was last at rest, or it finished,
    /// failed or cleared what it was doing.
    #[default]
    None,
    /// Key input reached the terminal since the program is busy, the latest
    /// at `last`.
    KeysReached { last: Instant },
    /// The program is `idle` since then: the keys interrupted it.
    Interrupted { at: Instant },
}

impl Interrupt {
    pub(super) fn key_reached(&mut self, state: Option<ProgramStatusState>, now: Instant) {
        if state.is_some_and(busy) {
            *self = Self::KeysReached { last: now };
        }
    }

    /// Follows one change of the program's record to `state`.
    /// `closed_dialog` says since when the dialog it closed was open.
    pub(super) fn follow(
        &mut self,
        state: Option<ProgramStatusState>,
        closed_dialog: Option<Instant>,
        now: Instant,
    ) {
        let idle = state == Some(ProgramStatusState::Idle);
        *self = match *self {
            keys @ Self::KeysReached { .. } if state.is_some_and(busy) => keys,
            Self::KeysReached { last }
                if idle && closed_dialog.is_none_or(|open| open <= last + DIALOG_REPORT_DELAY) =>
            {
                Self::Interrupted { at: now }
            }
            Self::Interrupted { at } if idle => Self::Interrupted { at },
            _ => Self::None,
        };
    }

    /// Since when the program is `idle` because keys interrupted it.
    pub(super) fn since(self) -> Option<Instant> {
        match self {
            Self::Interrupted { at } => Some(at),
            Self::None | Self::KeysReached { .. } => None,
        }
    }
}

/// Working, or waiting on the person.
fn busy(state: ProgramStatusState) -> bool {
    matches!(
        state,
        ProgramStatusState::Working | ProgramStatusState::Blocked
    )
}

#[cfg(test)]
mod tests {
    use super::super::ProgramStatus;
    use super::*;

    const WORKING: &[u8] = b"\x1b]7501;state=working\x07";
    const BLOCKED: &[u8] = b"\x1b]7501;state=blocked\x07";
    const PERMISSION: &[u8] = b"\x1b]7501;state=blocked:kind=permission\x07";
    const IDLE: &[u8] = b"\x1b]7501;state=idle\x07";
    const DONE: &[u8] = b"\x1b]7501;state=done\x07";

    /// Whether the program is interrupted after it reported `before_the_key`
    /// and, starting `delay` after the key, `after_it`.
    fn interrupted_after(before_the_key: &[&[u8]], delay: Duration, after_it: &[&[u8]]) -> bool {
        let mut status = ProgramStatus::default();
        let key = Instant::now();
        for read in before_the_key {
            status.ingest(read, key);
        }
        assert_eq!(status.interrupted_since(), None);
        status.key_reached_terminal(key);
        for read in after_it {
            status.ingest(read, key + delay);
        }
        status.interrupted_since().is_some()
    }

    /// Long enough after the key that a dialog reported then is a later one.
    fn interrupted(before_the_key: &[&[u8]], after_it: &[&[u8]]) -> bool {
        interrupted_after(before_the_key, DIALOG_REPORT_DELAY * 2, after_it)
    }

    #[test]
    fn keys_interrupt_a_busy_program_that_goes_idle() {
        assert!(interrupted(&[WORKING], &[IDLE]));
        assert!(
            interrupted(&[BLOCKED], &[WORKING, IDLE]),
            "the program read the key once its dialog had closed"
        );
        assert!(interrupted(&[WORKING], &[BLOCKED, WORKING, IDLE]));
        assert!(
            interrupted(&[WORKING, BLOCKED], &[IDLE]),
            "a dismissed dialog"
        );

        assert!(!interrupted(&[WORKING], &[]), "still working");
        assert!(
            !interrupted(&[BLOCKED], &[WORKING, BLOCKED, IDLE]),
            "the next dialog"
        );
        assert!(
            !interrupted(&[BLOCKED], &[PERMISSION, IDLE]),
            "a dialog of another kind that replaced it"
        );
        assert!(!interrupted(&[WORKING], &[DONE]), "finished work");
        assert!(!interrupted(&[WORKING], &[DONE, IDLE]));
        assert!(!interrupted(&[WORKING], &[DONE, WORKING, IDLE]));
        for rest in [IDLE, DONE, b"\x1b]7501;state=clear\x07".as_slice()] {
            assert!(
                !interrupted(&[WORKING, rest], &[WORKING, IDLE]),
                "a key before the work: {rest:?}"
            );
        }
    }

    /// The program draws its dialog, takes the key in it and goes idle, all
    /// before the Host read the dialog open.
    #[test]
    fn a_key_just_before_the_host_reads_a_dialog_dismisses_it() {
        let dismissed = |delay| interrupted_after(&[WORKING], delay, &[BLOCKED, IDLE]);
        assert!(dismissed(Duration::from_millis(100)));
        assert!(dismissed(DIALOG_REPORT_DELAY));
        assert!(!dismissed(DIALOG_REPORT_DELAY + Duration::from_millis(1)));
    }

    #[test]
    fn an_interrupt_lasts_while_the_program_stays_idle() {
        let mut status = ProgramStatus::default();
        let at = Instant::now();
        status.ingest(WORKING, at);
        status.key_reached_terminal(at);
        status.ingest(IDLE, at);
        let later = at + Duration::from_secs(1);
        status.key_reached_terminal(later);
        status.ingest(b"\x1b]7501;state=idle:msg=YWdhaW4=\x07", later);
        assert_eq!(status.interrupted_since(), Some(at));
        status.ingest(WORKING, later);
        assert_eq!(status.interrupted_since(), None);
    }

    /// What an earlier command or agent was doing says nothing of the next.
    #[test]
    fn an_agents_start_and_exit_end_an_interrupt() {
        let at = Instant::now();
        let interrupted_status = || {
            let mut status = ProgramStatus::default();
            status.ingest(WORKING, at);
            status.key_reached_terminal(at);
            status.ingest(IDLE, at);
            assert!(status.interrupted_since().is_some());
            status
        };
        let mut status = interrupted_status();
        status.agent_started(at);
        assert_eq!(status.interrupted_since(), None);
        let mut status = interrupted_status();
        status.clear();
        assert_eq!(status.interrupted_since(), None);
    }
}
