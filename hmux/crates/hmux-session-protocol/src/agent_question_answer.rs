//! A person's answers to the questions a provider asked, on their way to the
//! provider's hook that waits for them.
//!
//! The Host compares them with the questions it holds and hands them over as
//! the person gave them: how a provider wants them written stays with its
//! hook. The hook's broker asks for them with `AgentQuestionWait` on a
//! connection of its own and gets one `AgentQuestionWaitResult`.
use crate::{AgentQuestion, AgentQuestionRequest};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt;

/// A Host that lets the hook which reported a question wait for the person's
/// answers to it. A connection that asks for it waits and does nothing else:
/// it is no attachment, sees no terminal and controls nothing.
pub const AGENT_QUESTION_WAIT_CAPABILITY: &str = "agent_question_wait_v1";

/// Longest answer in the person's own words to one question.
pub const AGENT_QUESTION_ANSWER_MAX_OWN_WORDS_BYTES: usize = 8192;

/// The person's answer to one question.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentQuestionAnswer {
    /// The question's full text, as it was asked.
    pub question: String,
    /// The labels they chose, in the order they chose them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    /// What they wrote themselves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_words: Option<String>,
}

/// Why answers do not match the questions that were asked, or can not be
/// handed over. None of them reached the hook.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AnswerRefusal {
    /// The attention they name is no longer the current one, or a key reached
    /// the terminal since it was raised.
    AttentionChanged,
    /// Keys came with them.
    WithKeys,
    /// No hook waits for them.
    NotTaken,
    /// The question was answered this way already.
    AlreadyAnswered,
    QuestionUnknown,
    QuestionRepeated,
    QuestionMissing,
    LabelUnknown,
    LabelRepeated,
    /// More than one choice, own words counted as one, where one may be made.
    TooManyChoices,
    /// Nothing chosen, or blank own words.
    Empty,
    OwnWordsNotOffered,
    TooLarge,
}

impl AgentQuestionRequest {
    /// `answers` in the order the questions were asked, if they answer each
    /// of them once and as it may be answered.
    pub fn take_answers(
        &self,
        mut answers: Vec<AgentQuestionAnswer>,
    ) -> Result<Vec<AgentQuestionAnswer>, AnswerRefusal> {
        let mut answered = HashSet::new();
        for answer in &answers {
            let question = self
                .questions
                .iter()
                .find(|question| question.question == answer.question)
                .ok_or(AnswerRefusal::QuestionUnknown)?;
            if !answered.insert(answer.question.as_str()) {
                return Err(AnswerRefusal::QuestionRepeated);
            }
            question.check_answer(answer)?;
        }
        if answered.len() != self.questions.len() {
            return Err(AnswerRefusal::QuestionMissing);
        }
        answers.sort_by_key(|answer| {
            self.questions
                .iter()
                .position(|question| question.question == answer.question)
        });
        Ok(answers)
    }
}

impl AgentQuestion {
    fn check_answer(&self, answer: &AgentQuestionAnswer) -> Result<(), AnswerRefusal> {
        let mut chosen = HashSet::new();
        for label in &answer.labels {
            if !self.options.iter().any(|option| &option.label == label) {
                return Err(AnswerRefusal::LabelUnknown);
            }
            if !chosen.insert(label) {
                return Err(AnswerRefusal::LabelRepeated);
            }
        }
        if let Some(own_words) = &answer.own_words {
            if !self.other_answer {
                return Err(AnswerRefusal::OwnWordsNotOffered);
            }
            if own_words.trim().is_empty() {
                return Err(AnswerRefusal::Empty);
            }
            if own_words.len() > AGENT_QUESTION_ANSWER_MAX_OWN_WORDS_BYTES {
                return Err(AnswerRefusal::TooLarge);
            }
        }
        match chosen.len() + usize::from(answer.own_words.is_some()) {
            0 => Err(AnswerRefusal::Empty),
            choices if choices > 1 && !self.multi_select => Err(AnswerRefusal::TooManyChoices),
            _ => Ok(()),
        }
    }
}

/// The hook that reported a question waits for the person's answers to it.
/// The first and only frame on a connection that selected
/// `agent_question_wait_v1`; the wait ends with that connection.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentQuestionWait {
    pub request_id: String,
    /// The report that raised the question (`AgentStateReportCausality`).
    #[serde(with = "super::json_u64")]
    pub source_sequence: u64,
}

/// How a wait ended. The Host sends one and closes the connection.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentQuestionWaitResult {
    pub request_id: String,
    pub outcome: AgentQuestionWaitOutcome,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AgentQuestionWaitOutcome {
    /// The person's answers, one for each question in the order they were
    /// asked.
    Answered { answers: Vec<AgentQuestionAnswer> },
    /// There will be none.
    NotAnswered { reason: NoAnswerReason },
}

/// Why a waiting hook gets no answers.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoAnswerReason {
    /// The report it names raised no question that is still open.
    QuestionNotOpen,
    /// Another hook waits already.
    AlreadyWaiting,
    /// Answers to the question were handed over already.
    AlreadyAnswered,
    /// The person typed in the terminal since the question opened.
    TerminalInput,
    /// The question ended, or its session did.
    QuestionClosed,
}

