//! What a person sends to the attention an agent waits on: keys for its
//! dialog, or answers for the hook that waits for them.
use super::*;
#[cfg(feature = "local-runtime")]
use hmux_session_protocol::AgentQuestionAnswer;

/// The two answers Dure offers for a long conversation. The provider's
/// account-wide dismissal is never a choice here.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResumeChoice {
    Summary,
    Full,
}

impl ResumeChoice {
    /// The card's answer and whether the person asked to use it every time.
    /// Only a Host-raised resume menu may act on this pair.
    #[must_use]
    pub fn from_answer(question: &str, option: &str) -> Option<(Self, bool)> {
        if question != "Resume this long conversation?" {
            return None;
        }
        match option {
            "Resume from summary" => Some((Self::Summary, false)),
            "Resume full session as-is" => Some((Self::Full, false)),
            "Always resume from summary" => Some((Self::Summary, true)),
            "Always resume full session as-is" => Some((Self::Full, true)),
            _ => None,
        }
    }
}

impl TerminalSurfaceAttachment {
    /// Answer only a Host-recognized resume menu. A provider question with
    /// identical wording must never receive a saved answer. One digit for
    /// the second option leaves no trailing Enter for a later prompt.
    #[cfg(feature = "local-runtime")]
    pub fn answer_local_resume(
        catalog: &LocalSessionCatalog,
        expected: &SessionFence,
        attention_id: &str,
        choice: ResumeChoice,
        timeout: Duration,
        admits: impl FnOnce() -> bool,
    ) -> Result<InputReceipt, ClientError> {
        let required = (choice == ResumeChoice::Full)
            .then_some(hmux_runtime_contract::TERMINAL_RESUME_FULL_CAPABILITY);
        Self::answer_local_attention(
            catalog,
            expected,
            attention_id,
            timeout,
            required,
            |runtime| {
                if !runtime.is_some_and(|state| {
                    state.input_reason == Some(crate::AgentInputReason::ResumeChoice)
                        && state.attention_id.as_deref() == Some(attention_id)
                }) {
                    return Err(attention_response_changed());
                }
                if !admits() {
                    return Err(attention_response_not_admitted(
                        "the resume menu takes no answer from here; nothing was written",
                    ));
                }
                Ok(vec![match choice {
                    ResumeChoice::Summary => ("Enter", "Enter"),
                    ResumeChoice::Full => ("2", "Digit2"),
                }])
            },
        )
    }

    /// Hands `answers` to the hook that waits for them, on one exact local
    /// managed generation, while `attention_id` names its pending question
    /// (`AgentQuestionRequest::takes_answers`). The Host compares them with
    /// what was asked and refuses any mismatch with its own code and nothing
    /// handed over. The receipt says that the hook has them, not that the
    /// provider took them. A Host that predates this refuses before anything
    /// is sent (`hmux_attention_response_unavailable`).
    #[cfg(feature = "local-runtime")]
    pub fn hand_over_local_answers(
        catalog: &LocalSessionCatalog,
        expected: &SessionFence,
        attention_id: &str,
        answers: &[AgentQuestionAnswer],
        timeout: Duration,
    ) -> Result<InputReceipt, ClientError> {
        let mut surface = Self::connect_local_attention_response(catalog, expected, None)?;
        let response = AttentionResponseInputIntent {
            expected_attention_id: attention_id.to_owned(),
            keys: Vec::new(),
            answers: answers
                .iter()
                .map(|answer| terminal_state_protocol::QuestionAnswer {
                    question: answer.question.clone(),
                    labels: answer.labels.clone(),
                    own_words: answer.own_words.clone(),
                })
                .collect(),
        };
        let handed_over = surface
            .respond_to_attention(response, timeout)
            .and_then(require_handed_over);
        let _ = surface.detach();
        handed_over
    }

    /// Opens one exact local managed generation to answer the attention it
    /// is waiting on. An answer is the person's input, so it attaches as the
    /// person's terminal surface does, without a managed authorization proof
    /// (Hosts admit one only for a provider stop, a state report or an agent
    /// prompt); the Host's attention fence decides whether it is taken.
    #[cfg(feature = "local-runtime")]
    pub(super) fn connect_local_attention_response(
        catalog: &LocalSessionCatalog,
        expected: &SessionFence,
        required: Option<&str>,
    ) -> Result<Self, ClientError> {
        let session = open_exact_local_managed(
            catalog,
            expected,
            "hmux_attention_response_requires_managed",
            "an attention response requires a managed session",
        )?;
        if required.is_some_and(|name| !session.descriptor().capabilities.iter().any(|c| c == name))
        {
            return Err(attention_response_not_admitted(
                "this Host cannot answer in full",
            ));
        }
        let options = Self::connection_options(TerminalSurfaceAccess::ReadOnly, None)
            .with_terminal_attention_response_input()
            .with_terminal_attention_answers_input();
        let connection = session.connect_with_options(options)?;
        Self::from_connection(connection)
    }

