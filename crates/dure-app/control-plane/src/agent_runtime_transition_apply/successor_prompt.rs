//! What a restarted conversation is told first when its change recorded
//! something the new session must know: that its account had stopped its
//! turn, which it continues on the new one (`continues_turn_stopped_by`,
//! #2790), or which of its provider's scheduled prompts carried over
//! (`scheduled_prompts_notice`). It also says how that reaches the new
//! session. A move automatic recovery made is not told to continue here:
//! recovery's own prompt does that once the target is ready
//! ([`crate::agent_recovery`]).
//!
//! A Chat takes it as Dure's own input, as it takes a child's result: queued
//! input its conversation starts a turn with once its new runtime is idle.
//!
//! A terminal launch never carries it: Claude takes no prompt on its command
//! line (#865), and a launch refused for its prompt would come after the
//! source had already stopped (#2431). It is sent once, right after the
//! change commits, as the new session's first prompt, through the path a
//! spawn's brief takes. The Host writes it once the provider reports that it
//! can take input, or holds it and writes it then. When the Host certainly
//! wrote nothing and holds nothing, the notice is left as a Message in the
//! session's inbox ([`crate::agent_inbox`]), which wakes the session to read
//! it. The commit moved the Agent's inbox to that session, so the Message
//! reaches it.

use dure_app::{
    AgentRecoveryStore as _, AgentRuntimeBindingAuthorityV1, AgentRuntimeTransitionIntentV1,
    AgentRuntimeTransitionRecordV1, AgentTurnFailureReasonV1, OperationIdV1, RuntimeKindIdV1,
    WorkflowPromptDeliveryIntentV1, WorkflowPromptDeliveryRequestV1, WorkflowSessionGenerationV1,
};
use sha2::{Digest, Sha256};

use super::ServiceState;
use super::native::target_attempt_operation_id;
use super::source_background_work::scheduled_prompts_notice;
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds};
use crate::agent_recovery::ACCOUNT_MOVE_ENDED;
use crate::workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START;

/// What the new session or Chat is told: one prompt, or one Message.
struct SuccessorNotice {
    /// The Message's title, should a terminal's Host take no prompt; a Chat
    /// takes the text alone.
    title: &'static str,
    text: String,
}

/// The notice of everything `intent` recorded for its target, in this
/// order, under the title of the first; none when it recorded nothing. The
/// stopped turn is left out when `recovery_continues` it.
fn successor_notice(
    intent: &AgentRuntimeTransitionIntentV1,
    recovery_continues: bool,
) -> Option<SuccessorNotice> {
    let stopped_turn = intent
        .continues_turn_stopped_by
        .filter(|_| !recovery_continues);
    let parts = [
        stopped_turn.map(|reason| {
            (
                "Continue the turn your previous account stopped",
                stopped_turn_notice(reason),
            )
        }),
        intent.pending_scheduled_prompts.as_deref().map(|prompts| {
            (
                "Your cron jobs carried over to this session",
                scheduled_prompts_notice(prompts),
            )
        }),
    ];
    let mut parts = parts.into_iter().flatten().peekable();
    let (title, _) = parts.peek()?;
    Some(SuccessorNotice {
        title,
        text: parts.map(|(_, text)| text).collect::<Vec<_>>().join("\n\n"),
    })
}

/// Why the source's turn had stopped and that it goes on here, with what
/// the move ended, in the words of automatic recovery's own moves.
fn stopped_turn_notice(reason: AgentTurnFailureReasonV1) -> String {
    format!(
        "{} Dure moved this conversation to another account, as requested; continue where you \
        left off. {ACCOUNT_MOVE_ENDED}",
        dure_app::turn_stopped_by(reason.account_recovery_cause()),
    )
}