// The answers are the person's; diagnostics name only how much they say.
impl fmt::Debug for AgentQuestionAnswer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentQuestionAnswer")
            .field("question_len", &self.question.len())
            .field("labels", &self.labels.len())
            .field("own_words_len", &self.own_words.as_ref().map(String::len))
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AgentQuestionOption, FrameBody, FrameCodec, FrameLimits, PROTOCOL_V1, WireFrame};

    fn question(text: &str, multi_select: bool, other_answer: bool) -> AgentQuestion {
        AgentQuestion {
            header: String::new(),
            question: text.into(),
            options: ["1,000 rows", "Two  spaces", "Third"]
                .map(|label| AgentQuestionOption {
                    label: label.into(),
                    description: String::new(),
                })
                .into(),
            multi_select,
            other_answer,
        }
    }

    /// One choice, several, and one without own words.
    fn asked() -> AgentQuestionRequest {
        AgentQuestionRequest {
            questions: vec![
                question("Which?", false, true),
                question("Which ones?", true, true),
                question("Sure?", false, false),
            ],
            ..AgentQuestionRequest::default()
        }
    }

    fn answer(question: &str, labels: &[&str], own_words: Option<&str>) -> AgentQuestionAnswer {
        AgentQuestionAnswer {
            question: question.into(),
            labels: labels.iter().map(|label| (*label).into()).collect(),
            own_words: own_words.map(Into::into),
        }
    }

    fn answers() -> Vec<AgentQuestionAnswer> {
        vec![
            answer("Which?", &["1,000 rows"], None),
            answer("Which ones?", &["Third", "1,000 rows"], Some("and mine")),
            answer("Sure?", &["Two  spaces"], None),
        ]
    }

    #[test]
    fn answers_are_taken_as_given_in_the_order_of_the_questions() {
        let given = answers();
        assert_eq!(asked().take_answers(given.clone()), Ok(given.clone()));
        let reversed = given.iter().rev().cloned().collect();
        assert_eq!(asked().take_answers(reversed), Ok(given));

        let mut own_words = answers();
        own_words[0] = answer("Which?", &[], Some(" mine\nalone "));
        assert_eq!(asked().take_answers(own_words.clone()), Ok(own_words));
    }

    #[test]
    fn answers_that_do_not_match_say_which_way() {
        use AnswerRefusal::*;
        let long = "x".repeat(AGENT_QUESTION_ANSWER_MAX_OWN_WORDS_BYTES + 1);
        let changed = |place: usize, changed: AgentQuestionAnswer| {
            let mut given = answers();
            given[place] = changed;
            given
        };
        for (given, refusal) in [
            (vec![], QuestionMissing),
            (answers()[..2].to_vec(), QuestionMissing),
            (
                [answers(), vec![answer("Which?", &["Third"], None)]].concat(),
                QuestionRepeated,
            ),
            (
                changed(0, answer("Which one?", &["Third"], None)),
                QuestionUnknown,
            ),
            (
                changed(0, answer("Which? ", &["Third"], None)),
                QuestionUnknown,
            ),
            (
                changed(0, answer("Which?", &["Fourth"], None)),
                LabelUnknown,
            ),
            (
                changed(0, answer("Which?", &["Two spaces"], None)),
                LabelUnknown,
            ),
            (
                changed(1, answer("Which ones?", &["Third", "Third"], None)),
                LabelRepeated,
            ),
            (
                changed(0, answer("Which?", &["Third", "1,000 rows"], None)),
                TooManyChoices,
            ),
            (
                changed(0, answer("Which?", &["Third"], Some("mine"))),
                TooManyChoices,
            ),
            (changed(1, answer("Which ones?", &[], None)), Empty),
            (
                changed(1, answer("Which ones?", &["Third"], Some(" \n"))),
                Empty,
            ),
            (
                changed(2, answer("Sure?", &[], Some("mine"))),
                OwnWordsNotOffered,
            ),
            (changed(0, answer("Which?", &[], Some(&long))), TooLarge),
        ] {
            assert_eq!(asked().take_answers(given), Err(refusal));
        }
    }

    #[test]
    fn a_wait_and_its_result_keep_their_wire_shape() {
        let codec = FrameCodec::new(FrameLimits::default());
        let sent = |request_id: &str| WireFrame {
            protocol_version: PROTOCOL_V1,
            frame_id: 2,
            body: FrameBody::AgentQuestionWait(AgentQuestionWait {
                request_id: request_id.into(),
                source_sequence: u64::MAX,
            }),
        };
        let encoded = codec.encode(&sent("wait-1")).unwrap();
        assert_eq!(
            codec.read_from(&mut encoded.as_slice()).unwrap(),
            sent("wait-1")
        );
        assert!(codec.encode(&sent("")).is_err());
        let answered = AgentQuestionWaitOutcome::Answered {
            answers: vec![
                answer("Which?", &["Third"], None),
                answer("Sure?", &[], Some("mine")),
            ],
        };
        assert_eq!(
            serde_json::to_value(&answered).unwrap(),
            serde_json::json!({"state": "answered", "answers": [
                {"question": "Which?", "labels": ["Third"]},
                {"question": "Sure?", "own_words": "mine"},
            ]})
        );
        assert_eq!(
            serde_json::to_value(AgentQuestionWaitOutcome::NotAnswered {
                reason: NoAnswerReason::TerminalInput,
            })
            .unwrap(),
            serde_json::json!({"state": "not_answered", "reason": "terminal_input"})
        );
    }

    #[test]
    fn what_a_person_answers_stays_out_of_diagnostics() {
        let shown = format!("{:?}", answers());
        assert!(
            !shown.contains("mine") && !shown.contains("rows"),
            "{shown}"
        );
    }
}
