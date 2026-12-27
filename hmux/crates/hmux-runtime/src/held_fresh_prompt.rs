//! The hold of a fresh agent's brief its sender left with the Host
//! (`hold_until_admitted`), and its writer, for both runtimes.
//!
//! When a brief's start is still converging at the end of its sender's wait
//! (the provider has not reported itself ready, a dialog the program reports
//! open or a startup gate holds the keys), the Host holds it
//! (`TerminalReplay::hold_fresh_prompt`) and answers the sender that it is
//! held. This writer then types it once the Host admits it, through the same
//! admission and serialized PTY input as the sender's own write
//! (`HeldPromptRuntime::write_held_prompt`), so it is written at most once,
//! never into a dialog and never after the person's own prompt. It waits
//! through every refusal that passes and lets the brief go only when its
//! attempt is over (`TerminalReplay::fresh_prompt_attempt_over`) or the Host
//! exits.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use hmux_host::local_protocol::{OperationReceiptReason, SessionFence};
use hmux_host::session_host::SessionHost;
use hmux_host::terminal_replay::{AgentPromptAdmission, FreshPromptHold};
use terminal_state_protocol::InputIntent;

use crate::agent_prompt_admission::{AgentPromptAdmissionSignal, AgentPromptWaitOutcome};
use crate::controller_input_effect::ControllerInputEffect;
use crate::input_transaction::{InputAdmission, InputTransactionOutcome};

/// How long one pass of the held brief's wait lasts. Every admission change
/// wakes it sooner, and it reads the Host again at least every
/// `RECHECK_AFTER`; this only bounds the deadline arithmetic of a wait that
/// may last as long as the session.
const HELD_PROMPT_PASS: Duration = Duration::from_secs(10 * 60);

/// What the writer of a held brief needs of the runtime it runs in.
pub(crate) trait HeldPromptRuntime: Send + Sync + 'static {
    fn admission_signal(&self) -> &AgentPromptAdmissionSignal;
    fn host(&self) -> &Mutex<SessionHost>;
    fn fence(&self) -> &SessionFence;
    /// Whether the Host exits, so nothing is written any more.
    fn exiting(&self) -> bool;
    /// Writes the brief as the runtime writes any input, deciding on
    /// `admission` again before the first byte. `None` when the runtime could
    /// not try.
    fn write_held_prompt(
        &self,
        intent: &InputIntent,
        input_effect: ControllerInputEffect,
        admission: &InputAdmission,
    ) -> Option<InputTransactionOutcome>;
}

/// Claims the hold for a fresh prompt whose sender asked for it, when its
/// wait ran out with its start still converging. `None` refuses the write as
/// any other wait that did not end ready: no hold was asked for, the start
/// ended, or another prompt is held.
pub(crate) fn claim(
    host: &mut SessionHost,
    fence: &SessionFence,
    admission: &InputAdmission,
    waited: AgentPromptWaitOutcome,
    host_exiting: bool,
) -> Option<FreshPromptHold> {
    let key = admission.held_prompt_key()?;
    let converging = waited == AgentPromptWaitOutcome::TimedOut
        && !host_exiting
        && matches!(
            admission.host_readiness(host, fence),
            Ok(AgentPromptAdmission::Pending)
        );
    if !converging {
        return None;
    }
    match host.hold_fresh_prompt(fence, key) {
        Ok(FreshPromptHold::Taken) | Err(_) => None,
        Ok(hold) => Some(hold),
    }
}

/// Starts the writer of a brief the Host just started to hold, and returns
/// why the sender's own write was not written: the brief is held. When the
/// writer cannot start, the hold is let go at once, and the sender is told
/// the brief was not written. The caller holds no Host lock.
pub(crate) fn start_writer<R: HeldPromptRuntime>(
    runtime: &Arc<R>,
    intent: InputIntent,
    input_effect: ControllerInputEffect,
    admission: &InputAdmission,
) -> OperationReceiptReason {
    start_writer_on(runtime, intent, input_effect, admission, |write| {
        std::thread::Builder::new()
            .name("hmux-held-fresh-prompt".into())
            .spawn(write)
            .map(drop)
    })
}

/// `start_writer` on the thread `spawn` starts.
fn start_writer_on<R: HeldPromptRuntime>(
    runtime: &Arc<R>,
    intent: InputIntent,
    input_effect: ControllerInputEffect,
    admission: &InputAdmission,
    spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()>,
) -> OperationReceiptReason {
    let writer_runtime = Arc::clone(runtime);
    let admission = admission.for_held_write(HELD_PROMPT_PASS);
    let spawned = spawn(Box::new(move || {
        write_once_admitted(writer_runtime.as_ref(), &intent, input_effect, &admission);
        release(writer_runtime.as_ref());
    }));
    if spawned.is_err() {
        release(runtime.as_ref());
        return OperationReceiptReason::AgentRuntimeChanged;
    }
    OperationReceiptReason::FreshPromptHeld
}

/// Lets the brief go, and wakes the writes that waited for it to go first
/// (`TerminalReplay::input_reserved_for_person`).
fn release(runtime: &impl HeldPromptRuntime) {
    if let Ok(mut host) = runtime.host().lock() {
        host.release_fresh_prompt();
    }
    runtime.admission_signal().notify();
}

/// Waits until the Host admits the held brief, then writes it. A write that
/// another input overtook between the two waits again; anything else ends
/// the hold: the brief written, its attempt over, the Host exiting, or a
/// write that failed.
fn write_once_admitted(
    runtime: &impl HeldPromptRuntime,
    intent: &InputIntent,
    input_effect: ControllerInputEffect,
    admission: &InputAdmission,
) {
    loop {
        match wait_until_admitted(runtime, admission) {
            Some(AgentPromptWaitOutcome::Ready) => {}
            Some(AgentPromptWaitOutcome::TimedOut) => continue,
            Some(AgentPromptWaitOutcome::Refused) | None => return,
        }
        if runtime.write_held_prompt(intent, input_effect, admission)
            != Some(InputTransactionOutcome::NotWritten(
                OperationReceiptReason::AgentRuntimeChanged,
            ))
        {
            return;
        }
    }
}

/// One pass of the wait. A refusal that passes, such as the person's answer
/// a program has not acknowledged yet, waits for the next change like a
/// start still converging; only the end of the brief's attempt refuses.
fn wait_until_admitted(
    runtime: &impl HeldPromptRuntime,
    admission: &InputAdmission,
) -> Option<AgentPromptWaitOutcome> {
    runtime
        .admission_signal()
        .wait(HELD_PROMPT_PASS, None, || {
            if runtime.exiting() {
                return Ok(AgentPromptAdmission::Refused);
            }
            let host = crate::lock(runtime.host())?;
            if admission.fresh_prompt_attempt_over(&host, runtime.fence()) {
                return Ok(AgentPromptAdmission::Refused);
            }
            Ok(match admission.host_readiness(&host, runtime.fence()) {
                Ok(AgentPromptAdmission::Eligible) => AgentPromptAdmission::Eligible,
                Ok(_) => AgentPromptAdmission::Pending,
                Err(_) => AgentPromptAdmission::Refused,
            })
        })
        .ok()
}

#[cfg(test)]
mod tests;
