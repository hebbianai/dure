//! A person's answers for the hook that waits for them, on the path their
//! keys take: the serialized input frame that orders them against every key,
//! after the provider's output is settled, so no answer follows a key
//! (`SessionHost::hand_over_answers`). Nothing reaches the PTY.
use super::{InputTransaction, InputTransactionFailure, InputTransactionOutcome};
use hmux_host::local_protocol::{AgentQuestionAnswer, SessionFence};
use hmux_host::session_host::SessionHost;
use hmux_host::terminal_replay::QuestionAnswers;
use terminal_state_protocol::AttentionResponseInputIntent;

/// The answers `response` carries, if it is one with answers.
pub(super) fn of(response: &AttentionResponseInputIntent) -> Option<QuestionAnswers> {
    (!response.answers.is_empty()).then(|| QuestionAnswers {
        expected_attention_id: response.expected_attention_id.clone(),
        answers: response
            .answers
            .iter()
            .map(|answer| AgentQuestionAnswer {
                question: answer.question.clone(),
                labels: answer.labels.clone(),
                own_words: answer.own_words.clone(),
            })
            .collect(),
        with_keys: !response.keys.is_empty(),
    })
}

pub(super) fn hand_over(
    host: &mut SessionHost,
    fence: &SessionFence,
    given: &QuestionAnswers,
) -> Result<InputTransaction, InputTransactionFailure> {
    let handed_over = host
        .hand_over_answers(fence, given)
        .map_err(InputTransactionFailure::before_write)?;
    let (outcome, runtime_state) = match handed_over {
        Ok(runtime_state) => (InputTransactionOutcome::HandedOver, runtime_state),
        Err(refusal) => (InputTransactionOutcome::AnswersRefused(refusal), None),
    };
    Ok(InputTransaction {
        outcome,
        runtime_state,
        admitted_agent_runtime_revision: None,
    })
}
