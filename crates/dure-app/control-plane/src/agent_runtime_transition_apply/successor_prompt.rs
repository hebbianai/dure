//! What a restarted conversation is told first when its change recorded
//! something the new session must know: that its account had stopped its
//! turn, which it continues on the new one (`continues_turn_stopped_by`,
//! #2790), with the wakeup the move dropped (#2662), or which of its
//! provider's scheduled prompts carried over, and the wakeup to set again
//! (`scheduled_prompts_notice`). It also says how that
//! reaches the new session. A move automatic recovery made is not told to
//! continue here: recovery's own prompt does that once the target is ready
//! ([`crate::agent_recovery`]). A move to another provider is told its
//! handover instead ([`super::provider_handover`]).
//!
//! A Chat takes it as Dure's own input, as it takes a child's result: queued
//! input its conversation starts a turn with once its new runtime is idle,
//! which a person sees as Dure's notice of the move, naming no account. It
//! is told only while it still stands where the switch found it: a message
//! the person sent meanwhile is what runs, and continues it.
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
    AgentInteractionBindingV1, AgentInteractionProfileV1, AgentQueuedTurnStore as _,
    AgentRecoveryStore as _, AgentRuntimeBindingAuthorityV1, AgentRuntimeScheduledPromptV1,
    AgentRuntimeTransitionIntentV1, AgentRuntimeTransitionRecordV1, AgentTurnFailureReasonV1,
    OperationIdV1, RuntimeKindIdV1, WorkflowPromptDeliveryIntentV1,
    WorkflowPromptDeliveryRequestV1, WorkflowSessionGenerationV1,
};
use dure_provider_profile::background_work::PendingWakeup;
use sha2::{Digest, Sha256};

use super::ServiceState;
use super::native::target_attempt_operation_id;
use super::provider_handover;
use super::source_background_work::{dropped_wakeup, scheduled_prompts_notice, wakeup_notice};
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds};
use crate::agent_recovery::ACCOUNT_MOVE_ENDED;
use crate::workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START;

/// What the new session or Chat is told: one prompt, or one Message.
struct SuccessorNotice {
    /// The Message's title, should a terminal's Host take no prompt; a Chat
    /// takes the text alone.
    title: &'static str,
    text: String,
    /// Why the turn it continues stopped, when it continues one.
    stopped_turn: Option<AgentTurnFailureReasonV1>,
}

/// The notice of everything `intent` recorded for its target, in this
/// order, under the title of the first; none when it recorded nothing. The
/// stopped turn is left out when `recovery_continues` it. `wakeup` is what
/// the source's records say of the wakeup it had set, as of `now_unix_ms`.
fn successor_notice(
    intent: &AgentRuntimeTransitionIntentV1,
    recovery_continues: bool,
    wakeup: Option<&PendingWakeup>,
    now_unix_ms: u64,
) -> Option<SuccessorNotice> {
    notice_of(
        intent.target_interaction_profile,
        intent
            .continues_turn_stopped_by
            .filter(|_| !recovery_continues),
        intent.pending_scheduled_prompts.as_deref(),
        wakeup,
        now_unix_ms,
    )
}

