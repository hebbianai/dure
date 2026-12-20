use std::sync::atomic::Ordering;

use hmux_host::local_protocol::{FrameBody, OperationReceiptReason};
use hmux_host::terminal_replay::ProgramStatusRead;

use crate::controller_input_effect::ControllerInputEffect;
pub(crate) use crate::input_transaction::{InputAdmission, PtyInput};
use crate::input_transaction::{
    InputStep, InputTransactionOutcome, PreparedInput, PtyWriteOutcome, input_operation_detail,
    input_operation_reason,
};

use super::{Result, ServerState, lock, lock_pty_writer_preserving_liveness};

pub(crate) struct InputApplication {
    pub(crate) controller_generation: u64,
    pub(crate) outcome: InputTransactionOutcome,
    /// Bounded failure-class token behind a catch-all wire reason; `None`
    /// whenever the wire reason already names the exact cause.
    pub(crate) detail: Option<String>,
    #[cfg(feature = "terminal-state-stream")]
    pub(crate) input_baseline_output_sequence: Option<u64>,
    #[cfg(feature = "terminal-state-stream")]
    pub(crate) admitted_agent_runtime_revision: Option<u64>,
    /// This write's prompt is now held for its start, and its writer must
    /// start (`held_fresh_prompt`).
    #[cfg(feature = "terminal-state-stream")]
    pub(crate) hold_started: bool,
}

#[cfg(feature = "terminal-state-stream")]
#[derive(Clone, Copy)]
pub(crate) struct InputTimingCorrelation {
    pub(crate) client_id: u64,
    pub(crate) record_id: u64,
}

/// Applies both legacy JSON and structured input through one PTY mutation
/// authority. This module is intentionally release-dark capable: control-only
/// and legacy clients still write input when terminal-state-stream is absent.
///
/// A write that waits for the Host (an agent prompt, a draft-guarded write)
/// waits outside the PTY writer, then takes the input frame, settles the
/// provider's output and decides again. If the settled output says it still
/// waits, it goes back to waiting with what remains of its budget. A prompt
/// that waits for the person's own Enter waits in line behind those that came
/// before it (`PlaceInLine`), and is not written once `sender_left` says the
/// client that sent it left.
pub(crate) fn apply_pty_input(
    state: &ServerState,
    input: PtyInput<'_>,
    input_effect: ControllerInputEffect,
    admission: InputAdmission,
    requested_controller_generation: Option<u64>,
    #[cfg(feature = "terminal-state-stream")] timing_correlation: Option<InputTimingCorrelation>,
    #[cfg(not(feature = "terminal-state-stream"))] _timing_correlation: Option<()>,
    sender_left: Option<&mut dyn FnMut() -> bool>,
) -> Result<InputApplication> {
    // A person at one of the Host's panes: its program is inspected at the
    // first step while they are.
    state.inspection_pace.saw_input(std::time::Instant::now());
    #[cfg(feature = "terminal-state-stream")]
    let started = std::time::Instant::now();
    #[cfg(feature = "terminal-state-stream")]
    let _fresh_prompt_write = admission.agent_prompt().and_then(|(target, _)| {
        state
            .agent_prompt_admission
            .fresh_prompt_write(&state.host, &state.fence, target)
    });
    #[cfg(feature = "terminal-state-stream")]
    let (place, mut sender_left) = if admission.waits_in_line() {
        (
            Some(state.agent_prompt_admission.take_place()?),
            sender_left,
        )
    } else {
        (None, None)
    };
    #[cfg(not(feature = "terminal-state-stream"))]
    let _ = sender_left;
    loop {
        #[cfg(feature = "terminal-state-stream")]
        if let Some(refused) = wait_for_host_admission(
            state,
            &admission,
            started,
            place.as_ref(),
            sender_left.as_deref_mut(),
        )? {
            return Ok(refused);
        }
        // What the settle degraded is reported when `output_reports` drops,
        // after `apply_serialized_input` released the input frame (see
        // `OutputReport`), even if it panics.
        #[cfg(feature = "terminal-state-stream")]
        let mut output_reports = super::pty_output::OutputReports::new(state);
        let applied = apply_serialized_input(
            state,
            input,
            input_effect,
            &admission,
            requested_controller_generation,
            #[cfg(feature = "terminal-state-stream")]
            timing_correlation,
            #[cfg(feature = "terminal-state-stream")]
            &mut output_reports,
        );
        #[cfg(feature = "terminal-state-stream")]
        drop(output_reports);
        if let Some(application) = applied? {
            return Ok(application);
        }
        // Still waiting once the settled output was read. A spent budget
        // refuses as a wait that ran out, so the wait never runs past the
        // sender's budget. A pass that found the write admitted still writes,
        // even when that pass itself ends after the budget.
        #[cfg(feature = "terminal-state-stream")]
        if admission
            .remaining_host_wait(started.elapsed())
            .is_none()
        {
            return refuse_wait(
                state,
                &admission,
                crate::agent_prompt_admission::AgentPromptWaitOutcome::TimedOut,
            );
        }
    }
}

