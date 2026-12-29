use hmux_host::local_protocol::{AnswerRefusal, InputReceiptState, OperationReceiptReason};
use terminal_state_protocol::{
    InputAnswersHandedOver, InputFailed, InputFailureReason, InputReceipt, InputRefusalReason,
    InputRefused, InputWrittenToPty, input_receipt,
};

use crate::input_transaction::InputTransactionOutcome;

pub(crate) fn classic_outcome(
    outcome: InputTransactionOutcome,
) -> (InputReceiptState, Option<OperationReceiptReason>) {
    match outcome {
        InputTransactionOutcome::Written => (InputReceiptState::WrittenToPty, None),
        InputTransactionOutcome::NotWritten(
            reason @ OperationReceiptReason::StaleControllerGeneration,
        ) => (InputReceiptState::Revoked, Some(reason)),
        // The legacy receipt has no distinct before-delivery write-failure
        // variant. Keep its wire shape conservative while Host state remains
        // unchanged and retryable under the serialized transaction contract.
        InputTransactionOutcome::NotWritten(reason @ OperationReceiptReason::PtyWriteFailed) => {
            (InputReceiptState::Failed, Some(reason))
        }
        InputTransactionOutcome::NotWritten(reason) => (InputReceiptState::Refused, Some(reason)),
        InputTransactionOutcome::Failed(reason) => (InputReceiptState::Failed, Some(reason)),
        // Classic input is bytes for the PTY and never carries answers or
        // limit-menu dismisses.
        InputTransactionOutcome::HandedOver
        | InputTransactionOutcome::AnswersRefused(_)
        | InputTransactionOutcome::LimitMenuRefused(_) => (
            InputReceiptState::Refused,
            Some(OperationReceiptReason::AttentionChanged),
        ),
    }
}

/// The receipt of one settled structured input. `baseline` is the output its
/// write is to be read after, for one that was written.
pub(crate) fn of_outcome(
    record_id: u64,
    outcome: InputTransactionOutcome,
    detail: Option<String>,
    baseline: u64,
    agent_runtime_revision: Option<u64>,
) -> InputReceipt {
    match outcome {
        InputTransactionOutcome::Written => written(record_id, baseline, agent_runtime_revision),
        InputTransactionOutcome::NotWritten(reason) => not_written(record_id, reason, detail),
        InputTransactionOutcome::Failed(reason) => failed(record_id, reason, detail),
        InputTransactionOutcome::HandedOver => InputReceipt {
            in_reply_to_record_id: record_id,
            outcome: Some(input_receipt::Outcome::AnswersHandedOver(
                InputAnswersHandedOver {},
            )),
        },
        InputTransactionOutcome::AnswersRefused(refusal) => {
            refused(record_id, answers_refused(refusal), None)
        }
        InputTransactionOutcome::LimitMenuRefused(_) => {
            refused(record_id, InputRefusalReason::AgentRuntimeChanged, None)
        }
    }
}

fn answers_refused(refusal: AnswerRefusal) -> InputRefusalReason {
    match refusal {
        AnswerRefusal::AttentionChanged => InputRefusalReason::AttentionChanged,
        AnswerRefusal::WithKeys => InputRefusalReason::AnswersWithKeys,
        AnswerRefusal::NotTaken => InputRefusalReason::AnswersNotTaken,
        AnswerRefusal::AlreadyAnswered => InputRefusalReason::QuestionAlreadyAnswered,
        AnswerRefusal::QuestionUnknown => InputRefusalReason::AnswerQuestionUnknown,
        AnswerRefusal::QuestionRepeated => InputRefusalReason::AnswerQuestionRepeated,
        AnswerRefusal::QuestionMissing => InputRefusalReason::AnswerQuestionMissing,
        AnswerRefusal::LabelUnknown => InputRefusalReason::AnswerLabelUnknown,
        AnswerRefusal::LabelRepeated => InputRefusalReason::AnswerLabelRepeated,
        AnswerRefusal::TooManyChoices => InputRefusalReason::AnswerTooManyChoices,
        AnswerRefusal::Empty => InputRefusalReason::AnswerEmpty,
        AnswerRefusal::OwnWordsNotOffered => InputRefusalReason::AnswerOwnWordsNotOffered,
        AnswerRefusal::TooLarge => InputRefusalReason::AnswerTooLarge,
    }
}

