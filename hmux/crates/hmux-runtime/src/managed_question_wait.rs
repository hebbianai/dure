//! The broker that waits, beside a provider's hook, for the person's answers
//! to the question that hook reported (#2359). It holds one connection to the
//! Host and prints what the Host says once. A hook killed at its time limit
//! can not stop it, so it ends with the process that started it.
//!
//! Claude's hook replaces itself with this broker once its report is taken,
//! so one process waits for each question: Claude started it, and reads what
//! it prints.
use dure_provider_hooks::native_question::{
    claude_answerable_question, claude_question_answer_output,
};
use hmux_client::{
    ClientError, HOST_START_TIMEOUT, LocalSession, LocalSessionCatalog, ManagedAttachRequest,
    prepare_managed_attach_receipt_before,
};
use hmux_host::local_protocol::AgentQuestionWaitOutcome;
use hmux_runtime_contract::{
    ManagedQuestionWaitRequest, ManagedQuestionWaitResponse, read_managed_question_wait_request,
    write_managed_question_wait_response,
};
use std::io::{self, Write};
use std::time::{Duration, Instant};

/// Between two attempts at a Host that did not answer.
const RETRY_PAUSE: Duration = Duration::from_millis(200);
const REQUEST_INVALID: &str = "hmux_managed_attach_request_invalid";

pub(crate) fn broker() -> crate::Result<()> {
    // Without a parent to follow, this could outlive its hook: no wait then.
    hmux_local_platform::parent_process::exit_with()?;
    let request = read_managed_question_wait_request(&mut io::stdin());
    if let Some(event) = request.as_ref().ok().and_then(|request| request.event()) {
        let event = event.as_object().cloned().unwrap_or_default();
        return wait_as_claude_hook(request?, &event);
    }
    let response = request
        .map_err(|error| refused(REQUEST_INVALID, error))
        .and_then(|request| wait(request).map_err(|error| refused(error.code(), &error)))
        .map_or_else(|refused| refused, ManagedQuestionWaitResponse::Completed);
    write_managed_question_wait_response(&mut io::stdout(), &response)?;
    Ok(())
}

/// Prints the output of the Claude hook that reported `event`: the person's
/// answers, or nothing, which leaves the question open in the terminal. That
/// no answers came is no failure of the hook, so only a code says why.
fn wait_as_claude_hook(
    request: ManagedQuestionWaitRequest,
    event: &serde_json::Map<String, serde_json::Value>,
) -> crate::Result<()> {
    if claude_answerable_question(event).is_none() {
        return Ok(());
    }
    match wait(request) {
        Ok(outcome) => {
            if let Some(output) = claude_hook_output(event, outcome) {
                // A Claude that reads no more is gone.
                let mut stdout = io::stdout().lock();
                let _ = writeln!(stdout, "{output}").and_then(|()| stdout.flush());
            }
        }
        Err(error) => eprintln!("{}", error.code()),
    }
    Ok(())
}

fn claude_hook_output(
    event: &serde_json::Map<String, serde_json::Value>,
    outcome: AgentQuestionWaitOutcome,
) -> Option<serde_json::Value> {
    match outcome {
        AgentQuestionWaitOutcome::Answered { answers } => {
            claude_question_answer_output(event, answers)
        }
        AgentQuestionWaitOutcome::NotAnswered { .. } => None,
    }
}

fn refused(code: &str, error: impl ToString) -> ManagedQuestionWaitResponse {
    ManagedQuestionWaitResponse::Refused {
        code: code.to_owned(),
        message: error.to_string(),
    }
}

fn wait(request: ManagedQuestionWaitRequest) -> Result<AgentQuestionWaitOutcome, ClientError> {
    let (fence, source_sequence) = request.into_parts();
    let catalog = LocalSessionCatalog::from_environment()?;
    let attach =
        ManagedAttachRequest::new(&fence.session_id, &fence.workspace_id).map_err(|error| {
            ClientError::Transport {
                code: REQUEST_INVALID,
                message: error.to_string(),
            }
        })?;
    let deadline = Instant::now() + HOST_START_TIMEOUT;
    loop {
        // A grant opens one connection, so every attempt gets its own.
        let receipt = prepare_managed_attach_receipt_before(&catalog, &attach, deadline);
        let waited = receipt.and_then(|receipt| {
            let session = LocalSession::from_manifest(receipt.manifest().clone())?;
            if !session.descriptor().matches_fence(&fence) {
                return Err(ClientError::Transport {
                    code: "hmux_agent_state_report_source_mismatch",
                    message: "the managed session generation that took the report is gone".into(),
                });
            }
            let proof = receipt.authorization_proof_reference().to_owned();
            session.wait_for_question_answers(source_sequence, Some(proof))
        });
        match waited {
            // A busy Host never saw this wait: a wait it holds is silent
            // until it ends.
            Err(error) if error.host_did_not_answer() && Instant::now() < deadline => {
                std::thread::sleep(RETRY_PAUSE);
            }
            waited => return waited,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hmux_host::local_protocol::{AgentQuestionAnswer, NoAnswerReason};

    /// What Claude reads is leave to go on, so nothing but a question's own
    /// answers may get a word out of its hook.
    #[test]
    fn a_claude_hook_allows_an_answered_question_and_nothing_else() {
        let event = |tool: &str| {
            let event = serde_json::json!({
                "hook_event_name": "PermissionRequest",
                "tool_name": tool,
                "tool_input": { "questions": [{
                    "question": "Which?",
                    "options": [{ "label": "One" }, { "label": "Two" }],
                }] },
            });
            event.as_object().unwrap().clone()
        };
        let answered = |labels: &[&str]| AgentQuestionWaitOutcome::Answered {
            answers: labels
                .iter()
                .map(|label| AgentQuestionAnswer {
                    question: "Which?".into(),
                    labels: vec![(*label).into()],
                    own_words: None,
                })
                .collect(),
        };
        let question = event("AskUserQuestion");
        let output = claude_hook_output(&question, answered(&["Two"])).unwrap();
        let decision = &output["hookSpecificOutput"]["decision"];
        assert_eq!(decision["behavior"], "allow");
        assert_eq!(decision["updatedInput"]["answers"]["Which?"], "Two");

        assert_eq!(claude_hook_output(&event("Bash"), answered(&["Two"])), None);
        assert_eq!(claude_hook_output(&question, answered(&[])), None);
        let reason = NoAnswerReason::TerminalInput;
        let not_answered = AgentQuestionWaitOutcome::NotAnswered { reason };
        assert_eq!(claude_hook_output(&question, not_answered), None);
    }
}
