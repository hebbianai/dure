//! The writer of a fresh agent's brief its sender left with the Host
//! (`hold_until_admitted`).
//!
//! When a brief's start is still converging at the end of its sender's wait
//! (the provider has not reported itself ready, a dialog the program reports
//! open or a startup gate holds the keys), the Host holds it
//! (`TerminalReplay::hold_fresh_prompt`) and answers the sender that it is
//! held. This writer then types it once the Host admits it, through the same
//! admission and serialized PTY input as the sender's own write
//! (`apply_pty_input`), so it is written at most once, never into a dialog
//! and never after the person's own prompt. It waits through every refusal
//! that passes and lets the brief go only when its attempt is over
//! (`TerminalReplay::fresh_prompt_attempt_over`) or the Host exits.

use std::sync::Arc;
use std::time::Duration;

use hmux_host::local_protocol::OperationReceiptReason;
use hmux_host::terminal_replay::AgentPromptAdmission;

use crate::agent_prompt_admission::AgentPromptWaitOutcome;
use crate::controller_input_effect::ControllerInputEffect;
use crate::input_transaction::InputTransactionOutcome;
use crate::pty_input::{InputAdmission, PtyInput, apply_pty_input, host_exiting};

use super::{ServerState, lock};

/// How long one pass of the held brief's wait lasts. Every admission change
/// wakes it sooner, and it reads the Host again at least every
/// `RECHECK_AFTER`; this only bounds the deadline arithmetic of a wait that
/// may last as long as the session.
const HELD_PROMPT_PASS: Duration = Duration::from_secs(10 * 60);

/// Starts the writer of a brief the Host just started to hold. When the
/// writer cannot start, the hold is let go at once and the error returned,
/// so the sender is told the brief was not written.
pub(crate) fn start_writer(
    state: &Arc<ServerState>,
    intent: terminal_state_protocol::InputIntent,
    input_effect: ControllerInputEffect,
    admission: &InputAdmission,
) -> std::io::Result<()> {
    let writer_state = Arc::clone(state);
    let admission = admission.for_held_write(HELD_PROMPT_PASS);
    let spawned = std::thread::Builder::new()
        .name("hmux-held-fresh-prompt".into())
        .spawn(move || {
            write_once_admitted(&writer_state, &intent, input_effect, &admission);
            release(&writer_state);
        });
    if spawned.is_err() {
        release(state);
    }
    spawned.map(drop)
}

/// Lets the brief go, and wakes the writes that waited for it to go first
/// (`TerminalReplay::input_reserved_for_person`).
fn release(state: &ServerState) {
    if let Ok(mut host) = lock(&state.host) {
        host.release_fresh_prompt();
    }
    state.agent_prompt_admission.notify();
}

/// Waits until the Host admits the held brief, then writes it. A write that
/// another input overtook between the two waits again; anything else ends
/// the hold: the brief written, its attempt over, the Host exiting, or a
/// write that failed.
fn write_once_admitted(
    state: &ServerState,
    intent: &terminal_state_protocol::InputIntent,
    input_effect: ControllerInputEffect,
    admission: &InputAdmission,
) {
    loop {
        match wait_until_admitted(state, admission) {
            Some(AgentPromptWaitOutcome::Ready) => {}
            Some(AgentPromptWaitOutcome::TimedOut) => continue,
            Some(AgentPromptWaitOutcome::Refused) | None => return,
        }
        let Ok(application) = apply_pty_input(
            state,
            PtyInput::Structured(intent),
            input_effect,
            admission.clone(),
            None,
            None,
            None,
        ) else {
            return;
        };
        if application.outcome
            != InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
        {
            return;
        }
    }
}

/// One pass of the wait. A refusal that passes, such as the person's answer
/// a program has not acknowledged yet, waits for the next change like a
/// start still converging; only the end of the brief's attempt refuses.
fn wait_until_admitted(
    state: &ServerState,
    admission: &InputAdmission,
) -> Option<AgentPromptWaitOutcome> {
    state
        .agent_prompt_admission
        .wait(HELD_PROMPT_PASS, None, || {
            if host_exiting(state) {
                return Ok(AgentPromptAdmission::Refused);
            }
            let host = lock(&state.host)?;
            if admission.fresh_prompt_attempt_over(&host, &state.fence) {
                return Ok(AgentPromptAdmission::Refused);
            }
            Ok(match admission.host_readiness(&host, &state.fence) {
                Ok(AgentPromptAdmission::Eligible) => AgentPromptAdmission::Eligible,
                Ok(_) => AgentPromptAdmission::Pending,
                Err(_) => AgentPromptAdmission::Refused,
            })
        })
        .ok()
}