    /// Answers the attention `expected_attention_id` names with these keys,
    /// written as one Host transaction. The Host refuses with nothing written
    /// (`hmux_attention_response_changed`) unless that attention is still
    /// the current one and no key input reached the terminal since it was
    /// raised, so a stale view can never type into a later prompt. A Host
    /// that predates the operation refuses before anything is sent
    /// (`hmux_attention_response_unavailable`). There is no retry.
    pub(super) fn send_attention_response_confirmed(
        &mut self,
        expected_attention_id: &str,
        keys: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<InputReceipt, ClientError> {
        let keys = keys
            .iter()
            .map(|(key, code)| KeyInputIntent {
                key: (*key).to_owned(),
                code: (*code).to_owned(),
                modifiers: 0,
                repeat: false,
            })
            .collect();
        let response = AttentionResponseInputIntent {
            expected_attention_id: expected_attention_id.to_owned(),
            keys,
            answers: Vec::new(),
        };
        self.respond_to_attention(response, timeout)
            .and_then(require_written_attention_response)
    }

    /// Sends one response, whichever kind this Host takes, and returns its
    /// receipt.
    fn respond_to_attention(
        &mut self,
        response: AttentionResponseInputIntent,
        timeout: Duration,
    ) -> Result<InputReceipt, ClientError> {
        validate_timeout(timeout)?;
        let granted = self
            .input_writer
            .as_ref()
            .map(TerminalInputWriterCapability::attention_response_input)
            .unwrap_or_default();
        if (!response.keys.is_empty() && !granted.keys)
            || (!response.answers.is_empty() && !granted.answers)
        {
            return Err(ClientError::transport(
                "hmux_attention_response_unavailable",
                "this session's Host does not take this answer to an attention; nothing was sent",
            ));
        }
        let deadline = Instant::now().checked_add(timeout).ok_or_else(|| {
            ClientError::transport(
                "hmux_attention_response_deadline_invalid",
                "attention response deadline overflowed",
            )
        })?;
        let receipt = self.send_intent_before(
            move |_| InputIntent {
                intent: Some(input_intent::Intent::AttentionResponse(response)),
            },
            ReceiptKind::Input,
            deadline,
        )?;
        let TerminalIntentReceipt::Input(input) = receipt else {
            unreachable!("attention response always expects an input receipt")
        };
        Ok(input)
    }
}

/// An attention that moved on is a definite not-written outcome with its own
/// stable code: the person may already have answered it in the terminal.
fn require_written_attention_response(receipt: InputReceipt) -> Result<InputReceipt, ClientError> {
    if matches!(
        receipt.outcome.as_ref(),
        Some(input_receipt::Outcome::Refused(refused))
            if refused.reason == InputRefusalReason::AttentionChanged as i32
    ) {
        return Err(attention_response_changed());
    }
    require_written_input(receipt)
}

/// Every refusal of answers is a definite one: nothing reached the hook. Each
/// keeps its own stable code.
#[cfg(feature = "local-runtime")]
fn require_handed_over(receipt: InputReceipt) -> Result<InputReceipt, ClientError> {
    use InputRefusalReason as Reason;

    let refused = match &receipt.outcome {
        Some(input_receipt::Outcome::AnswersHandedOver(_)) => return Ok(receipt),
        Some(input_receipt::Outcome::Refused(refused)) => Reason::try_from(refused.reason).ok(),
        _ => None,
    };
    let (code, message) = match refused {
        Some(Reason::AttentionChanged) => return Err(attention_response_changed()),
        Some(Reason::AnswersNotTaken) => (
            "hmux_question_answers_not_taken",
            "no hook waits for the answers to this question",
        ),
        Some(Reason::QuestionAlreadyAnswered) => (
            "hmux_question_already_answered",
            "this question was already answered",
        ),
        Some(Reason::AnswerQuestionUnknown) => (
            "hmux_question_answer_unknown_question",
            "an answer names a question that was not asked",
        ),
        Some(Reason::AnswerQuestionRepeated) => (
            "hmux_question_answer_repeated_question",
            "a question is answered twice",
        ),
        Some(Reason::AnswerQuestionMissing) => (
            "hmux_question_answer_missing_question",
            "a question has no answer",
        ),
        Some(Reason::AnswerLabelUnknown) => (
            "hmux_question_answer_unknown_label",
            "an answer chooses a label that the question does not offer",
        ),
        Some(Reason::AnswerLabelRepeated) => (
            "hmux_question_answer_repeated_label",
            "an answer chooses a label twice",
        ),
        Some(Reason::AnswerTooManyChoices) => (
            "hmux_question_answer_too_many_choices",
            "an answer makes more than the one choice its question takes",
        ),
        Some(Reason::AnswerEmpty) => ("hmux_question_answer_empty", "an answer says nothing"),
        Some(Reason::AnswerOwnWordsNotOffered) => (
            "hmux_question_answer_own_words_not_offered",
            "an answer has own words that its question does not take",
        ),
        Some(Reason::AnswerTooLarge) => ("hmux_question_answer_too_large", "an answer is too long"),
        // A receipt of another kind says nothing about the hook, and any
        // other refusal is the one every input gets.
        _ => return require_written_input(receipt).and_then(|_| Err(receipt_of_a_write())),
    };
    Err(ClientError::transport(
        code,
        format!("{message}; nothing was handed over"),
    ))
}

#[cfg(feature = "local-runtime")]
fn receipt_of_a_write() -> ClientError {
    ClientError::transport(
        "hmux_terminal_input_receipt_invalid",
        "Hmux Host answered handed-over answers with the receipt of a terminal write",
    )
}

#[cfg(all(test, feature = "local-runtime"))]
mod tests {
    use super::*;
    use terminal_state_protocol::{InputAnswersHandedOver, InputRefused, InputWrittenToPty};

