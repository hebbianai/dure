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
//! it, when the keys came while it was open. Keys from before it opened say
//! nothing of it.
use crate::local_protocol::ProgramStatusState;
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Interrupt {
    /// No key input since the program was last at rest, or it finished,
    /// failed or cleared what it was doing.
    #[default]
    None,
    /// Key input reached the terminal since the program is busy.
    KeysReached,
    /// The program is `idle` since then: the keys interrupted it.
    Interrupted { at: Instant },
}

impl Interrupt {
    pub(super) fn key_reached(&mut self, state: Option<ProgramStatusState>) {
        if state.is_some_and(busy) {
            *self = Self::KeysReached;
        }
    }

    /// Follows one change of the program's record to `state`.
    /// `untouched_dialog_closed` when it closed a dialog no key input reached
    /// while it was open.
    pub(super) fn follow(
        &mut self,
        state: Option<ProgramStatusState>,
        untouched_dialog_closed: bool,
        now: Instant,
    ) {
        let idle = state == Some(ProgramStatusState::Idle);
        *self = match *self {
            Self::KeysReached if state.is_some_and(busy) => Self::KeysReached,
            Self::KeysReached if idle && !untouched_dialog_closed => Self::Interrupted { at: now },
            Self::Interrupted { at } if idle => Self::Interrupted { at },
            _ => Self::None,
        };
    }

    /// Since when the program is `idle` because keys interrupted it.
    pub(super) fn since(self) -> Option<Instant> {
        match self {
            Self::Interrupted { at } => Some(at),
            Self::None | Self::KeysReached => None,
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
    use std::time::Duration;

    const WORKING: &[u8] = b"\x1b]7501;state=working\x07";
    const BLOCKED: &[u8] = b"\x1b]7501;state=blocked\x07";
    const IDLE: &[u8] = b"\x1b]7501;state=idle\x07";
    const DONE: &[u8] = b"\x1b]7501;state=done\x07";

    /// Whether the program is interrupted after `after_it`, when a key
    /// reached the terminal after `before_the_key`.
    fn interrupted(before_the_key: &[&[u8]], after_it: &[&[u8]]) -> bool {
        let mut status = ProgramStatus::default();
        for read in before_the_key {
            status.ingest(read, Instant::now());
        }
        assert_eq!(status.interrupted_since(), None);
        status.key_reached_terminal();
        for read in after_it {
            status.ingest(read, Instant::now());
        }
        status.interrupted_since().is_some()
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
            !interrupted(&[WORKING], &[BLOCKED, IDLE]),
            "a dialog that opened after the key"
        );
        assert!(
            !interrupted(&[BLOCKED], &[WORKING, BLOCKED, IDLE]),
            "the next dialog"
        );
        assert!(
            !interrupted(
                &[BLOCKED],
                &[b"\x1b]7501;state=blocked:kind=permission\x07", IDLE]
            ),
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

    #[test]
    fn an_interrupt_lasts_while_the_program_stays_idle() {
        let mut status = ProgramStatus::default();
        let at = Instant::now();
        status.ingest(WORKING, at);
        status.key_reached_terminal();
        status.ingest(IDLE, at);
        let later = at + Duration::from_secs(1);
        status.key_reached_terminal();
        status.ingest(b"\x1b]7501;state=idle:msg=YWdhaW4=\x07", later);
        assert_eq!(status.interrupted_since(), Some(at));
        status.ingest(WORKING, later);
        assert_eq!(status.interrupted_since(), None);
    }

    /// What an earlier command or agent was doing says nothing of the next.
    #[test]
    fn an_agents_start_and_exit_end_an_interrupt() {
        let interrupted_status = || {
            let mut status = ProgramStatus::default();
            status.ingest(WORKING, Instant::now());
            status.key_reached_terminal();
            status.ingest(IDLE, Instant::now());
            assert!(status.interrupted_since().is_some());
            status
        };
        let mut status = interrupted_status();
        status.agent_started(Instant::now());
        assert_eq!(status.interrupted_since(), None);
        let mut status = interrupted_status();
        status.clear();
        assert_eq!(status.interrupted_since(), None);
    }
}
