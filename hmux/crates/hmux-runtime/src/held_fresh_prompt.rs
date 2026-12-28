//! The hold of a fresh agent's brief its sender left with the Host
//! (`hold_until_admitted`), and its writer, for both runtimes.
//!
//! When a brief's start is still converging at the end of its sender's wait
//! (the provider has not reported itself ready, a dialog the program reports
//! open or a startup gate holds the keys), the Host holds it
//! (`TerminalReplay::hold_fresh_prompt`) and answers the sender that it is
//! held. This writer then types it once the Host admits it, through the same
//! admission and serialized PTY input as the sender's own write
//! (`HostWriterRuntime::write_for_sender`), so it is written at most once,
//! never into a dialog and never after the person's own prompt. It waits
//! through every refusal that passes and lets the brief go only when its
//! attempt is over (`TerminalReplay::fresh_prompt_end`), the Host
//! exits, or the terminal took nothing of it twice. The sender was told only
//! that the brief is held, so each step is published with the agent's state
//! (`AgentRuntimeStateProjection::fresh_prompt`).

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use hmux_host::local_protocol::{
    AgentRuntimeStateProjection, FreshPromptLetGoReason, OperationReceiptReason, SessionFence,
};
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

/// What a writer of the Host's own needs of the runtime it runs in: the
/// writer of a held brief, and of the Host's Enter for a sender (`resubmit`).
pub(crate) trait HostWriterRuntime: Send + Sync + 'static {
    fn admission_signal(&self) -> &AgentPromptAdmissionSignal;
    fn host(&self) -> &Mutex<SessionHost>;
    fn fence(&self) -> &SessionFence;
    /// Whether the Host exits, so nothing is written any more.
    fn exiting(&self) -> bool;
    /// Writes `intent` as the runtime writes any input, deciding on
    /// `admission` again before the first byte. `None` when the runtime could
    /// not try.
    fn write_for_sender(
        &self,
        intent: &InputIntent,
        input_effect: ControllerInputEffect,
        admission: &InputAdmission,
    ) -> Option<InputTransactionOutcome>;
    /// Publishes `state`, which `host` just gave, in the order of the Host's
    /// other states, and lets the Host go.
    fn publish(&self, host: MutexGuard<'_, SessionHost>, state: AgentRuntimeStateProjection);
}

/// Why the writer of a held brief was done with it, if it wrote nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HoldEnd {
    /// The brief's attempt was over, or the Host exits.
    Over,
    /// A final refusal or the terminal took nothing of it.
    Unwritten(FreshPromptLetGoReason),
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
        Ok(FreshPromptHold::Taken | FreshPromptHold::Unavailable) | Err(_) => None,
        Ok(hold) => Some(hold),
    }
}