/// The notice a `target` of this kind is told. Cron jobs carry over only to
/// a terminal: a Chat's receipt alone names them. The wakeup the move
/// dropped goes with the cron jobs where they are told, else with the turn
/// it continues, so any target that continues a turn hears of it.
fn notice_of(
    target: AgentInteractionProfileV1,
    stopped_turn: Option<AgentTurnFailureReasonV1>,
    scheduled_prompts: Option<&[AgentRuntimeScheduledPromptV1]>,
    wakeup: Option<&PendingWakeup>,
    now_unix_ms: u64,
) -> Option<SuccessorNotice> {
    let scheduled_prompts =
        scheduled_prompts.filter(|_| target == AgentInteractionProfileV1::NativeCli);
    let parts = [
        stopped_turn.map(|reason| {
            let dropped = wakeup
                .filter(|_| scheduled_prompts.is_none())
                .map(|wakeup| wakeup_notice(wakeup, now_unix_ms));
            (
                "Continue the turn your previous account stopped",
                stopped_turn_notice(reason) + dropped.as_deref().unwrap_or_default(),
            )
        }),
        scheduled_prompts.map(|prompts| {
            (
                "Your cron jobs carried over to this session",
                scheduled_prompts_notice(prompts, wakeup, now_unix_ms),
            )
        }),
    ];
    let mut parts = parts.into_iter().flatten().peekable();
    let (title, _) = parts.peek()?;
    Some(SuccessorNotice {
        title,
        text: parts.map(|(_, text)| text).collect::<Vec<_>>().join("\n\n"),
        stopped_turn,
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
    if committed.intent.moves_provider() {
        tell_moved_target(state, committed).await;
        return;
    }
    let intent = &committed.intent;
    let recovery_continues =
        intent.continues_turn_stopped_by.is_some() && recovery_continues(state, intent).await;
    // Read now that the source has stopped, so the prompt it sets never
    // goes into the transition's journal; only the notice carries it: with
    // a terminal's scheduled prompts, or with the turn it continues. A move
    // at the account's limit goes at once, so its wakeup is dropped (#2662).
    let told_wakeup = (intent.target_interaction_profile == AgentInteractionProfileV1::NativeCli
        && intent.pending_scheduled_prompts.is_some())
        || (intent.continues_turn_stopped_by.is_some() && !recovery_continues);
    let wakeup = match intent.provider_conversation_ref.as_option() {
        Some(conversation) if told_wakeup => {
            let as_of = u64::try_from(intent.requested_at_ms).unwrap_or_default();
            dropped_wakeup(state, &intent.source, conversation, as_of).await
        }
        _ => None,
    };
    let now_unix_ms = crate::now_ms().ok().and_then(|now| u64::try_from(now).ok());
    // Without the time, a wakeup is covered as one the records don't name.
    let wakeup = now_unix_ms.and(wakeup);
    let (Some(notice), Some(target)) = (
        successor_notice(
            intent,
            recovery_continues,
            wakeup.as_ref(),
            now_unix_ms.unwrap_or_default(),
        ),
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
            if still_stopped(state, binding).await {
                tell_conversation(state, binding, notice, operation_id).await;
            }
        }
    }
}

/// Hands the work over to the provider `committed` moved the Agent to
/// (#2857), also after a message the person sent meanwhile: that provider
/// knows nothing of the conversation otherwise. Where the turn stopped is
/// part of the handover.
async fn tell_moved_target(state: &ServiceState, committed: &AgentRuntimeTransitionRecordV1) {
    let Some(AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding }) =
        committed.target_authority.as_ref()
    else {
        return;
    };
    let rows = provider_handover::read(state, binding).await;
    let intent = &committed.intent;
    let notice = SuccessorNotice {
        title: "Your work goes on here",
        text: provider_handover::text(
            intent.source.provider_id.as_str(),
            intent.target_provider_id().as_str(),
            intent.source.agent_id.as_str(),
            rows.as_deref(),
        ),
        stopped_turn: None,
    };
    tell_conversation(
        state,
        binding,
        notice,
        target_attempt_operation_id(committed),
    )
    .await;
}