pub(crate) fn written(
    record_id: u64,
    input_baseline_output_sequence: u64,
    agent_runtime_revision: Option<u64>,
) -> InputReceipt {
    InputReceipt {
        in_reply_to_record_id: record_id,
        outcome: Some(input_receipt::Outcome::WrittenToPty(InputWrittenToPty {
            input_baseline_output_sequence: Some(input_baseline_output_sequence),
            agent_runtime_revision,
        })),
    }
}

pub(crate) fn refused(
    record_id: u64,
    reason: InputRefusalReason,
    detail: Option<String>,
) -> InputReceipt {
    InputReceipt {
        in_reply_to_record_id: record_id,
        outcome: Some(input_receipt::Outcome::Refused(InputRefused {
            reason: reason as i32,
            detail,
        })),
    }
}

/// `detail` is the bounded failure class behind a catch-all reason; it is
/// only forwarded with `ResourceLimit`, the one wire reason that hides its
/// underlying cause.
pub(crate) fn not_written(
    record_id: u64,
    reason: OperationReceiptReason,
    detail: Option<String>,
) -> InputReceipt {
    match reason {
        OperationReceiptReason::HostExiting => {
            refused(record_id, InputRefusalReason::HostExiting, None)
        }
        OperationReceiptReason::AuthorizationDenied
        | OperationReceiptReason::ControllerConflict
        | OperationReceiptReason::StaleControllerGeneration => {
            refused(record_id, InputRefusalReason::AuthorizationDenied, None)
        }
        OperationReceiptReason::InputTooLarge => {
            refused(record_id, InputRefusalReason::InputTooLarge, None)
        }
        OperationReceiptReason::AgentRuntimeChanged => {
            refused(record_id, InputRefusalReason::AgentRuntimeChanged, None)
        }
        OperationReceiptReason::UnsubmittedDraft => {
            refused(record_id, InputRefusalReason::UnsubmittedDraft, None)
        }
        OperationReceiptReason::AttentionChanged => {
            refused(record_id, InputRefusalReason::AttentionChanged, None)
        }
        OperationReceiptReason::ProviderLimit => {
            refused(record_id, InputRefusalReason::ProviderLimit, None)
        }
        OperationReceiptReason::DraftChanged => {
            refused(record_id, InputRefusalReason::DraftChanged, None)
        }
        OperationReceiptReason::FreshPromptHeld => {
            refused(record_id, InputRefusalReason::FreshPromptHeld, None)
        }
        OperationReceiptReason::ResourceLimit => {
            refused(record_id, InputRefusalReason::ResourceLimit, detail)
        }
        OperationReceiptReason::PtyWriteFailed
        | OperationReceiptReason::InvalidTerminalDimensions
        | OperationReceiptReason::PlatformResizeFailed => {
            failed(record_id, OperationReceiptReason::PtyWriteFailed, None)
        }
    }
}

