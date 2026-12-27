//! The writer of the Host's own Enter for a sender: for a fresh brief whose
//! Enter the program never read, or a message its Enter left on the line
//! (`hmux_host::terminal_replay` `brief_submit` and `left_message`).
//!
//! The Host's periodic tick claims that Enter once it is due
//! (`SessionHost::claim_resubmit`). This writer then types one Enter, never
//! the text, through the same serialized PTY input as every other write
//! (`apply_pty_input`). It is admitted only while the text still waits on that
//! Enter alone (`InputAdmission::Resubmit`), so a key, a report or a dialog
//! that came after the claim keeps it out. It runs on a thread of its own,
//! since a write may wait for the PTY to drain.

use std::sync::Arc;

use terminal_state_protocol::{InputIntent, KeyInputIntent, input_intent};

use crate::controller_input_effect::ControllerInputEffect;
use crate::input_transaction::InputTransactionOutcome;
use crate::pty_input::{InputAdmission, PtyInput, apply_pty_input};

use super::ServerState;

/// Starts the writer of the Enter the Host just claimed.
pub(crate) fn start_writer(state: &Arc<ServerState>) {
    let writer_state = Arc::clone(state);
    if let Err(error) = std::thread::Builder::new()
        .name("hmux-brief-resubmit".into())
        .spawn(move || write_enter(&writer_state))
    {
        eprintln!("hmux-runtime: the Host's Enter for a sender was not written: {error}");
    }
}

/// The Enter this writer types: one key, encoded for the terminal's modes
/// as the sender's own Enter was.
pub(crate) fn enter() -> InputIntent {
    InputIntent {
        intent: Some(input_intent::Intent::Key(KeyInputIntent {
            key: "Enter".into(),
            code: "Enter".into(),
            modifiers: 0,
            repeat: false,
        })),
    }
}

fn write_enter(state: &ServerState) {
    let enter = enter();
    let Some(effect) = enter
        .intent
        .as_ref()
        .and_then(ControllerInputEffect::from_non_resize_structured)
    else {
        return;
    };
    match apply_pty_input(
        state,
        PtyInput::Structured(&enter),
        effect,
        InputAdmission::Resubmit,
        None,
        None,
        None,
    ) {
        Ok(application) if application.outcome == InputTransactionOutcome::Written => {
            eprintln!("hmux-runtime: wrote an Enter again that the program never read");
        }
        Ok(application) => eprintln!(
            "hmux-runtime: an Enter the program never read was not written again: {:?}",
            application.outcome
        ),
        Err(error) => eprintln!(
            "hmux-runtime: an Enter the program never read was not written again: {error}"
        ),
    }
}