/// Gives `notice` to the Chat as Dure's own input, read as a move's notice
/// when it continues a stopped turn; the backend's log says when it could
/// not.
async fn tell_conversation(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    notice: SuccessorNotice,
    operation_id: &OperationIdV1,
) {
    let title = notice.title;
    let stopped_turn = notice.stopped_turn;
    let mut message = inbox_message(notice, operation_id);
    message.chat_notice = stopped_turn.map(dure_app::AgentNoticeV1::account_move);
    if let Err(error) = AgentInbox::Conversation(binding.clone())
        .deliver(state, message)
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

/// Whether the Chat still stands where its switch found it: stopped at its
/// latest turn, with no turn running and nothing queued to start the next.
/// What a person sent since runs instead, and the notice would start a
/// second turn after it. A conversation that cannot be read is told, as the
/// switch's receipt says.
async fn still_stopped(state: &ServiceState, binding: &AgentInteractionBindingV1) -> bool {
    let page = crate::agent_conversation_outcome::read_tail(&state.store, binding, 1).await;
    let queued = state
        .store
        .has_queued_agent_turns(&binding.interaction_session_id)
        .await;
    match (page, queued) {
        (Ok(Some(page)), Ok(queued)) => {
            page.latest_failure.is_some() && page.active_turn.is_none() && !queued
        }
        (Ok(None), _) => false,
        (Err(_), _) | (_, Err(_)) => {
            eprintln!(
                "Conversation {} is told to continue without knowing whether anything \
                 runs next: it could not be read",
                binding.interaction_session_id.as_str()
            );
            true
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
        chat_notice: None,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_is_told_the_turn_it_continues_and_not_the_cron_jobs_of_a_terminal() {
        let prompts = [AgentRuntimeScheduledPromptV1::new("e5a8992b", None, true).unwrap()];
        let stopped = Some(AgentTurnFailureReasonV1::UsageLimit);
        let chat = AgentInteractionProfileV1::StructuredProtocol;
        let terminal = AgentInteractionProfileV1::NativeCli;
        let pending = PendingWakeup {
            prompt: "check the deploy".into(),
            reason: None,
            due_unix_ms: 60_000,
        };
        assert!(notice_of(chat, None, Some(&prompts), None, 0).is_none());
        // Nor is a Chat handed a wakeup to set again.
        assert!(notice_of(chat, None, Some(&prompts), Some(&pending), 0).is_none());
        let told = notice_of(chat, stopped, Some(&prompts), None, 0).unwrap();
        assert_eq!(
            told.title,
            "Continue the turn your previous account stopped"
        );
        assert_eq!(
            told.text,
            stopped_turn_notice(AgentTurnFailureReasonV1::UsageLimit)
        );
        // A Chat that continues a turn hears of the wakeup the move dropped,
        // as a terminal does (#2662).
        let told = notice_of(chat, stopped, Some(&prompts), Some(&pending), 0).unwrap();
        assert_eq!(
            told.text,
            stopped_turn_notice(AgentTurnFailureReasonV1::UsageLimit) + &wakeup_notice(&pending, 0)
        );
        let told = notice_of(terminal, None, Some(&prompts), None, 0).unwrap();
        assert_eq!(told.title, "Your cron jobs carried over to this session");
        // A move at the account's limit holds no cron jobs it was told of:
        // only the wakeup it dropped is named, once, and nothing when there
        // was none (#2662).
        let told = notice_of(terminal, stopped, None, Some(&pending), 0).unwrap();
        assert_eq!(
            told.text,
            stopped_turn_notice(AgentTurnFailureReasonV1::UsageLimit) + &wakeup_notice(&pending, 0)
        );
        assert!(told.text.contains("check the deploy"));
        assert_eq!(told.text.matches("did not carry over").count(), 1);
        let told = notice_of(terminal, stopped, None, None, 0).unwrap();
        assert_eq!(
            told.text,
            stopped_turn_notice(AgentTurnFailureReasonV1::UsageLimit)
        );
        assert!(!told.text.contains("ScheduleWakeup"));
        let told = notice_of(terminal, stopped, Some(&prompts), Some(&pending), 0).unwrap();
        assert_eq!(
            told.title,
            "Continue the turn your previous account stopped"
        );
        assert_eq!(
            told.text,
            format!(
                "{}\n\n{}",
                stopped_turn_notice(AgentTurnFailureReasonV1::UsageLimit),
                scheduled_prompts_notice(&prompts, Some(&pending), 0)
            )
        );
    }
}