/// Tells the session or Chat that `committed` started what its change
/// recorded for it; nothing when it recorded nothing.
pub(super) async fn tell_committed_target(
    state: &ServiceState,
    committed: &AgentRuntimeTransitionRecordV1,
) {
    let recovery_continues = committed.intent.continues_turn_stopped_by.is_some()
        && recovery_continues(state, &committed.intent).await;
    let (Some(notice), Some(target)) = (
        successor_notice(&committed.intent, recovery_continues),
        committed.target_authority.as_ref(),
    ) else {
        return;
    };
    let operation_id = target_attempt_operation_id(committed);
    match target {
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
            send_successor_prompt(
                state,
                notice,
                &authority.binding.runtime_kind_id,
                &WorkflowSessionGenerationV1::from_checkpoint_authority(
                    authority,
                    &committed.intent.source.provider_id,
                ),
                operation_id,
            )
            .await;
        }
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            let title = notice.title;
            if let Err(error) = AgentInbox::Conversation(binding.clone())
                .deliver(state, inbox_message(notice, operation_id))
                .await
            {
                eprintln!(
                    "Runtime change {} could not tell its new conversation {} \"{title}\": {}",
                    operation_id.as_str(),
                    binding.interaction_session_id.as_str(),
                    error.code,
                );
            }
        }
    }
}

/// Whether an automatic-recovery attempt that has not stopped made the move
/// `intent` records: that attempt sends its own continuation once the target
/// is ready. A stopped one sends nothing more, so the commit tells the
/// session. A store that cannot say counts as yes: recovery keeps its own
/// prompt's delivery, and the turn is better continued once than twice.
async fn recovery_continues(state: &ServiceState, intent: &AgentRuntimeTransitionIntentV1) -> bool {
    match state
        .store
        .agent_recovery_attempts(&intent.source.agent_id)
        .await
    {
        Ok(attempts) => attempts.iter().any(|attempt| {
            attempt.stopped().is_none() && attempt.owns_runtime_operation(&intent.operation_id)
        }),
        Err(error) => {
            eprintln!(
                "Runtime change {} does not tell its new session to continue its stopped turn: \
                 the store could not say whether automatic recovery made it ({error})",
                intent.operation_id.as_str()
            );
            true
        }
    }
}

/// Sends `notice` to `session` as its first prompt, or leaves it in the
/// session's inbox. The provider runs either way, so a notice that could not
/// be sent never undoes the change; the backend's log says so.
async fn send_successor_prompt(
    state: &ServiceState,
    notice: SuccessorNotice,
    runtime_kind_id: &RuntimeKindIdV1,
    session: &WorkflowSessionGenerationV1,
    operation_id: &OperationIdV1,
) {
    let delivery = WorkflowPromptDeliveryRequestV1 {
        runtime_kind_id: runtime_kind_id.clone(),
        delivery_idempotency_key: format!("transition-prompt:{}", operation_id.as_str()),
        session: session.clone(),
        intent: WorkflowPromptDeliveryIntentV1::FreshAgent,
        handoff: notice.text.clone(),
    };
    let host = match state.workflow_prompt_deliverer.deliver(delivery).await {
        Ok(_) => return,
        Err(failure) if failure.code == WORKFLOW_PROMPT_HELD_FOR_START => return,
        Err(failure) => failure,
    };
    // A notice that may have reached the provider is not repeated as a
    // Message, which would say it twice.
    let title = notice.title;
    let inbox = if host.may_have_written {
        "not_sent".to_owned()
    } else {
        match AgentInbox::Session(session.clone())
            .deliver(state, inbox_message(notice, operation_id))
            .await
        {
            Ok(()) => return,
            Err(error) => error.code,
        }
    };
    eprintln!(
        "Runtime change {} could not tell its new session {} \"{title}\": the Host answered \
         {}, its inbox {inbox}",
        operation_id.as_str(),
        session.session_id,
        host.code,
    );
}

/// `notice` as Dure's own Message, heard at the recipient's next step.
fn inbox_message(notice: SuccessorNotice, operation_id: &OperationIdV1) -> InboxMessage {
    InboxMessage {
        ids: inbox_message_ids(operation_id),
        title: notice.title.into(),
        markdown: notice.text,
        from: None,
        hearing: Hearing::NextStep,
        chat_notice: false,
    }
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
