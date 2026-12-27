//! A hook's wait for a person's answers, fenced like every other access to
//! the running provider (`terminal_replay::QuestionWait`).
use super::{ProviderEpoch, SessionHost, SessionHostError};
use crate::local_protocol::{
    AgentRuntimeStateProjection, AnswerRefusal, NoAnswerReason, SessionFence,
};
use crate::terminal_replay::{QuestionAnswers, QuestionWait, TerminalReplay};
use std::time::Instant;

impl SessionHost {
    /// See `TerminalReplay::wait_for_question_answers`.
    #[allow(clippy::type_complexity)]
    pub fn wait_for_question_answers(
        &mut self,
        expected_fence: &SessionFence,
        source_sequence: u64,
    ) -> Result<
        Result<(QuestionWait, Option<AgentRuntimeStateProjection>), NoAnswerReason>,
        SessionHostError,
    > {
        let replay = self.running_replay(expected_fence)?;
        Ok(replay.wait_for_question_answers(source_sequence, Instant::now()))
    }

    /// See `TerminalReplay::stop_question_wait`.
    pub fn stop_question_wait(
        &mut self,
        expected_fence: &SessionFence,
        id: u64,
    ) -> Result<Option<AgentRuntimeStateProjection>, SessionHostError> {
        let replay = self.running_replay(expected_fence)?;
        Ok(replay.stop_question_wait(id, Instant::now()))
    }

    /// Checked and handed over under the caller's serialized PTY writer; see
    /// `TerminalReplay::hand_over_answers`.
    pub fn hand_over_answers(
        &mut self,
        expected_fence: &SessionFence,
        given: &QuestionAnswers,
    ) -> Result<Result<Option<AgentRuntimeStateProjection>, AnswerRefusal>, SessionHostError> {
        let replay = self.running_replay(expected_fence)?;
        Ok(replay.hand_over_answers(given, Instant::now()))
    }

    fn running_replay(
        &mut self,
        expected_fence: &SessionFence,
    ) -> Result<&mut TerminalReplay, SessionHostError> {
        let ProviderEpoch::Running { replay, .. } = &mut self.current else {
            return Err(SessionHostError::SessionExited);
        };
        expected_fence
            .ensure_matches(replay.fence())
            .map_err(|_| SessionHostError::FenceMismatch)?;
        Ok(replay)
    }
}
