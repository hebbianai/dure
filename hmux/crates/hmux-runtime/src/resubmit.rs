//! The writer of the Host's own Enter for a sender: for a fresh brief whose
//! Enter the program never read, or a message its Enter left on the line
//! (`hmux_host::terminal_replay` `brief_submit` and `left_message`).
//!
//! The Host's periodic tick claims that Enter once it is due
//! (`SessionHost::claim_resubmit`). This writer then types one Enter, never
//! the text, through the same serialized PTY input as every other write
//! (`HostWriterRuntime::write_for_sender`), in both runtimes. It is admitted only while the text still waits on that
//! Enter alone (`InputAdmission::Resubmit`), so a key, a report or a dialog
//! that came after the claim keeps it out. It runs on a thread of its own,
//! since a write may wait for the PTY to drain.
//!
//! The Windows Host cannot apply the program's readable output before it
//! writes (`InputAdmission::settles_before_write`), so a dialog drawn in that
//! moment could get the Enter. Claude Code drops a key that arrives so soon
//! after it drew a dialog (`APPROVAL_ANSWER_DELAY`).

use std::io::Write as _;
use std::sync::Arc;

use terminal_state_protocol::{InputIntent, KeyInputIntent, input_intent};

use crate::controller_input_effect::ControllerInputEffect;
use crate::held_fresh_prompt::HostWriterRuntime;
use crate::input_transaction::{InputAdmission, InputTransactionOutcome};

/// Starts the writer of the Enter the Host just claimed.
pub(crate) fn start_writer<R: HostWriterRuntime>(runtime: &Arc<R>) {
    let runtime = Arc::clone(runtime);
    if let Err(error) = std::thread::Builder::new()
        .name("hmux-resubmit".into())
        .spawn(move || write_enter(runtime.as_ref()))
    {
        report(format_args!(
            "the Host's Enter for a sender was not written: {error}"
        ));
    }
}

/// Unlike `eprintln!`, never panics: on Windows nobody may read the Host's
/// error pipe once it runs.
fn report(what: std::fmt::Arguments<'_>) {
    let _ = writeln!(std::io::stderr(), "hmux-runtime: {what}");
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

fn write_enter(runtime: &impl HostWriterRuntime) {
    let enter = enter();
    let Some(effect) = enter
        .intent
        .as_ref()
        .and_then(ControllerInputEffect::from_non_resize_structured)
    else {
        return;
    };
    match runtime.write_for_sender(&enter, effect, &InputAdmission::Resubmit) {
        Some(InputTransactionOutcome::Written) => {
            report(format_args!(
                "wrote an Enter again that the program never read"
            ));
        }
        outcome => report(format_args!(
            "an Enter the program never read was not written again: {outcome:?}"
        )),
    }
}
