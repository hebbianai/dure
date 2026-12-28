#[cfg(unix)]
use std::io;

use super::*;
use crate::controller_input::{SubmitScanner, WrittenPrefix, fold_written_input_prefix};
use crate::controller_input_effect::DraftFold;

/// Encodes once and retains exact delivery progress across PTY readiness waits.
/// The caller serializes whole input frames, but holds the Host only for each
/// nonblocking write and its corresponding semantic commit.
pub(crate) struct PreparedInput<'a> {
    encoded: Cow<'a, [u8]>,
    written: usize,
    effect: ControllerInputEffect,
    admission: InputAdmission,
    input_actor: Option<hmux_host::local_protocol::InputActor>,
    admitted_revision: Option<u64>,
}

pub(crate) enum InputStep {
    Pending(Option<AgentRuntimeStateProjection>),
    Complete(InputTransaction),
}

impl<'a> PreparedInput<'a> {
    pub(crate) fn new(
        host: &mut SessionHost,
        fence: &SessionFence,
        input: PtyInput<'a>,
        effect: ControllerInputEffect,
        admission: InputAdmission,
    ) -> Result<Self, InputTransactionFailure> {
        // This exact, guarded shortcut is a command to the working
        // provider. Scanning its escape sequence as text would manufacture
        // a draft and block the next message in the same burst.
        let effect = match admission {
            InputAdmission::DraftGuarded {
                scope: hmux_host::terminal_replay::DraftGuardScope::QueuedPrompt,
                ..
            } => ControllerInputEffect::NonInsertingKey,
            _ => effect,
        };
        let encoded = match admission {
            // Answers reach the hook as they are, and the PTY not at all.
            InputAdmission::QuestionAnswers(_) => Cow::Borrowed(&[][..]),
            _ => input
                .encode(host, fence)
                .map_err(InputTransactionFailure::before_write)?,
        };
        Ok(Self {
            encoded,
            written: 0,
            effect,
            admission,
            input_actor: None,
            admitted_revision: None,
        })
    }

    pub(crate) fn with_input_actor(
        mut self,
        input_actor: Option<hmux_host::local_protocol::InputActor>,
    ) -> Self {
        self.input_actor = input_actor;
        self
    }

    #[cfg(unix)]
    pub(crate) fn bytes_written(&self) -> usize {
        self.written
    }

    pub(crate) fn failure(&self, reason: OperationReceiptReason) -> InputTransactionOutcome {
        if self.written == 0 {
            InputTransactionOutcome::NotWritten(reason)
        } else {
            InputTransactionOutcome::Failed(if reason == OperationReceiptReason::HostExiting {
                OperationReceiptReason::PtyWriteFailed
            } else {
                reason
            })
        }
    }

    #[cfg(unix)]
    pub(crate) fn admitted_revision(&self) -> Option<u64> {
        self.admitted_revision
    }

