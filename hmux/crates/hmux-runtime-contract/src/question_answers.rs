//! A person's answers to an agent's question, from the surface that sends
//! them to the hook that waits for them (#2359).
use crate::{
    ClaudeHookObservation, RuntimeContractError, TERMINAL_ATTENTION_RESPONSE_INPUT_CAPABILITY,
    read_json_frame, validate_identifier, writable_surface_permits, write_json_frame,
};
use hmux_session_protocol::{AgentQuestionWaitOutcome, SessionFence};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

/// Lets a writable structured surface answer a pending question with an
/// attention response that carries the person's answers in place of keys,
/// while the question says that it takes them
/// (`AgentQuestionRequest::takes_answers`). Records use the base minor.
pub const TERMINAL_ATTENTION_ANSWERS_INPUT_CAPABILITY: &str = "terminal_attention_answers_input_v1";

/// What an attention response may carry on one writable attachment, as the
/// capabilities it selected grant it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AttentionResponseInput {
    /// Keys, written to the terminal.
    pub keys: bool,
    /// Answers, handed to the hook that waits for them.
    pub answers: bool,
}

impl AttentionResponseInput {
    #[must_use]
    pub fn selected(selected_capabilities: &[String]) -> Self {
        let permits = |capability| writable_surface_permits(selected_capabilities, capability);
        Self {
            keys: permits(TERMINAL_ATTENTION_RESPONSE_INPUT_CAPABILITY),
            answers: permits(TERMINAL_ATTENTION_ANSWERS_INPUT_CAPABILITY),
        }
    }
}

/// Waits, beside a provider's hook, for the person's answers to the question
/// that hook reported with `MANAGED_AGENT_STATE_REPORT_BROKER_SUBCOMMAND`.
/// It reads one [`ManagedQuestionWaitRequest`] and writes one
/// [`ManagedQuestionWaitResponse`] once the Host has the answers or there
/// will be none. A request with a Claude hook event is the hook itself, which
/// goes on as this broker: it writes what that hook prints for Claude, and
/// nothing when there are no answers. It ends without a word when the process
/// that started it is gone.
pub const MANAGED_QUESTION_WAIT_BROKER_SUBCOMMAND: &str = "internal-hmux-managed-question-wait";
const MANAGED_QUESTION_WAIT_SCHEMA: &str = "hmux-managed-question-wait-v1";

/// Names the report whose question the hook waits for: the generation it was
/// delivered to and its place among that generation's events.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedQuestionWaitRequest {
    schema: String,
    expected_fence: SessionFence,
    #[serde(with = "hmux_session_protocol::json_u64")]
    source_sequence: u64,
    /// The Claude hook event of that report, as Claude gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    event: Option<serde_json::Value>,
}

impl ManagedQuestionWaitRequest {
    pub fn new(
        expected_fence: SessionFence,
        source_sequence: u64,
    ) -> Result<Self, RuntimeContractError> {
        let request = Self {
            schema: MANAGED_QUESTION_WAIT_SCHEMA.into(),
            expected_fence,
            source_sequence,
            event: None,
        };
        request.validate()?;
        Ok(request)
    }

    /// The wait of the Claude hook that reported `hook`.
    pub fn claude_hook(
        expected_fence: SessionFence,
        hook: ClaudeHookObservation,
    ) -> Result<Self, RuntimeContractError> {
        let request = Self::new(expected_fence, hook.source_sequence)?;
        Ok(Self {
            event: Some(hook.event),
            ..request
        })
    }

    #[must_use]
    pub fn event(&self) -> Option<&serde_json::Value> {
        self.event.as_ref()
    }

    #[must_use]
    pub fn into_parts(self) -> (SessionFence, u64) {
        (self.expected_fence, self.source_sequence)
    }

    fn validate(&self) -> Result<(), RuntimeContractError> {
        if self.schema != MANAGED_QUESTION_WAIT_SCHEMA {
            return Err(RuntimeContractError::new(
                "managed question wait has an unsupported schema",
            ));
        }
        let fence = &self.expected_fence;
        for (name, value) in [
            ("managed question wait session id", &fence.session_id),
            ("managed question wait workspace id", &fence.workspace_id),
            ("managed question wait runner", &fence.runner_principal),
            ("managed question wait instance", &fence.runner_instance),
            ("managed question wait host", &fence.host_instance_id),
            ("managed question wait epoch", &fence.terminal_epoch),
        ] {
            validate_identifier(value, name)?;
        }
        if fence.channel_epoch == 0 || self.source_sequence == 0 {
            return Err(RuntimeContractError::new(
                "managed question wait names no report",
            ));
        }
        Ok(())
    }
}

/// What the wait came to.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "state", content = "payload", rename_all = "snake_case")]
pub enum ManagedQuestionWaitResponse {
    /// The Host's word: the answers, or that there will be none.
    Completed(AgentQuestionWaitOutcome),
    /// The Host could not be waited on, or was gone before its word came, so
    /// there will be no answers either: an older Host, another generation, an
    /// invalid request.
    Refused { code: String, message: String },
}

pub fn read_managed_question_wait_request(
    reader: &mut impl Read,
) -> Result<ManagedQuestionWaitRequest, RuntimeContractError> {
    let request: ManagedQuestionWaitRequest = read_json_frame(reader)?;
    request.validate()?;
    Ok(request)
}

