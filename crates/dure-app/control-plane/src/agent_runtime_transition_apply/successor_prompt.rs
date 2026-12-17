//! The one prompt a restarted Terminal conversation starts with when its
//! provider held scheduled prompts (`scheduled_prompts_notice`), and how it
//! reaches the new session.
//!
//! The launch never carries it: Claude takes no prompt on its command line
//! (#865), and a launch refused for its prompt would come after the source
//! had already stopped (#2431). It is sent once, right after the change
//! commits, as the new session's first prompt, through the path a spawn's
//! brief takes. The Host writes it once the provider reports that it can
//! take input, or holds it and writes it then. When the Host certainly wrote
//! nothing and holds nothing, the notice is left as a Message in the
//! session's inbox ([`crate::agent_inbox`]), which wakes the session to read
//! it. The commit moved the Agent's inbox to that session, so the Message
//! reaches it.

use dure_app::{
    AgentRuntimeBindingAuthorityV1, AgentRuntimeScheduledPromptV1, AgentRuntimeTransitionRecordV1,
    OperationIdV1, RuntimeKindIdV1, WorkflowPromptDeliveryIntentV1,
    WorkflowPromptDeliveryRequestV1, WorkflowSessionGenerationV1,
};
use sha2::{Digest, Sha256};

use super::ServiceState;
use super::native::target_attempt_operation_id;
use super::source_background_work::scheduled_prompts_notice;
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds};
use crate::workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START;

const INBOX_TITLE: &str = "Your cron jobs carried over to this session";

/// Tells the Terminal session that `committed` started which of its source's
/// scheduled prompts carried over; nothing when the source held none.
pub(super) async fn tell_committed_target(
    state: &ServiceState,
    committed: &AgentRuntimeTransitionRecordV1,
) {
    let (Some(scheduled), Some(AgentRuntimeBindingAuthorityV1::NativeCli { authority })) = (
        committed.intent.pending_scheduled_prompts.as_deref(),
        committed.target_authority.as_ref(),
    ) else {
        return;
    };
    send_successor_prompt(
        state,
        scheduled,
        &authority.binding.runtime_kind_id,
        &WorkflowSessionGenerationV1::from_checkpoint_authority(
            authority,
            &committed.intent.source.provider_id,
        ),
        target_attempt_operation_id(committed),
    )
    .await;
}

/// Sends the notice of `scheduled` to `session` as its first prompt, or
/// leaves it in the session's inbox. The provider runs either way, so a
/// notice that could not be sent never undoes the change; the backend's log
/// says so.
async fn send_successor_prompt(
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
    let host = match state.workflow_prompt_deliverer.deliver(delivery).await {
        Ok(_) => return,
        Err(failure) if failure.code == WORKFLOW_PROMPT_HELD_FOR_START => return,
        Err(failure) => failure,
    };
    // A notice that may have reached the provider is not repeated as a
    // Message, which would say it twice.
    let inbox = if host.may_have_written {
        "not_sent".to_owned()
    } else {
        match AgentInbox::Session(session.clone())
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
            .await
        {
            Ok(()) => return,
            Err(error) => error.code,
        }
    };
    eprintln!(
        "Runtime change {} could not tell its new session {} which scheduled prompts carried \
         over: the Host answered {}, its inbox {inbox}",
        operation_id.as_str(),
        session.session_id,
        host.code,
    );
}

/// One Message per target start, so a retried send finds it already opened.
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
