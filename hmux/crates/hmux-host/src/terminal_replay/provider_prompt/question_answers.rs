//! A person's answers to a reported question, handed to the provider's hook
//! that reported it and waits for them (#2359).
//!
//! The hook names the report it delivered, and the Host already follows the
//! prompt of that report: whether its question waits for its dialog, is the
//! raised attention, or is over. So nothing here is a second record of what
//! was asked, only of who waits for it:
//! - at most one hook waits, for one report's question. It may come before
//!   the question is raised, as a report can overtake its dialog, and is then
//!   bound to the attention that question is raised as;
//! - answers go to it under the rule that guards an answer by keys: that
//!   attention is current and no key reached the terminal since it was raised
//!   (`attention_unanswered`). The caller holds the lock that serializes
//!   input, so no answer can follow a key;
//! - the first key, the question's end or another attention releases it
//!   without answers. So does dropping this, as the session ends;
//! - once answers were handed over, the question takes no others and no key
//!   from outside the terminal. Whether the provider took them shows only as
//!   the question ends.
use super::{PromptEpisode, ProviderPrompt, ReportedPrompt};
use crate::local_protocol::{
    AgentQuestionAnswer, AgentQuestionRequest, AgentQuestionWaitOutcome, AgentRuntimeAttention,
    AgentRuntimeLifecycle, AgentRuntimeStateProjection, AnswerRefusal, NoAnswerReason,
};
use crate::terminal_replay::TerminalReplay;
use std::sync::mpsc;
use std::time::Instant;

/// The person's answers to a question, from outside the terminal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QuestionAnswers {
    /// The attention they read.
    pub expected_attention_id: String,
    pub answers: Vec<AgentQuestionAnswer>,
    /// Keys came in the same message, which refuses both.
    pub with_keys: bool,
}

/// A hook's wait for the answers to its question. What it comes to arrives
/// once; a closed channel means that the session ended.
#[derive(Debug)]
pub struct QuestionWait {
    pub id: u64,
    pub outcome: mpsc::Receiver<AgentQuestionWaitOutcome>,
}

/// Who waits for answers, and which question got them.
#[derive(Debug, Default)]
pub(in crate::terminal_replay) struct QuestionAnswering {
    waiter: Option<Waiter>,
    /// The attention whose question was answered last. Attention identities
    /// are not used again, so an old one matches nothing.
    handed_over: Option<String>,
    last_wait: u64,
}

#[derive(Debug)]
pub(super) struct Waiter {
    id: u64,
    /// The report that asked its question.
    source_sequence: u64,
    /// The attention that question is raised as, once it is.
    attention_id: Option<String>,
    outcome: mpsc::Sender<AgentQuestionWaitOutcome>,
}

impl QuestionAnswering {
    /// Whether answers to the attention `id` names were handed over.
    fn answered(&self, id: &str) -> bool {
        self.handed_over.as_deref() == Some(id)
    }

    /// Takes out the hook that waits for `prompt`, for `take_back`, while the
    /// prompt before it ends.
    pub(super) fn set_aside(&mut self, prompt: &ReportedPrompt) -> Option<Waiter> {
        self.waiter
            .take_if(|waiter| prompt.source_sequence == Some(waiter.source_sequence))
    }

    pub(super) fn take_back(&mut self, hook: Option<Waiter>) {
        if hook.is_some() {
            self.waiter = hook;
        }
    }

    /// Releases the hook that waits, if any, without answers.
    fn release(&mut self, reason: NoAnswerReason) {
        if let Some(waiter) = self.waiter.take() {
            // A hook that left needs no reason.
            let _ = waiter
                .outcome
                .send(AgentQuestionWaitOutcome::NotAnswered { reason });
        }
    }
}

impl ProviderPrompt {
    /// Whether the raised prompt is the one reported in event `sequence`.
    fn raises(&self, sequence: u64) -> bool {
        match &self.episode {
            PromptEpisode::Open {
                prompt: Some(prompt),
                ..
            } => prompt.source_sequence == Some(sequence),
            // Nothing says the program shows it.
            PromptEpisode::Open { prompt: None, .. } => self.unshown_sequence == Some(sequence),
            PromptEpisode::Closed | PromptEpisode::Left => false,
        }
    }

    /// Whether the question reported in event `sequence` waits for its dialog.
    fn waits_to_ask(&self, sequence: u64) -> bool {
        self.waiting.iter().any(|waiting| {
            waiting.prompt.source_sequence == Some(sequence)
                && waiting.prompt.attention == AgentRuntimeAttention::InputRequired
        })
    }
}

impl TerminalReplay {
    /// The question reported in event `sequence`, if it is the raised
    /// attention, and that attention's identity.
    fn raised_question(&self, sequence: u64) -> Option<(&str, &AgentQuestionRequest)> {
        let state = self.reported_prompt()?;
        let request = state.question_request.as_deref()?;
        let attention_id = state.attention_id.as_deref()?;
        self.provider_prompt
            .raises(sequence)
            .then_some((attention_id, request))
    }

    /// Whether the raised attention may be answered already: by a key that
    /// reached the terminal since it was raised, or by answers handed over.
    pub(in crate::terminal_replay) fn raised_attention_answered(&self) -> bool {
        self.keys_since_raised.any()
            || self
                .raised_attention_id()
                .is_some_and(|raised| self.question_answering.answered(raised))
    }