    pub(crate) fn advance(
        &mut self,
        host: &mut SessionHost,
        fence: &SessionFence,
        scanner: &mut SubmitScanner,
        read: ProgramStatusRead,
        write: impl FnOnce(&[u8]) -> PtyWriteOutcome,
    ) -> Result<InputStep, InputTransactionFailure> {
        if let InputAdmission::QuestionAnswers(given) = &self.admission {
            return question_answers::hand_over(host, fence, given).map(InputStep::Complete);
        }
        // The caller holds the serialized PTY input frame here, so no other
        // keystroke can land between this check and the first written byte.
        if self.written == 0 {
            if matches!(self.admission, InputAdmission::DismissLimitMenu) {
                if scanner.is_in_paste() {
                    return Ok(InputStep::Complete(InputTransaction {
                        outcome: InputTransactionOutcome::LimitMenuRefused(
                            DismissLimitMenuRefusal::PasteOpen,
                        ),
                        runtime_state: None,
                        admitted_agent_runtime_revision: None,
                    }));
                }
                if let Err(reason) = host
                    .dismiss_limit_menu_admitted(fence, read)
                    .map_err(InputTransactionFailure::before_write)?
                {
                    return Ok(InputStep::Complete(InputTransaction {
                        outcome: InputTransactionOutcome::LimitMenuRefused(reason),
                        runtime_state: None,
                        admitted_agent_runtime_revision: None,
                    }));
                }
            }
            if let Some(reason) = self
                .admission
                .refusal_before_first_byte(host, fence, read, scanner.is_in_paste())
                .map_err(InputTransactionFailure::before_write)?
            {
                return Ok(InputStep::Complete(InputTransaction {
                    outcome: self.failure(reason),
                    runtime_state: None,
                    admitted_agent_runtime_revision: None,
                }));
            }
        }
        let prepared_revision = if self.written == 0 {
            if let Some((target, _)) = self.admission.agent_prompt() {
                let Some(revision) = host
                    .prepare_agent_prompt(fence, target)
                    .map_err(InputTransactionFailure::before_write)?
                else {
                    let (reason, runtime_state) = self.admission.agent_prompt_refusal(
                        host,
                        fence,
                        OperationReceiptReason::AgentRuntimeChanged,
                    );
                    return Ok(InputStep::Complete(InputTransaction {
                        outcome: self.failure(reason),
                        runtime_state,
                        admitted_agent_runtime_revision: None,
                    }));
                };
                Some(revision)
            } else {
                None
            }
        } else {
            self.admitted_revision
        };

        let progress = write(&self.encoded[self.written..]);
        let start = self.written;
        self.written += progress.bytes_written;
        let prefix = &self.encoded[start..self.written];
        if !prefix.is_empty() {
            self.admitted_revision = prepared_revision;
        }
        if start == 0 && !prefix.is_empty() {
            if matches!(self.admission, InputAdmission::DismissLimitMenu) {
                host.record_limit_menu_dismiss_written(fence)
                    .map_err(InputTransactionFailure::after_write)?;
            }
            if let Some(key) = self.admission.fresh_prompt_key() {
                host.fresh_prompt_reached_terminal(fence, key)
                    .map_err(InputTransactionFailure::after_write)?;
            }
        }
        // Any keypress may answer a raised attention; focus and pointer
        // reports cannot. An attention response is itself the answer, so a
        // second one for the same attention refuses.
        if start == 0 && !prefix.is_empty() && self.effect.may_answer_attention() {
            host.record_controller_key_input(fence)
                .map_err(InputTransactionFailure::after_write)?;
        }
        let runtime_state =
            if prefix.is_empty() || matches!(self.admission, InputAdmission::DismissLimitMenu) {
                None
            } else {
                match self.effect.draft_fold() {
                    DraftFold::Bytes => fold_written_input_prefix(
                        host,
                        fence,
                        scanner,
                        WrittenPrefix {
                            bytes: prefix,
                            continues_frame: start > 0,
                            completes_frame: self.written == self.encoded.len(),
                        },
                        &self.admission,
                        self.admission.submit_person_override(self.input_actor),
                        read,
                    )
                    .map_err(InputTransactionFailure::after_write)?,
                    // One keypress has one effect, however many PTY writes
                    // deliver its bytes.
                    DraftFold::Edit(edit) if start == 0 => host
                        .record_controller_draft_edit(fence, edit, read)
                        .map_err(InputTransactionFailure::after_write)?,
                    DraftFold::InterruptRequest if start == 0 => host
                        .record_controller_interrupt_request(fence)
                        .map_err(InputTransactionFailure::after_write)?,
                    DraftFold::NonInsertingKey if start == 0 => host
                        .record_controller_non_inserting_key(fence)
                        .map_err(InputTransactionFailure::after_write)?,
                    DraftFold::MayAcceptSuggestion if start == 0 => host
                        .record_controller_suggestion_key(fence, read)
                        .map_err(InputTransactionFailure::after_write)?,
                    DraftFold::Edit(_)
                    | DraftFold::InterruptRequest
                    | DraftFold::NonInsertingKey
                    | DraftFold::MayAcceptSuggestion
                    | DraftFold::WriteOnly => {
                        host.record_controller_write(fence)
                            .map_err(InputTransactionFailure::after_write)?;
                        None
                    }
                }
            };
        if progress.pending {
            return Ok(InputStep::Pending(runtime_state));
        }
        Ok(InputStep::Complete(InputTransaction {
            outcome: match progress.outcome {
                Ok(()) => InputTransactionOutcome::Written,
                Err(reason) => self.failure(reason),
            },
            runtime_state,
            admitted_agent_runtime_revision: self.admitted_revision,
        }))
    }
}

impl PtyWriteOutcome {
    /// One nonblocking attempt, never a readiness wait under the Host lock.
    #[cfg(unix)]
    pub(crate) fn nonblocking(expected: usize, outcome: io::Result<usize>) -> Self {
        match outcome {
            Ok(count) if count > 0 && count < expected => Self {
                bytes_written: count,
                outcome: Ok(()),
                pending: true,
            },
            Ok(count) if count == expected => Self::from_progress(expected, count, Ok(())),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                Self {
                    bytes_written: 0,
                    outcome: Ok(()),
                    pending: true,
                }
            }
            Ok(count) => {
                Self::from_progress(expected, count, Err(OperationReceiptReason::PtyWriteFailed))
            }
            Err(_) => Self::from_progress(expected, 0, Err(OperationReceiptReason::PtyWriteFailed)),
        }
    }
}
