//! The one prompt a restarted Terminal conversation starts with when its
//! provider held scheduled prompts (`scheduled_prompts_notice`), and how it
//! reaches the new session.
//!
//! The launch never carries it: Claude takes no prompt on its command line
//! (#865), and a launch refused for its prompt would come after the source
//! had already stopped. It is sent once the target runs, as that session's
//! first prompt, through the path a spawn's brief takes. The Host writes it
//! once the provider reports that it can take input, or holds it and writes
//! it then. Sending it again is answered as held or refused, never written
//! twice. When the Host can do neither, the notice is left as a Message in
//! the session's inbox ([`crate::agent_inbox`]), which wakes the session to
//! read it, so the new session still learns which jobs carried over.

use dure_app::{
    AgentRuntimeScheduledPromptV1, OperationIdV1, RuntimeKindIdV1, WorkflowPromptDeliveryIntentV1,
    WorkflowPromptDeliveryRequestV1, WorkflowSessionGenerationV1,
};
use sha2::{Digest, Sha256};

use super::ServiceState;
use super::source_background_work::scheduled_prompts_notice;
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds};
use crate::workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START;

const INBOX_TITLE: &str = "Your cron jobs carried over to this session";

/// Tells the `session` a runtime change started which of its source's
/// `scheduled` prompts carried over. The provider runs either way, so a
/// notice that could not be sent never fails the start.
pub(crate) async fn send_successor_prompt(
    state: &ServiceState,
    scheduled: &[AgentRuntimeScheduledPromptV1],
    runtime_kind_id: &RuntimeKindIdV1,
    session: &WorkflowSessionGenerationV1,
    operation_id: &OperationIdV1,
) {
    let notice = scheduled_prompts_notice(scheduled);
    let delivery = WorkflowPromptDeliveryRequestV1 {
        runtime_kind_id: runtime_kind_id.clone(),
        delivery_idempotency_key: format!("transition-prompt:{}", operation_id.as_str()),
        session: session.clone(),
        intent: WorkflowPromptDeliveryIntentV1::FreshAgent,
        handoff: notice.clone(),
    };
    let typed = match state.workflow_prompt_deliverer.deliver(delivery).await {
        Ok(_) => return,
        Err(failure) if failure.code == WORKFLOW_PROMPT_HELD_FOR_START => return,
        Err(failure) => failure.code,
    };
    let left = AgentInbox::Session(session.clone())
        .deliver(
            state,
            InboxMessage {
                ids: inbox_message_ids(operation_id),
                title: INBOX_TITLE.into(),
                markdown: notice,
                from: None,
                hearing: Hearing::NextStep,
                chat_notice: false,
            },
        )
        .await;
    if let Err(error) = left {
        eprintln!(
            "Runtime change {} could not tell its new session {} which scheduled prompts \
             carried over: the Host answered {typed}, its inbox {}",
            operation_id.as_str(),
            session.session_id,
            error.code
        );
    }
}

/// One Message per target start, so a retried start finds it already opened.
pub(crate) fn inbox_message_ids(operation_id: &OperationIdV1) -> InboxMessageIds {
    let digest: String = Sha256::digest(operation_id.as_str().as_bytes())[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    InboxMessageIds {
        interaction_id: format!("message.transition-prompt.{digest}"),
        input_id: format!("transition-prompt-{digest}"),
    }
}