/// An after-write failure: at least one byte reached the PTY. `HostExiting`
/// and the catch-all keep their own wire reason; everything else is the
/// PTY write itself. `detail` travels only with the catch-all.
pub(crate) fn failed(
    record_id: u64,
    reason: OperationReceiptReason,
    detail: Option<String>,
) -> InputReceipt {
    let (reason, detail) = match reason {
        OperationReceiptReason::HostExiting => (InputFailureReason::HostExiting, None),
        OperationReceiptReason::ResourceLimit => (InputFailureReason::ResourceLimit, detail),
        _ => (InputFailureReason::PtyWriteFailed, None),
    };
    InputReceipt {
        in_reply_to_record_id: record_id,
        outcome: Some(input_receipt::Outcome::Failed(InputFailed {
            reason: reason as i32,
            detail,
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_byte_pty_failure_is_not_misreported_as_authorization_refusal() {
        let receipt = not_written(7, OperationReceiptReason::PtyWriteFailed, None);

        assert!(matches!(
            receipt.outcome,
            Some(input_receipt::Outcome::Failed(InputFailed { reason, detail: None }))
                if reason == InputFailureReason::PtyWriteFailed as i32
        ));
        assert_eq!(
            classic_outcome(InputTransactionOutcome::NotWritten(
                OperationReceiptReason::PtyWriteFailed,
            )),
            (
                InputReceiptState::Failed,
                Some(OperationReceiptReason::PtyWriteFailed),
            )
        );
    }

    #[test]
    fn host_refusals_keep_their_bounded_wire_reason() {
        for (operation, expected) in [
            (
                OperationReceiptReason::HostExiting,
                InputRefusalReason::HostExiting,
            ),
            (
                OperationReceiptReason::InputTooLarge,
                InputRefusalReason::InputTooLarge,
            ),
            (
                OperationReceiptReason::ResourceLimit,
                InputRefusalReason::ResourceLimit,
            ),
            (
                OperationReceiptReason::AgentRuntimeChanged,
                InputRefusalReason::AgentRuntimeChanged,
            ),
            (
                OperationReceiptReason::UnsubmittedDraft,
                InputRefusalReason::UnsubmittedDraft,
            ),
            (
                OperationReceiptReason::AttentionChanged,
                InputRefusalReason::AttentionChanged,
            ),
            (
                OperationReceiptReason::ProviderLimit,
                InputRefusalReason::ProviderLimit,
            ),
            (
                OperationReceiptReason::DraftChanged,
                InputRefusalReason::DraftChanged,
            ),
            (
                OperationReceiptReason::FreshPromptHeld,
                InputRefusalReason::FreshPromptHeld,
            ),
        ] {
            let receipt = not_written(11, operation, None);
            assert!(matches!(
                receipt.outcome,
                Some(input_receipt::Outcome::Refused(InputRefused { reason, detail: None }))
                    if reason == expected as i32
            ));
        }
    }

    /// Answers handed over are no terminal write, and every refusal of them
    /// says which it is.
    #[test]
    fn answers_get_a_receipt_of_their_own() {
        let outcome = |outcome| of_outcome(5, outcome, None, 9, Some(3)).outcome.unwrap();
        assert!(matches!(
            outcome(InputTransactionOutcome::HandedOver),
            input_receipt::Outcome::AnswersHandedOver(_)
        ));
        let reasons = [
            AnswerRefusal::AttentionChanged,
            AnswerRefusal::WithKeys,
            AnswerRefusal::NotTaken,
            AnswerRefusal::AlreadyAnswered,
            AnswerRefusal::QuestionUnknown,
            AnswerRefusal::QuestionRepeated,
            AnswerRefusal::QuestionMissing,
            AnswerRefusal::LabelUnknown,
            AnswerRefusal::LabelRepeated,
            AnswerRefusal::TooManyChoices,
            AnswerRefusal::Empty,
            AnswerRefusal::OwnWordsNotOffered,
            AnswerRefusal::TooLarge,
        ]
        .map(
            |refusal| match outcome(InputTransactionOutcome::AnswersRefused(refusal)) {
                input_receipt::Outcome::Refused(refused) => refused.reason,
                _ => panic!("{refusal:?} is no refusal"),
            },
        );
        let distinct = std::collections::HashSet::from(reasons);
        assert_eq!(distinct.len(), reasons.len());
        assert!(!distinct.contains(&(InputRefusalReason::Unspecified as i32)));
    }

    #[test]
    fn after_write_failures_keep_their_own_wire_reason() {
        let receipt = failed(
            21,
            OperationReceiptReason::ResourceLimit,
            Some("replay_sequence_exhausted".to_string()),
        );
        assert!(matches!(
            receipt.outcome,
            Some(input_receipt::Outcome::Failed(InputFailed { reason, detail: Some(detail) }))
                if reason == InputFailureReason::ResourceLimit as i32
                    && detail == "replay_sequence_exhausted"
        ));
        let receipt = failed(22, OperationReceiptReason::HostExiting, None);
        assert!(matches!(
            receipt.outcome,
            Some(input_receipt::Outcome::Failed(InputFailed { reason, detail: None }))
                if reason == InputFailureReason::HostExiting as i32
        ));
        let receipt = failed(23, OperationReceiptReason::PtyWriteFailed, Some("x".into()));
        assert!(matches!(
            receipt.outcome,
            Some(input_receipt::Outcome::Failed(InputFailed { reason, detail: None }))
                if reason == InputFailureReason::PtyWriteFailed as i32
        ));
    }

    #[test]
    fn catch_all_refusal_carries_its_failure_class_and_honest_reasons_do_not() {
        let receipt = not_written(
            13,
            OperationReceiptReason::ResourceLimit,
            Some("replay_engine_failure_neg1_encode_key".to_string()),
        );
        assert!(matches!(
            receipt.outcome,
            Some(input_receipt::Outcome::Refused(InputRefused { reason, detail: Some(detail) }))
                if reason == InputRefusalReason::ResourceLimit as i32
                    && detail == "replay_engine_failure_neg1_encode_key"
        ));

        let receipt = not_written(
            14,
            OperationReceiptReason::HostExiting,
            Some("must_not_leak".to_string()),
        );
        assert!(matches!(
            receipt.outcome,
            Some(input_receipt::Outcome::Refused(InputRefused {
                detail: None,
                ..
            }))
        ));
    }
}