/// Starts the writer of a brief the Host just started to hold, and returns
/// why the sender's own write was not written: the brief is held. When the
/// writer cannot start, the hold is let go at once, and the sender is told
/// the brief was not written. The caller holds no Host lock.
pub(crate) fn start_writer<R: HostWriterRuntime>(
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
fn start_writer_on<R: HostWriterRuntime>(
    runtime: &Arc<R>,
    intent: InputIntent,
    input_effect: ControllerInputEffect,
    admission: &InputAdmission,
    spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()>,
) -> OperationReceiptReason {
    let writer_runtime = Arc::clone(runtime);
    let admission = admission.for_held_write(HELD_PROMPT_PASS);
    let held_admission = admission.clone();
    if let Ok(host) = runtime.host().lock() {
        publish_fresh_prompt(runtime.as_ref(), host);
    }
    let spawned = spawn(Box::new(move || {
        let end = write_once_admitted(writer_runtime.as_ref(), &intent, input_effect, &admission);
        release(writer_runtime.as_ref(), &admission, end);
    }));
    if spawned.is_err() {
        release(
            runtime.as_ref(),
            &held_admission,
            HoldEnd::Unwritten(FreshPromptLetGoReason::WriteFailed),
        );
        return OperationReceiptReason::AgentRuntimeChanged;
    }
    OperationReceiptReason::FreshPromptHeld
}

/// Publishes what became of the held brief, when it changed.
fn publish_fresh_prompt(runtime: &impl HostWriterRuntime, mut host: MutexGuard<'_, SessionHost>) {
    if let Some(state) = host.fresh_prompt_publication() {
        runtime.publish(host, state);
    }
}

/// Lets the brief go, says why when nothing of it was written, and wakes the
/// writes that waited for it to go first
/// (`TerminalReplay::input_reserved_for_person`).
fn release(runtime: &impl HostWriterRuntime, admission: &InputAdmission, end: HoldEnd) {
    if let Ok(mut host) = runtime.host().lock() {
        let unwritten = match end {
            HoldEnd::Over => admission
                .fresh_prompt_end(&host, runtime.fence())
                .unwrap_or(FreshPromptLetGoReason::AgentExited),
            HoldEnd::Unwritten(reason) => reason,
        };
        host.release_fresh_prompt(runtime.fence(), unwritten);
        publish_fresh_prompt(runtime, host);
    }
    runtime.admission_signal().notify();
}

/// Waits until the Host admits the held brief, then writes it. A write that
/// another input overtook between the two waits again. One the terminal took
/// nothing of is tried once more, under the same admission. Anything else
/// ends the hold: the brief written, also in part, its attempt over, the Host
/// exiting, or a second write that failed.
fn write_once_admitted(
    runtime: &impl HostWriterRuntime,
    intent: &InputIntent,
    input_effect: ControllerInputEffect,
    admission: &InputAdmission,
) -> HoldEnd {
    let mut failed = false;
    loop {
        if let Err(end) = wait_until_admitted(runtime, admission) {
            return end;
        }
        match runtime.write_for_sender(intent, input_effect, admission) {
            Some(InputTransactionOutcome::NotWritten(
                OperationReceiptReason::AgentRuntimeChanged,
            )) => {}
            // The last three are question answers or a limit-menu dismiss, which no held brief is.
            Some(
                InputTransactionOutcome::Written
                | InputTransactionOutcome::Failed(_)
                | InputTransactionOutcome::HandedOver
                | InputTransactionOutcome::AnswersRefused(_)
                | InputTransactionOutcome::LimitMenuRefused(_),
            ) => {
                return HoldEnd::Over;
            }
            Some(InputTransactionOutcome::NotWritten(_)) | None if runtime.exiting() => {
                return HoldEnd::Over;
            }
            Some(InputTransactionOutcome::NotWritten(_)) | None if failed => {
                return HoldEnd::Unwritten(FreshPromptLetGoReason::WriteFailed);
            }
            Some(InputTransactionOutcome::NotWritten(_)) | None => failed = true,
        }
    }
}

/// Keep waiting through temporary refusals, such as the person's answer
/// a program has yet to acknowledge. Only a final refusal ends the attempt.
fn wait_until_admitted(
    runtime: &impl HostWriterRuntime,
    admission: &InputAdmission,
) -> Result<(), HoldEnd> {
    loop {
        let mut end = HoldEnd::Over;
        let outcome = runtime.admission_signal().wait(HELD_PROMPT_PASS, None, || {
            if runtime.exiting() {
                return Ok(AgentPromptAdmission::Refused);
            }
            let host = crate::lock(runtime.host())?;
            if let Some(reason) = admission.fresh_prompt_end(&host, runtime.fence()) {
                // A late editor may appear before release takes the lock.
                // Keep the reason from the decision that ended the attempt.
                end = HoldEnd::Unwritten(reason);
                return Ok(AgentPromptAdmission::Refused);
            }
            Ok(match admission.host_readiness(&host, runtime.fence()) {
                Ok(AgentPromptAdmission::Eligible) => AgentPromptAdmission::Eligible,
                Ok(_) => AgentPromptAdmission::Pending,
                Err(_) => AgentPromptAdmission::Refused,
            })
        });
        match outcome {
            Ok(AgentPromptWaitOutcome::Ready) => return Ok(()),
            Ok(AgentPromptWaitOutcome::TimedOut) => continue,
            Ok(AgentPromptWaitOutcome::Refused) | Err(_) => return Err(end),
        }
    }
}

#[cfg(test)]
mod tests;