    fn receipt(outcome: input_receipt::Outcome) -> InputReceipt {
        InputReceipt {
            in_reply_to_record_id: 3,
            outcome: Some(outcome),
        }
    }

    fn refused(reason: InputRefusalReason) -> InputReceipt {
        receipt(input_receipt::Outcome::Refused(InputRefused {
            reason: reason as i32,
            detail: None,
        }))
    }

    #[test]
    fn every_refusal_of_answers_has_a_code_of_its_own() {
        let answers = (InputRefusalReason::AnswersNotTaken as i32
            ..=InputRefusalReason::AnswerTooLarge as i32)
            .map(|reason| InputRefusalReason::try_from(reason).unwrap());
        let codes = answers
            .chain([
                InputRefusalReason::AttentionChanged,
                InputRefusalReason::HostExiting,
            ])
            .map(|reason| {
                require_handed_over(refused(reason))
                    .err()
                    .unwrap()
                    .code()
                    .to_owned()
            })
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(codes.len(), 13);
        assert!(codes.contains("hmux_question_already_answered"));
        assert!(codes.contains("hmux_attention_response_changed"));
        assert!(codes.contains("hmux_terminal_input_refused"));
    }

    #[test]
    fn resume_choice_only_recognizes_the_two_card_answers_and_explicit_opt_ins() {
        use ResumeChoice::{Full, Summary};
        let question = "Resume this long conversation?";
        for (label, choice, remember) in [
            ("Resume from summary", Summary, false),
            ("Resume full session as-is", Full, false),
            ("Always resume from summary", Summary, true),
            ("Always resume full session as-is", Full, true),
        ] {
            assert_eq!(
                ResumeChoice::from_answer(question, label),
                Some((choice, remember))
            );
            assert_eq!(ResumeChoice::from_answer("Another question?", label), None);
        }
        for other in ["Don't ask again", "2", "Always", "Resume from summary "] {
            assert_eq!(ResumeChoice::from_answer(question, other), None);
        }
    }

    #[test]
    fn answers_are_confirmed_only_by_their_own_receipt() {
        let handed_over = receipt(input_receipt::Outcome::AnswersHandedOver(
            InputAnswersHandedOver {},
        ));
        let written = receipt(input_receipt::Outcome::WrittenToPty(InputWrittenToPty {
            input_baseline_output_sequence: Some(1),
            agent_runtime_revision: None,
        }));
        assert!(require_handed_over(handed_over.clone()).is_ok());
        assert!(require_handed_over(written.clone()).is_err());
        assert!(require_written_attention_response(written).is_ok());
        assert!(require_written_attention_response(handed_over).is_err());
    }
}