pub fn write_managed_question_wait_response(
    writer: &mut impl Write,
    response: &ManagedQuestionWaitResponse,
) -> Result<(), RuntimeContractError> {
    write_json_frame(writer, response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        TERMINAL_INPUT_INTENT_CAPABILITY, TERMINAL_STATE_BINARY_CAPABILITY,
        TERMINAL_VIEWPORT_PROJECTION_CAPABILITY, terminal_capability_request_is_consistent,
        terminal_capability_requires_input,
    };
    use hmux_session_protocol::{AgentQuestionAnswer, NoAnswerReason};

    fn fence() -> SessionFence {
        SessionFence {
            session_id: "session-1".into(),
            workspace_id: "workspace-1".into(),
            runner_principal: "runner".into(),
            runner_instance: "runner-1".into(),
            channel_epoch: 1,
            host_instance_id: "host-1".into(),
            terminal_epoch: "epoch-1".into(),
        }
    }

    #[test]
    fn answers_need_their_own_grant_on_a_complete_writable_surface() {
        let surface = [
            TERMINAL_STATE_BINARY_CAPABILITY,
            TERMINAL_VIEWPORT_PROJECTION_CAPABILITY,
            TERMINAL_INPUT_INTENT_CAPABILITY,
        ]
        .map(str::to_string);
        let with = |capabilities: &[&str]| {
            let extra = capabilities.iter().map(|capability| (*capability).into());
            surface.iter().cloned().chain(extra).collect::<Vec<_>>()
        };
        let keys = with(&[TERMINAL_ATTENTION_RESPONSE_INPUT_CAPABILITY]);
        assert_eq!(
            AttentionResponseInput::selected(&keys),
            AttentionResponseInput {
                keys: true,
                answers: false
            }
        );
        let answers = with(&[TERMINAL_ATTENTION_ANSWERS_INPUT_CAPABILITY]);
        assert!(terminal_capability_request_is_consistent(&answers));
        assert!(AttentionResponseInput::selected(&answers).answers);
        for missing in 0..answers.len() {
            let mut incomplete = answers.clone();
            incomplete.remove(missing);
            assert!(!AttentionResponseInput::selected(&incomplete).answers);
        }
        assert!(!terminal_capability_request_is_consistent(&answers[3..]));
        assert!(terminal_capability_requires_input(
            TERMINAL_ATTENTION_ANSWERS_INPUT_CAPABILITY
        ));
    }

    #[test]
    fn a_wait_names_one_report_of_one_generation() {
        let request = ManagedQuestionWaitRequest::new(fence(), 7).unwrap();
        let mut frame = Vec::new();
        write_json_frame(&mut frame, &request).unwrap();
        let read = read_managed_question_wait_request(&mut frame.as_slice()).unwrap();
        assert_eq!(read.into_parts(), (fence(), 7));

        assert!(ManagedQuestionWaitRequest::new(fence(), 0).is_err());
        let mut nameless = fence();
        nameless.terminal_epoch.clear();
        assert!(ManagedQuestionWaitRequest::new(nameless, 7).is_err());
        let mut newer = serde_json::to_value(&request).unwrap();
        newer["schema"] = "hmux-managed-question-wait-v2".into();
        let mut frame = Vec::new();
        write_json_frame(&mut frame, &newer).unwrap();
        assert!(read_managed_question_wait_request(&mut frame.as_slice()).is_err());
    }

    /// The script hook writes this shape itself, from the report it sent.
    #[test]
    fn a_claude_hooks_wait_carries_the_event_it_reported() {
        let hook = ClaudeHookObservation {
            event: serde_json::json!({ "tool_name": "AskUserQuestion" }),
            source_sequence: 7,
        };
        let request = ManagedQuestionWaitRequest::claude_hook(fence(), hook.clone()).unwrap();
        let mut shape = serde_json::json!({
            "schema": "hmux-managed-question-wait-v1",
            "expectedFence": fence(),
        });
        let reported = serde_json::to_value(&hook).unwrap();
        shape
            .as_object_mut()
            .unwrap()
            .extend(reported.as_object().unwrap().clone());
        assert_eq!(serde_json::to_value(&request).unwrap(), shape);
        let mut frame = Vec::new();
        write_json_frame(&mut frame, &shape).unwrap();
        let read = read_managed_question_wait_request(&mut frame.as_slice()).unwrap();
        assert_eq!(read.event(), Some(&hook.event));
        assert_eq!(read, request);
    }

    #[test]
    fn a_response_is_the_answers_or_why_there_are_none() {
        let written = |response: ManagedQuestionWaitResponse| {
            let mut frame = Vec::new();
            write_managed_question_wait_response(&mut frame, &response).unwrap();
            read_json_frame::<serde_json::Value>(&mut frame.as_slice()).unwrap()
        };
        let answers = vec![AgentQuestionAnswer {
            question: "Which?".into(),
            labels: vec!["SQLite".into()],
            own_words: None,
        }];
        assert_eq!(
            written(ManagedQuestionWaitResponse::Completed(
                AgentQuestionWaitOutcome::Answered { answers }
            )),
            serde_json::json!({ "state": "completed", "payload": {
                "state": "answered",
                "answers": [{ "question": "Which?", "labels": ["SQLite"] }],
            }})
        );
        assert_eq!(
            written(ManagedQuestionWaitResponse::Completed(
                AgentQuestionWaitOutcome::NotAnswered {
                    reason: NoAnswerReason::TerminalInput
                }
            )),
            serde_json::json!({ "state": "completed", "payload": {
                "state": "not_answered",
                "reason": "terminal_input",
            }})
        );
        assert_eq!(
            written(ManagedQuestionWaitResponse::Refused {
                code: "hmux_missing_capability".into(),
                message: "older Host".into(),
            }),
            serde_json::json!({ "state": "refused", "payload": {
                "code": "hmux_missing_capability",
                "message": "older Host",
            }})
        );
    }
}
