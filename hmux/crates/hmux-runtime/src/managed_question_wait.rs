//! The broker that waits, beside a provider's hook, for the person's answers
//! to the question that hook reported (#2359). It holds one connection to the
//! Host and prints what the Host says once. A hook killed at its time limit
//! can not stop it, so it ends with the process that started it.
mod parent_process;

use hmux_client::{
    ClientError, HOST_START_TIMEOUT, LocalSession, LocalSessionCatalog, ManagedAttachRequest,
    prepare_managed_attach_receipt,
};
use hmux_host::local_protocol::AgentQuestionWaitOutcome;
use hmux_runtime_contract::{
    ManagedQuestionWaitRequest, ManagedQuestionWaitResponse, read_managed_question_wait_request,
    write_managed_question_wait_response,
};
use std::io;
use std::time::{Duration, Instant};

/// Between two attempts at a Host that did not answer.
const RETRY_PAUSE: Duration = Duration::from_millis(200);
const REQUEST_INVALID: &str = "hmux_managed_attach_request_invalid";

pub(crate) fn broker() -> crate::Result<()> {
    // Without a parent to follow, this could outlive its hook: no wait then.
    parent_process::exit_with()?;
    let response = read_managed_question_wait_request(&mut io::stdin())
        .map_err(|error| refused(REQUEST_INVALID, error))
        .and_then(|request| wait(request).map_err(|error| refused(error.code(), &error)))
        .map_or_else(|refused| refused, ManagedQuestionWaitResponse::Completed);
    write_managed_question_wait_response(&mut io::stdout(), &response)?;
    Ok(())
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
        let receipt = prepare_managed_attach_receipt(&catalog, &attach);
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