pub(crate) fn host_exiting(state: &ServerState) -> bool {
    state.termination_requested.load(Ordering::Acquire)
        || state.provider_exit_observed.load(Ordering::Acquire)
}

/// Waits, outside the PTY writer and within what remains of the sender's
/// budget, until the Host admits this write (`InputAdmission::host_readiness`),
/// or returns why it was not written. For a draft-guarded write that is until
/// the terminal's input is no longer the person's: no unsubmitted controller
/// draft, no open question or approval the provider reported, and no dialog
/// the program reports. Every accepted PTY write, runtime change and program
/// status change wakes the waiter, and the Host fact is read again each time,
/// and at least every `RECHECK_AFTER` for parts of it that lapse with time.
/// The serialized writer reads the same fact before the first byte, so this
/// wait only spares a sender an early refusal while a person finishes typing
/// or answering. A write with a `place` in line waits for those before it
/// too, and gives up once its sender left.
#[cfg(feature = "terminal-state-stream")]
fn wait_for_host_admission(
    state: &ServerState,
    admission: &InputAdmission,
    started: std::time::Instant,
    place: Option<&crate::agent_prompt_admission::PlaceInLine<'_>>,
    mut sender_left: Option<&mut (dyn FnMut() -> bool + '_)>,
) -> Result<Option<InputApplication>> {
    use crate::agent_prompt_admission::AgentPromptWaitOutcome;
    use hmux_host::terminal_replay::AgentPromptAdmission;

    let Some(wait) = admission.host_wait() else {
        return Ok(None);
    };
    // Nothing signals when an approval's dialog comes to take keys, so an
    // answer that came before sleeps until then, within its budget.
    let ready_at = {
        let host = lock(&state.host)?;
        admission.answer_ready_at(&host, &state.fence)
    };
    if let Some(ready_at) = ready_at {
        let left = wait.saturating_sub(started.elapsed());
        std::thread::sleep(
            ready_at
                .saturating_duration_since(std::time::Instant::now())
                .min(left),
        );
    }
    let waited = state
        .agent_prompt_admission
        .wait(wait.saturating_sub(started.elapsed()), place, || {
            if host_exiting(state) || sender_left.as_mut().is_some_and(|left| left()) {
                return Ok(AgentPromptAdmission::Refused);
            }
            let host = lock(&state.host)?;
            Ok(admission
                .host_readiness(&host, &state.fence)
                .unwrap_or(AgentPromptAdmission::Refused))
        })?;
    if waited == AgentPromptWaitOutcome::Ready {
        return Ok(None);
    }
    refuse_wait(state, admission, waited).map(Some)
}

/// A write whose Host wait did not end ready: why it was not written, with
/// the prompts an unsubmitted draft now holds published. A fresh prompt
/// whose sender asked for the hold, and whose start still converges, is held
/// instead (`held_fresh_prompt`).
#[cfg(feature = "terminal-state-stream")]
fn refuse_wait(
    state: &ServerState,
    admission: &InputAdmission,
    waited: crate::agent_prompt_admission::AgentPromptWaitOutcome,
) -> Result<InputApplication> {
    let mut host = lock(&state.host)?;
    if let Some(hold) = hold_for_start(state, &mut host, admission, waited) {
        let controller_generation = host.controller_generation();
        let mut held = failed_application(
            controller_generation,
            None,
            OperationReceiptReason::FreshPromptHeld,
            None,
        );
        held.hold_started = hold == hmux_host::terminal_replay::FreshPromptHold::Started;
        return Ok(held);
    }
    let (reason, held) =
        admission.wait_refusal(&mut host, &state.fence, waited, host_exiting(state));
    let controller_generation = host.controller_generation();
    if let Some(runtime_state) = held {
        let _publish_order = lock(&state.publish_order)?;
        drop(host);
        state.broadcast_ordered(FrameBody::AgentRuntimeState(runtime_state));
    }
    Ok(failed_application(controller_generation, None, reason, None))
}

/// Claims the hold for a fresh prompt whose sender asked for it, when its
/// wait ran out with its start still converging. `None` refuses the write as
/// any other wait that did not end ready: no hold was asked for, the start
/// ended, or another prompt is held.
#[cfg(feature = "terminal-state-stream")]
fn hold_for_start(
    state: &ServerState,
    host: &mut hmux_host::session_host::SessionHost,
    admission: &InputAdmission,
    waited: crate::agent_prompt_admission::AgentPromptWaitOutcome,
) -> Option<hmux_host::terminal_replay::FreshPromptHold> {
    use hmux_host::terminal_replay::{AgentPromptAdmission, FreshPromptHold};

    let key = admission.held_prompt_key()?;
    let converging = waited == crate::agent_prompt_admission::AgentPromptWaitOutcome::TimedOut
        && !host_exiting(state)
        && matches!(
            admission.host_readiness(host, &state.fence),
            Ok(AgentPromptAdmission::Pending)
        );
    if !converging {
        return None;
    }
    match host.hold_fresh_prompt(&state.fence, key) {
        Ok(FreshPromptHold::Taken) | Err(_) => None,
        Ok(hold) => Some(hold),
    }
}

/// Writes one input frame under the whole-frame serialization. Returns `None`
/// when a write that waits for the Host finds, once the provider's output is
/// settled and before its first byte, that it still waits: the caller goes
/// back to its bounded wait. What the settle leaves to report goes to
/// `output_reports`, which the caller reports once this frame is released.
fn apply_serialized_input(
    state: &ServerState,
    input: PtyInput<'_>,
    input_effect: ControllerInputEffect,
    admission: &InputAdmission,
    requested_controller_generation: Option<u64>,
    #[cfg(feature = "terminal-state-stream")] timing_correlation: Option<InputTimingCorrelation>,
    #[cfg(feature = "terminal-state-stream")] output_reports: &mut super::pty_output::OutputReports<
        '_,
    >,
) -> Result<Option<InputApplication>> {
    let _input = state.pty_input_serial.lock("input frame");
    let mut prepared: Option<PreparedInput<'_>> = None;
    let mut mutation_generation = requested_controller_generation;
    loop {
        let before_first_byte = prepared
            .as_ref()
            .is_none_or(|input| input.bytes_written() == 0);
        let mut writer = lock_pty_writer_preserving_liveness(&state.pty_io, "input");
        // Read under the PTY I/O lock, which keeps output from being applied
        // between this read and the decision. The Host lock follows it here
        // as everywhere on the input path.
        #[cfg(feature = "terminal-state-stream")]
        let settled = admission.settles_before_write(before_first_byte, || {
            state
                .host
                .lock()
                .ok()
                .and_then(|host| host.terminal_dialog_open(&state.fence).ok())
                .unwrap_or(false)
        });
        // Only a settled read lets keys keep a fresh brief's authority as a
        // dialog's answer, and an approval's answer go out while the provider
        // writes.
        #[cfg_attr(not(feature = "terminal-state-stream"), allow(unused_mut))]
        let mut read = ProgramStatusRead::Unsettled;
        #[cfg(feature = "terminal-state-stream")]
        if settled {
            (writer, read) = super::pty_output::settle_pty_output(state, writer, output_reports);
        }
        let mut host = lock(&state.host)?;
        let controller_generation = host.controller_generation();
        let generation = *mutation_generation.get_or_insert(controller_generation);
        let refusal = if host_exiting(state) {
            Some((OperationReceiptReason::HostExiting, None))
        } else {
            host.admit_mutation(&state.fence, generation)
                .err()
                .map(|error| (input_operation_reason(&error), input_operation_detail(&error)))
        };
        if let Some((reason, detail)) = refusal {
            return Ok(Some(failed_application(
                controller_generation,
                prepared.as_ref(),
                reason,
                detail,
            )));
        }
        #[cfg(feature = "terminal-state-stream")]
        if settled
            && matches!(
                admission.host_readiness(&host, &state.fence),
                Ok(hmux_host::terminal_replay::AgentPromptAdmission::Pending)
            )
        {
            return Ok(None);
        }
        // Previously generated replies precede the first byte of a later frame.
        // Replies generated during a partial frame wait behind that frame.
        if before_first_byte {
            match writer.flush_replies() {
                Ok(true) => {}
                Ok(false) => {
                    drop(host);
                    drop(writer);
                    if wait_for_pty_input(state).is_err() {
                        return Ok(Some(failed_application(
                            controller_generation,
                            prepared.as_ref(),
                            OperationReceiptReason::PtyWriteFailed,
                            None,
                        )));
                    }
                    continue;
                }
                Err(_) => {
                    return Ok(Some(failed_application(
                        controller_generation,
                        prepared.as_ref(),
                        OperationReceiptReason::PtyWriteFailed,
                        None,
                    )));
                }
            }
        }
        if prepared.is_none() {
            prepared = Some(
                match PreparedInput::new(
                    &mut host,
                    &state.fence,
                    input,
                    input_effect,
                    admission.clone(),
                ) {
                    Ok(prepared) => prepared,
                    Err(failure) => {
                        return Ok(Some(failed_application(
                            controller_generation,
                            None,
                            failure.operation_reason(),
                            failure.detail(),
                        )));
                    }
                },
            );
        }
        let prepared = prepared
            .as_mut()
            .expect("input was prepared under the I/O lock");
        let step = {
            let mut scanner = lock(&state.controller_submit)?;
            prepared.advance(&mut host, &state.fence, &mut scanner, read, |bytes| {
                PtyWriteOutcome::nonblocking(bytes.len(), writer.write_input(bytes))
            })
        };
        #[cfg(feature = "terminal-state-stream")]
        state.agent_prompt_admission.notify();
        let (transaction, runtime_state) = match step {
            Ok(InputStep::Pending(runtime_state)) => (None, runtime_state),
            Ok(InputStep::Complete(mut transaction)) => {
                let runtime_state = transaction.runtime_state.take();
                (Some(transaction), runtime_state)
            }
            Err(failure) => {
                return Ok(Some(failure_projection(
                    controller_generation,
                    Some(prepared),
                    failure.outcome(),
                    failure.detail(),
                )));
            }
        };
        #[cfg(feature = "terminal-state-stream")]
        let input_baseline_output_sequence = transaction
            .as_ref()
            .filter(|transaction| transaction.outcome.is_written())
            .map(|_| host.current_output_seq());
        #[cfg(feature = "terminal-state-stream")]
        if let Some(baseline) = input_baseline_output_sequence
            .filter(|_| input_effect.awaits_echo() && prepared.bytes_written() > 0)
        {
            state.viewport_publication.arm_next_output_after_input(
                baseline,
                std::time::Instant::now(),
                timing_correlation,
            );
        }
        let application = transaction.map(|transaction| InputApplication {
            controller_generation,
            outcome: transaction.outcome,
            detail: None,
            #[cfg(feature = "terminal-state-stream")]
            input_baseline_output_sequence,
            #[cfg(feature = "terminal-state-stream")]
            admitted_agent_runtime_revision: transaction.admitted_agent_runtime_revision,
            #[cfg(feature = "terminal-state-stream")]
            hold_started: false,
        });
        if let Some(runtime_state) = runtime_state {
            let _publish_order = lock(&state.publish_order)?;
            drop(host);
            drop(writer);
            state.broadcast_ordered(FrameBody::AgentRuntimeState(runtime_state));
        } else {
            drop(host);
            drop(writer);
        }
        if application.is_some() {
            return Ok(application);
        }
        // Only whole-frame ordering is retained while waiting: output, resize,
        // exact observation and termination are free to acquire their locks.
        if wait_for_pty_input(state).is_err() {
            return Ok(Some(failed_application(
                controller_generation,
                Some(prepared),
                OperationReceiptReason::PtyWriteFailed,
                None,
            )));
        }
    }
}

fn wait_for_pty_input(state: &ServerState) -> std::io::Result<()> {
    match super::poll_fd(
        state.pty_fd,
        libc::POLLOUT,
        std::time::Duration::from_millis(20),
    ) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => Ok(()),
        Err(error) => Err(error),
    }
}

fn failed_application(
    controller_generation: u64,
    prepared: Option<&PreparedInput<'_>>,
    reason: OperationReceiptReason,
    detail: Option<String>,
) -> InputApplication {
    failure_projection(
        controller_generation,
        prepared,
        prepared.map_or(InputTransactionOutcome::NotWritten(reason), |input| {
            input.failure(reason)
        }),
        detail,
    )
}

fn failure_projection(
    controller_generation: u64,
    prepared: Option<&PreparedInput<'_>>,
    outcome: InputTransactionOutcome,
    detail: Option<String>,
) -> InputApplication {
    #[cfg(not(feature = "terminal-state-stream"))]
    let _ = prepared;
    InputApplication {
        controller_generation,
        outcome,
        detail,
        #[cfg(feature = "terminal-state-stream")]
        input_baseline_output_sequence: None,
        #[cfg(feature = "terminal-state-stream")]
        admitted_agent_runtime_revision: prepared.and_then(PreparedInput::admitted_revision),
        #[cfg(feature = "terminal-state-stream")]
        hold_started: false,
    }
}