    /// Whether the attention `expected` names is the current one and nothing
    /// may have answered it: the rule for every answer from outside the
    /// terminal, by keys or to a waiting hook.
    pub(in crate::terminal_replay) fn attention_unanswered(&self, expected: &str) -> bool {
        !self.raised_attention_answered()
            && self.agent_runtime_state.as_ref().is_some_and(|state| {
                state.lifecycle == AgentRuntimeLifecycle::Running
                    && state.attention != AgentRuntimeAttention::None
                    && state.attention_id.as_deref() == Some(expected)
            })
    }

    /// Whether the raised question takes answers for the hook that reported
    /// it (`AgentQuestionRequest::takes_answers`).
    pub(in crate::terminal_replay) fn question_takes_answers(&self) -> bool {
        self.question_answering
            .waiter
            .as_ref()
            .is_some_and(|waiter| {
                self.raised_question(waiter.source_sequence)
                    .is_some_and(|(raised, _)| {
                        waiter.attention_id.as_deref().is_none_or(|id| id == raised)
                            && self.attention_unanswered(raised)
                    })
            })
    }

    /// Follows what the question a hook waits for has come to: binds the
    /// hook to the attention it is raised as, and releases it once a key was
    /// typed or the question is over. The projection that says so goes with
    /// the next one published.
    pub(in crate::terminal_replay) fn follow_question_wait(&mut self) {
        let Some(waiter) = &self.question_answering.waiter else {
            return;
        };
        let sequence = waiter.source_sequence;
        let raised = self.raised_question(sequence).map(|(id, _)| id.to_owned());
        let over = match (&waiter.attention_id, &raised) {
            (Some(bound), Some(raised)) if bound != raised => Some(NoAnswerReason::QuestionClosed),
            (_, Some(_)) => self
                .keys_since_raised
                .any()
                .then_some(NoAnswerReason::TerminalInput),
            (None, None) if self.provider_prompt.waits_to_ask(sequence) => None,
            (_, None) => Some(NoAnswerReason::QuestionClosed),
        };
        if let Some(reason) = over {
            self.question_answering.release(reason);
        } else if let Some(waiter) = &mut self.question_answering.waiter {
            waiter.attention_id = raised;
        }
    }

    /// The hook that reported event `source_sequence` waits for the answers
    /// to the question it asked. Returns the projection to publish when the
    /// question takes answers now.
    pub fn wait_for_question_answers(
        &mut self,
        source_sequence: u64,
        now: Instant,
    ) -> Result<(QuestionWait, Option<AgentRuntimeStateProjection>), NoAnswerReason> {
        self.follow_question_wait();
        match self.raised_question(source_sequence) {
            Some((raised, _)) if self.question_answering.answered(raised) => {
                return Err(NoAnswerReason::AlreadyAnswered);
            }
            Some(_) if self.keys_since_raised.any() => return Err(NoAnswerReason::TerminalInput),
            None if !self.provider_prompt.waits_to_ask(source_sequence) => {
                return Err(NoAnswerReason::QuestionNotOpen);
            }
            _ if self.question_answering.waiter.is_some() => {
                return Err(NoAnswerReason::AlreadyWaiting);
            }
            _ => {}
        }
        let (sender, outcome) = mpsc::channel();
        let answering = &mut self.question_answering;
        answering.last_wait += 1;
        let id = answering.last_wait;
        answering.waiter = Some(Waiter {
            id,
            source_sequence,
            attention_id: None,
            outcome: sender,
        });
        Ok((
            QuestionWait { id, outcome },
            self.published_wait_change(now),
        ))
    }

    /// The hook of wait `id` is gone. Returns the projection to publish when
    /// its question takes no answers any more.
    pub fn stop_question_wait(
        &mut self,
        id: u64,
        now: Instant,
    ) -> Option<AgentRuntimeStateProjection> {
        self.question_answering
            .waiter
            .take_if(|waiter| waiter.id == id)?;
        self.published_wait_change(now)
    }

    /// Hands `given` to the waiting hook, once they match what was asked, or
    /// says why nothing reached it. The caller holds the lock that serializes
    /// input. Returns the projection to publish.
    pub fn hand_over_answers(
        &mut self,
        given: &QuestionAnswers,
        now: Instant,
    ) -> Result<Option<AgentRuntimeStateProjection>, AnswerRefusal> {
        let expected = given.expected_attention_id.as_str();
        if given.with_keys {
            return Err(AnswerRefusal::WithKeys);
        }
        if self.question_answering.answered(expected) {
            return Err(AnswerRefusal::AlreadyAnswered);
        }
        if !self.attention_unanswered(expected) {
            return Err(AnswerRefusal::AttentionChanged);
        }
        self.follow_question_wait();
        let waiter = self.question_answering.waiter.as_ref();
        let (_, asked) = waiter
            .and_then(|waiter| self.raised_question(waiter.source_sequence))
            .ok_or(AnswerRefusal::NotTaken)?;
        let answers = asked.take_answers(given.answers.clone())?;
        self.question_answering
            .waiter
            .take()
            .and_then(|waiter| {
                let answered = AgentQuestionWaitOutcome::Answered { answers };
                waiter.outcome.send(answered).ok()
            })
            // Its hook left a moment ago.
            .ok_or(AnswerRefusal::NotTaken)?;
        self.question_answering.handed_over = Some(expected.to_owned());
        Ok(self.published_wait_change(now))
    }

    /// What a wait that began or ended changes for the readers of its
    /// question. The wait stands even where that can not be published.
    fn published_wait_change(&mut self, now: Instant) -> Option<AgentRuntimeStateProjection> {
        self.republish_presentation(now).ok().flatten()
    }
}
