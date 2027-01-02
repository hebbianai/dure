//! What a restarted conversation is told first when its change recorded
//! something the new session must know: that its account had stopped its
//! turn, which it continues on the new one (`continues_turn_stopped_by`,
//! #2790), with the wakeup the move dropped (#2662), or which of its
//! provider's scheduled prompts carried over, and the wakeup to set again
//! (`scheduled_prompts_notice`). It also says how that
//! reaches the new session. A move automatic recovery made is not told to
//! continue here: recovery's own prompt does that once the target is ready
//! ([`crate::agent_recovery`]). A move to another provider, recovery's too,
//! is told its handover instead ([`handover`]).
//!
//! A Claude terminal conversation that starts without its earlier messages,
//! since Claude keeps no record of them any more, is told that instead
//! (`conversation_is_gone`, #4047).
//!
//! A Claude terminal conversation Dure brought back after its session had
//! ended, which no change records, is told what its own records say it may
//! have missed ([`tell_restored_session`], #2954).
//!
//! Each of these but the one that starts without its messages ends with what
//! still runs of the last session's background work, as far as Dure can know
//! it ([`left_work`], #4681). Nothing is sent for that alone.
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

use std::time::Duration;

use dure_agent_transcripts::handover;
use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentCancelQueuedTurnV1, AgentCheckpointBindingAuthorityV1,
    AgentClientMessageIdV1, AgentIdV1, AgentInteractionBindingV1, AgentInteractionProfileV1,
    AgentQueuedInputRouteV1, AgentQueuedTurnStore as _, AgentRecoveryStore as _,
    AgentRuntimeBindingAuthorityV1, AgentRuntimeScheduledPromptV1, AgentRuntimeSelectionV1,
    AgentRuntimeTransitionIntentV1, AgentRuntimeTransitionRecordV1, AgentRuntimeTransitionStateV1,
    AgentTurnFailureReasonV1, MAX_AGENT_TIMELINE_TEXT_BYTES_V1, OperationIdV1, RuntimeKindIdV1,
    WorkflowPromptDeliveryIntentV1, WorkflowPromptDeliveryRequestV1, WorkflowSessionGenerationV1,
};
use dure_provider_profile::background_work::{CutOffWorkflow, PendingWakeup};
use sha2::{Digest, Sha256};

use super::ServiceState;
use super::left_work;
use super::native::target_attempt_operation_id;
use super::provider_handover;
use super::session_settings::{provider_home, unwritten_before};
use super::source_background_work::{
    RestartGap, cut_off_workflows, dropped_wakeup, ended_work_notice, pending_scheduled_prompts,
    restored_session_notice, restored_work, scheduled_prompts_notice, session_continuation_addons,
};
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds, input_intent};
use crate::agent_recovery::{ACCOUNT_MOVE_ENDED, SESSION_RESTART_ENDED};
use crate::backend_log::{
    self,
    event::{
        ChangeId, ConversationId, MoveReadStep, SuccessorTarget, move_context_not_read,
        successor_not_told,
    },
};
use crate::first_prompt::{FirstPrompt, HeldFor};
use crate::limit_stop::is_limit;
use crate::workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START;

/// What the new session or Chat is told: one prompt, or one Message.
pub(super) struct SuccessorNotice {
    /// The Message's title, should a terminal's Host take no prompt; a Chat
    /// takes the text alone.
    title: &'static str,
    pub(super) text: String,
    /// The line a Chat shows for it instead of the person's message: a
    /// move's notice, when it continues a turn a stop ended or hands the
    /// work to another provider.
    chat_notice: Option<dure_app::AgentNoticeV1>,
}

/// The notice of everything `intent` recorded for its target, in this
/// order, under the title of the first; none when it recorded nothing. The
/// stopped turn is left out when `recovery_continues` it. `gap` is the time
/// the restart took, and `wakeup` what the source's records say of the
/// wakeup it had set, as of `now_unix_ms`.
fn successor_notice(
    intent: &AgentRuntimeTransitionIntentV1,
    recovery_continues: bool,
    gap: Option<RestartGap>,
    wakeup: Option<&PendingWakeup>,
    workflows: &[CutOffWorkflow],
    now_unix_ms: u64,
) -> Option<SuccessorNotice> {
    notice_of(
        intent.target_interaction_profile,
        intent.moves_account(),
        intent
            .continues_turn_stopped_by
            .filter(|_| !recovery_continues),
        intent.pending_scheduled_prompts.as_deref(),
        gap,
        wakeup,
        workflows,
        now_unix_ms,
    )
}

/// What a terminal is told again of the stopped turn `committed` continues:
/// what it was told first, with the wakeup and workflows the change dropped.
pub(super) async fn stopped_turn_again(
    state: &ServiceState,
    committed: &AgentRuntimeTransitionRecordV1,
    gap: Option<RestartGap>,
) -> Option<String> {
    let (wakeup, workflows) = dropped_work(state, committed, gap).await;
    let now_unix_ms = crate::now_ms().ok().and_then(|now| u64::try_from(now).ok());
    successor_notice(
        &committed.intent,
        false,
        gap,
        now_unix_ms.and(wakeup).as_ref(),
        &workflows,
        now_unix_ms.unwrap_or_default(),
    )
    .map(|notice| notice.text)
}

/// The wakeup and the workflows `committed` ended with its source, by the
/// records as they were when it was asked for.
async fn dropped_work(
    state: &ServiceState,
    committed: &AgentRuntimeTransitionRecordV1,
    gap: Option<RestartGap>,
) -> (Option<PendingWakeup>, Vec<CutOffWorkflow>) {
    let intent = &committed.intent;
    let Some(conversation) = intent.provider_conversation_ref.as_option() else {
        return (None, Vec::new());
    };
    // A wakeup due since that first request never fired.
    let asked = gap.map_or(intent.requested_at_ms, |gap| gap.from_unix_ms);
    let as_of = u64::try_from(asked).unwrap_or_default();
    let started_at = u64::try_from(committed.updated_at_ms).unwrap_or(as_of);
    let target_selection = AgentRuntimeSelectionV1 {
        provider_id: intent.target_provider_id().clone(),
        execution_profile: intent.target_execution_profile.clone(),
        ..intent.source.clone()
    };
    let wakeup = dropped_wakeup(
        state,
        &intent.source,
        Some(&target_selection),
        conversation,
        as_of,
    )
    .await;
    let workflows = cut_off_workflows(
        state,
        &intent.source,
        Some(&target_selection),
        conversation,
        as_of,
        started_at,
    )
    .await;
    (wakeup, workflows)
}

/// The notice a `target` of this kind is told. Cron jobs carry over only to
/// a terminal, which hears with them how long the restart took (`gap`): a
/// Chat's receipt alone names them. The restart gap, cut-off workflows, and
/// dropped wakeup go with the cron jobs where they are told, else with the
/// turn it continues, so any target that continues a turn hears of them once.
#[allow(clippy::too_many_arguments)]
fn notice_of(
    target: AgentInteractionProfileV1,
    moved_account: bool,
    stopped_turn: Option<AgentTurnFailureReasonV1>,
    scheduled_prompts: Option<&[AgentRuntimeScheduledPromptV1]>,
    gap: Option<RestartGap>,
    wakeup: Option<&PendingWakeup>,
    workflows: &[CutOffWorkflow],
    now_unix_ms: u64,
) -> Option<SuccessorNotice> {
    let scheduled_prompts =
        scheduled_prompts.filter(|_| target == AgentInteractionProfileV1::NativeCli);
    let parts = [
        stopped_turn.map(|reason| {
            let addons = if scheduled_prompts.is_none() {
                session_continuation_addons(
                    gap.filter(|_| target == AgentInteractionProfileV1::NativeCli),
                    workflows,
                    wakeup,
                    now_unix_ms,
                )
            } else {
                String::new()
            };
            (
                if moved_account {
                    "Continue the turn your previous account stopped"
                } else if is_limit(reason) {
                    "Continue the turn your previous model's limit stopped"
                } else {
                    "Continue the turn your previous sign-in stopped"
                },
                stopped_turn_notice(reason, moved_account) + &addons,
            )
        }),
        scheduled_prompts.map(|prompts| {
            (
                "Your cron jobs carried over to this session",
                scheduled_prompts_notice(prompts, gap, wakeup, workflows, now_unix_ms),
            )
        }),
    ];
    let mut parts = parts.into_iter().flatten().peekable();
    let (title, _) = parts.peek()?;
    Some(SuccessorNotice {
        title,
        text: parts.map(|(_, text)| text).collect::<Vec<_>>().join("\n\n"),
        chat_notice: moved_account
            .then(|| stopped_turn.map(dure_app::AgentNoticeV1::account_move))
            .flatten(),
    })
}

/// Why the source's turn had stopped and that it goes on here, with what
/// did not carry over, in the words of automatic recovery's own moves.
fn stopped_turn_notice(reason: AgentTurnFailureReasonV1, moved_account: bool) -> String {
    let (action, ended) = if moved_account {
        (
            "Dure moved this conversation to another account",
            ACCOUNT_MOVE_ENDED,
        )
    } else if is_limit(reason) {
        (
            "Dure restarted this conversation with another model",
            SESSION_RESTART_ENDED,
        )
    } else {
        (
            "Dure restarted this conversation in a new session",
            SESSION_RESTART_ENDED,
        )
    };
    format!(
        "{} {action}, as requested; continue where you left off. {ended}",
        dure_app::turn_stopped_by(reason.account_recovery_cause()),
    )
}

/// Whether `committed` started a Claude Terminal conversation whose earlier
/// messages are gone, as once Claude has deleted its old transcript (#4047).
/// One in which nothing was ever said has none to lose. Where that can't be
/// told, they count as gone. `launched_at_ms` is what its launch compared
/// the transcript with, so both read the same.
async fn conversation_is_gone(
    state: &ServiceState,
    committed: &AgentRuntimeTransitionRecordV1,
    launched_at_ms: i64,
) -> bool {
    let intent = &committed.intent;
    let source = &intent.source;
    let home = provider_home(state, &source.provider_id, &intent.target_execution_profile).await;
    if !unwritten_before(intent, home, launched_at_ms).await {
        return false;
    }
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = &intent.source_authority else {
        return true;
    };
    !super::inspect_native_source(state, source, authority)
        .await
        .is_ok_and(|record| record.nothing_was_said())
}

/// What a session is told that started without the messages of its
/// conversation. Its answer is how the person reads of it, and how an agent
/// that waits for its result does ([`crate::child_result_delivery`]).
fn gone_conversation_notice() -> SuccessorNotice {
    SuccessorNotice {
        title: "The earlier messages of this conversation are gone",
        text: "Dure started this conversation again in a new session, but Claude has no record of \
            earlier messages on this computer any more. You start without them, and without the \
            cron jobs and wakeups set in it. Do not guess what it was about. Answer now, and \
            begin by saying that the earlier conversation is gone and that you started empty. \
            Then say what you need to know to go on. If a message is waiting for you, do what it \
            asks too, and begin your answer to it the same way."
            .into(),
        chat_notice: None,
    }
}

/// Tells the session or Chat that `committed` started what its change
/// recorded for it, or that its earlier messages are gone; nothing
/// otherwise. `launched_at_ms` is the time its launch went by.
pub(super) async fn tell_committed_target(
    state: &ServiceState,
    committed: &AgentRuntimeTransitionRecordV1,
    launched_at_ms: i64,
    retry: Option<&AgentRuntimeSelectionV1>,
) {
    if committed.intent.starts_from_handover() {
        // The queue owns the first input, including after a lost commit reply.
        state
            .compactions
            .runtime_changed(&committed.intent.source.agent_id);
        return;
    }
    if committed.intent.moves_provider() {
        tell_moved_target(state, committed).await;
        return;
    }
    let intent = &committed.intent;
    let change = committed
        .ends_at_rest
        .as_ref()
        .and_then(|end| end.change_id.as_deref())
        .filter(|_| intent.moves_account());
    let restart = if let Some(id) = change {
        match state.store.restart_outcomes(id).await {
            // The app's restart message needs a terminal. A Chat gets
            // only its usual continuation at commit, never a later wake.
            Ok(Some(_))
                if intent.target_interaction_profile
                    == AgentInteractionProfileV1::StructuredProtocol =>
            {
                let _ = state.store.consume_restart_outcomes(id).await;
                if retry.is_some() {
                    return;
                }
                None
            }
            Ok(Some(outcomes)) if !outcomes.is_empty() => Some((id, outcomes)),
            Ok(_) if retry.is_none() => None,
            _ => return,
        }
    } else {
        None
    };
    let gone = matches!(
        &committed.target_authority,
        Some(AgentRuntimeBindingAuthorityV1::NativeCli { .. })
    ) && conversation_is_gone(state, committed, launched_at_ms).await;
    let recovery_continues =
        intent.continues_turn_stopped_by.is_some() && recovery_continues(state, intent).await;
    // Read now that the source has stopped, so the prompt it sets never
    // goes into the transition's journal; only the notice carries it: with
    // a terminal's scheduled prompts, or with the turn it continues. A move
    // at the account's limit goes at once, so its wakeup is dropped (#2662).
    let told_wakeup = (intent.target_interaction_profile == AgentInteractionProfileV1::NativeCli
        && intent.pending_scheduled_prompts.is_some())
        || (intent.continues_turn_stopped_by.is_some() && !recovery_continues);
    // A Resume goes on with a change asked for earlier, whose stop ended the
    // session: whatever the notice tells of time counts from that request.
    let gap = if told_wakeup {
        RestartGap::of(state, committed).await
    } else {
        None
    };
    let (wakeup, workflows) = if told_wakeup {
        dropped_work(state, committed, gap).await
    } else {
        (None, Vec::new())
    };
    let now_unix_ms = crate::now_ms().ok().and_then(|now| u64::try_from(now).ok());
    // Without the time, a wakeup is covered as one the records don't name.
    let wakeup = now_unix_ms.and(wakeup);
    let (Some(mut notice), Some(target)) = (
        if gone {
            Some(gone_conversation_notice())
        } else {
            successor_notice(
                intent,
                recovery_continues,
                gap,
                wakeup.as_ref(),
                &workflows,
                now_unix_ms.unwrap_or_default(),
            )
            .or_else(|| {
                restart.as_ref().map(|_| SuccessorNotice {
                    title: "Account switched",
                    text: "Dure switched this session to the requested account.".to_owned(),
                    chat_notice: None,
                })
            })
        },
        committed.target_authority.as_ref(),
    ) else {
        return;
    };
    let mut prompt = Prompt::Now;
    if let Some((change, outcomes)) = restart {
        notice.text += &left_work::switch_text(state, outcomes, Some(committed)).await;
        prompt = Prompt::Switch { change, retry };
    } else if !gone {
        notice.text += &left_work::look_again(state, committed).await.text();
    }
    let room = dure_app::MAX_WORKFLOW_HANDOFF_BYTES_V1.saturating_sub(notice.text.len() + 2);
    if let Some(appendix) = crate::commitments::successor_appendix(
        state,
        &intent.source.agent_id,
        crate::now_ms().unwrap_or(launched_at_ms),
        room,
    )
    .await
    {
        notice.text.push_str("\n\n");
        notice.text.push_str(&appendix);
    }
    let operation_id = target_attempt_operation_id(committed);
    match target {
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
            // One nobody was told shows, and can be sent again.
            let shown = (!gone
                && (intent.pending_scheduled_prompts.is_some()
                    || (intent.continues_turn_stopped_by.is_some() && !recovery_continues)))
                .then(|| intent.source.agent_id.clone());
            send_successor_prompt(
                state,
                notice,
                &authority.binding.runtime_kind_id,
                &WorkflowSessionGenerationV1::from_checkpoint_authority(
                    authority,
                    &committed.intent.source.provider_id,
                ),
                operation_id,
                prompt,
                shown,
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

/// Tells a Chat whose runtime took another model in place to go on from the
/// limit it stands at, where its person asked for that (#4621). Its session
/// is the one it was, so nothing ended with the change.
pub(super) async fn tell_changed_in_place(
    state: &ServiceState,
    committed: &AgentRuntimeTransitionRecordV1,
) {
    let intent = &committed.intent;
    let (Some(reason), AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding }) =
        (intent.continues_turn_stopped_by, &intent.source_authority)
    else {
        return;
    };
    if recovery_continues(state, intent).await || !still_stopped(state, binding).await {
        return;
    }
    let notice = SuccessorNotice {
        title: "Continue the turn your previous model's limit stopped",
        text: format!(
            "{} Dure changed this conversation's model, as requested; continue where you left off.",
            dure_app::turn_stopped_by(reason.account_recovery_cause()),
        ),
        chat_notice: None,
    };
    tell_conversation(
        state,
        binding,
        notice,
        target_attempt_operation_id(committed),
    )
    .await;
}

/// How long a restore's notice waits for the provider's start before the
/// Host keeps it. A restore is published while the provider starts, and the
/// clients that restore a session wait less for that request (`dure resume
/// --all`, a pane's recovery) than the Host otherwise waits for a start. By
/// the end of this wait the Host has written the notice, keeps it for the
/// start, or refuses it, which leaves it in the inbox.
const RESTORE_NOTICE_START_WAIT: Duration = Duration::from_secs(2);

/// Tells a Claude terminal session Dure brought back after its last one had
/// ended what its own records say it may have missed (#2954): from when on
/// they hold no message, the cron jobs to check and the wakeup to set
/// again. A conversation whose records name neither hears nothing and gets
/// no turn. `restored` runs the new session, `authority` binds it, and it
/// started at `started_unix_ms`. The notice goes as a restart's does and
/// only asks for a check.
///
/// One time without a session is told once. Its notice is known by the
/// conversation's last message, which stays the same until a session takes
/// the notice: a second restore before that sends the same notice to the
/// session that replaced the one holding it, and nothing while it waits in
/// the Agent's inbox.
pub(crate) async fn tell_restored_session(
    state: &ServiceState,
    restored: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    started_unix_ms: u64,
) {
    let Some(conversation) = authority.binding.provider_conversation_id.as_deref() else {
        return;
    };
    let Some(work) = restored_work(state, restored, conversation, started_unix_ms).await else {
        return;
    };
    let Some(operation_id) =
        restore_notice_id(&restored.agent_id, conversation, work.last_message_unix_ms)
    else {
        return;
    };
    // A store that cannot say counts as a notice that waits there: better
    // told once than twice.
    let waiting = state
        .store
        .orchestration_message_progress(&inbox_message_ids(&operation_id).interaction_id)
        .await;
    if !matches!(waiting, Ok(deliveries) if deliveries.is_empty()) {
        return;
    }
    let now_unix_ms = crate::now_ms().ok().and_then(|now| u64::try_from(now).ok());
    let mut text = restored_session_notice(
        &work.prompts,
        work.last_message_unix_ms,
        started_unix_ms,
        // Without the time, a wakeup is covered as one the records don't name.
        now_unix_ms.and(work.wakeup.as_ref()),
        &work.workflows,
        now_unix_ms.unwrap_or_default(),
    )
        // Dure stopped no session here, so it noted nothing.
        + left_work::NOT_KNOWN;
    let room = dure_app::MAX_WORKFLOW_HANDOFF_BYTES_V1.saturating_sub(text.len() + 2);
    if let Some(appendix) = crate::commitments::successor_appendix(
        state,
        &restored.agent_id,
        crate::now_ms().unwrap_or_else(|_| i64::try_from(started_unix_ms).unwrap_or(0)),
        room,
    )
    .await
    {
        text.push_str("\n\n");
        text.push_str(&appendix);
    }
    let notice = SuccessorNotice {
        title: "Dure brought this conversation back in a new session",
        text,
        chat_notice: None,
    };
    let session =
        WorkflowSessionGenerationV1::from_checkpoint_authority(authority, &restored.provider_id);
    // A notice that reached nobody is logged there; the restore stands.
    send_successor_prompt(
        state,
        notice,
        &authority.binding.runtime_kind_id,
        &session,
        &operation_id,
        Prompt::Restore,
        None,
    )
    .await;
}

/// The identity of the notice for one time `conversation` had no session,
/// which its last message from before names.
fn restore_notice_id(
    agent: &AgentIdV1,
    conversation: &str,
    last_message_unix_ms: u64,
) -> Option<OperationIdV1> {
    let outage = format!("{}\n{conversation}\n{last_message_unix_ms}", agent.as_str());
    OperationIdV1::new(format!("restore-notice-{}", short_digest(&outage))).ok()
}

/// Hands the work over to the provider `committed` moved the Agent to
/// (#2857), also after a message the person sent meanwhile: that provider
/// knows nothing of the conversation otherwise. Where the turn stopped is
/// part of the handover.
///
/// Its input is known by the move, so telling it again adds nothing.
pub(crate) async fn tell_moved_target(
    state: &ServiceState,
    committed: &AgentRuntimeTransitionRecordV1,
) {
    let Some(target) = committed.target_authority.as_ref() else {
        return;
    };
    let operation_id = target_attempt_operation_id(committed);
    let agent_id = &committed.intent.source.agent_id;
    let Some(notice) = moved_target_handover(state, committed, target).await else {
        // Told without it, the new session would take the work for done.
        not_told(state, operation_id, false, Some(agent_id)).await;
        return;
    };
    match target {
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            let settled = committed.state == AgentRuntimeTransitionStateV1::Committed;
            hand_over_first(state, binding, notice, operation_id, settled).await;
        }
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
            // Missed, the new session knows nothing of the work.
            send_successor_prompt(
                state,
                notice,
                &authority.binding.runtime_kind_id,
                &WorkflowSessionGenerationV1::from_checkpoint_authority(
                    authority,
                    committed.intent.target_provider_id(),
                ),
                operation_id,
                Prompt::Now,
                Some(agent_id.clone()),
            )
            .await;
        }
    }
}

/// The whole handover for `target`, with what the source left running and
/// what ended with it; `None` where a terminal's conversation can't be read,
/// since its new session has nothing else of the work.
pub(super) async fn moved_target_handover(
    state: &ServiceState,
    committed: &AgentRuntimeTransitionRecordV1,
    target: &AgentRuntimeBindingAuthorityV1,
) -> Option<SuccessorNotice> {
    let intent = &committed.intent;
    let source = &intent.source;
    let conversation = intent.provider_conversation_ref.as_option();
    let rows = match target {
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            provider_handover::read(state, binding).await
        }
        AgentRuntimeBindingAuthorityV1::NativeCli { .. } => match conversation {
            Some(conversation) => {
                Some(provider_handover::read_terminal(state, source, conversation).await?)
            }
            None => None,
        },
    };
    let by_itself = recovery_continues(state, intent).await;
    let mut ended = String::new();
    if let Some(conversation) = conversation {
        // At a limit nothing named the prompts before the stop.
        let prompts = match &intent.pending_scheduled_prompts {
            Some(prompts) => prompts.clone(),
            None => pending_scheduled_prompts(state, source, conversation)
                .await
                .unwrap_or_default(),
        };
        let as_of = u64::try_from(intent.requested_at_ms).unwrap_or_default();
        let started_at = u64::try_from(committed.updated_at_ms).unwrap_or(as_of);
        let wakeup = dropped_wakeup(state, source, None, conversation, as_of).await;
        let workflows =
            cut_off_workflows(state, source, None, conversation, as_of, started_at).await;
        ended = ended_work_notice(&prompts, wakeup.as_ref(), &workflows);
    }
    let mut left = left_work::look_again(state, committed).await.text();
    let room = LEFT_BYTES.saturating_sub(left.len() + APART.len());
    if let Some(appendix) = crate::commitments::successor_appendix(
        state,
        &intent.source.agent_id,
        crate::now_ms().unwrap_or(committed.updated_at_ms),
        room,
    )
    .await
    {
        left.push_str(APART);
        left.push_str(&appendix);
    }
    Some(moved_target_notice(
        intent,
        by_itself,
        rows.as_deref(),
        &ended,
        &left,
    ))
}

/// The handover `intent` gives the provider it moved the Agent to, which the
/// person sees as one line naming that provider: a move's notice, with why
/// the turn it continues stopped when it continues one. `by_itself` is a move
/// recovery made; `ended` and `left` say what ended with the source and what
/// it left running. A terminal gets no more than it takes as one prompt.
fn moved_target_notice(
    intent: &AgentRuntimeTransitionIntentV1,
    by_itself: bool,
    rows: Option<&[dure_app::AgentTimelineItemBodyV1]>,
    ended: &str,
    left: &str,
) -> SuccessorNotice {
    // Recovery moves an Agent for a stop alone, and it goes on by itself.
    let stopped_by = intent
        .continues_turn_stopped_by
        .or(by_itself.then_some(AgentTurnFailureReasonV1::UsageLimit));
    let mut rest = format!("{ended}{left}");
    let rests = stopped_by.is_none();
    let whole = match intent.target_interaction_profile {
        AgentInteractionProfileV1::StructuredProtocol => handover::Whole::Chat {
            agent: intent.source.agent_id.as_str(),
            rests,
        },
        AgentInteractionProfileV1::NativeCli => {
            rest = within(ended, ENDED_BYTES) + &within(left, LEFT_BYTES);
            handover::Whole::Terminal {
                room: dure_app::MAX_WORKFLOW_HANDOFF_BYTES_V1 - rest.len() - APART.len(),
                rests,
            }
        }
    };
    let told = handover::text(
        intent.source.provider_id.as_str(),
        intent.target_provider_id().as_str(),
        whole,
        by_itself,
        rows,
    );
    let told = with_rest(told, &rest);
    // The keys a terminal refuses, as in a pasted log.
    let mut text = told.replace("\r\n", "\n").replace('\r', "\n");
    text.retain(|one| !one.is_control() || matches!(one, '\n' | '\t'));
    SuccessorNotice {
        title: "Your work goes on here",
        text,
        chat_notice: Some(dure_app::AgentNoticeV1::provider_move(
            intent.source.provider_id.clone(),
            intent.target_provider_id().clone(),
            stopped_by,
        )),
    }
}

/// What stands between the rest and the line that says to wait.
const APART: &str = "\n\n";

/// `told` with `rest`, which never comes after the line that tells the new
/// provider to wait: it speaks of scripts to look at.
fn with_rest(told: String, rest: &str) -> String {
    match told.strip_suffix(handover::WAITS) {
        Some(before) if !rest.is_empty() => {
            format!("{before}{}{APART}{}", rest.trim_start(), handover::WAITS)
        }
        _ => told + rest,
    }
}

/// The most a terminal's handover says of what ended and of what still runs,
/// which leaves the conversation the larger part of the prompt.
const ENDED_BYTES: usize = 10 * 1024;
const LEFT_BYTES: usize = 2 * 1024;

/// `text` within `bytes`, an ellipsis marking what was cut.
fn within(text: &str, bytes: usize) -> String {
    if text.len() <= bytes {
        return text.to_owned();
    }
    let kept = text
        .char_indices()
        .map(|(start, one)| start + one.len_utf8())
        .take_while(|end| *end <= bytes - '…'.len_utf8())
        .last()
        .unwrap_or_default();
    format!("{}…", &text[..kept])
}

/// Queues the handover of a move to another provider ahead of what already
/// waits in the Chat, such as the person's message: the provider would answer
/// it without knowing the work. It carries the handover of an earlier move
/// that no provider read, and takes its place once the move is `settled`: an
/// Agent that goes back before that still needs the earlier one.
async fn hand_over_first(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    notice: SuccessorNotice,
    operation_id: &OperationIdV1,
    settled: bool,
) {
    if queue_handover(state, binding, notice, operation_id, settled)
        .await
        .is_none()
    {
        backend_log::record(successor_not_told(
            SuccessorTarget::Conversation,
            ChangeId::of(operation_id),
            ConversationId::of(&binding.interaction_session_id),
            false,
        ));
    }
}

/// `None` when the handover could not be queued.
async fn queue_handover(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    mut notice: SuccessorNotice,
    operation_id: &OperationIdV1,
    settled: bool,
) -> Option<()> {
    let chat_notice = notice.chat_notice.take()?;
    let message = inbox_message(notice, operation_id);
    let mut intent = input_intent(binding, message.ids.input_id, message.markdown).ok()?;
    let session = &binding.interaction_session_id;
    let conversations = &state.agent_conversations;
    let text_of = async |id: &AgentClientMessageIdV1| {
        let kept = conversations.kept(session, id).await.ok()?;
        kept.map(|kept| kept.intent().input.clone())
    };
    // A handover goes first, so the first page has those nobody read.
    let waiting = state.store.read_queued_agent_turns(session, 0).await.ok()?;
    let mut unread = Vec::new();
    for input in waiting.inputs {
        if let Some(told) = input.notice.filter(|told| told.from_provider.is_some())
            && let Some(text) = text_of(&input.client_message_id).await
        {
            unread.push((input.client_message_id, told, text));
        }
    }
    let known = conversations.kept(session, &intent.client_message_id).await;
    if let Some(known) = known.ok()? {
        intent = known.intent().clone();
    } else if let Some((id, _, text)) = unread.first().filter(|(_, told, _)| {
        // An earlier attempt at this same move, whose commit was refused.
        told.from_provider == chat_notice.from_provider && told.provider == chat_notice.provider
    }) {
        intent.client_message_id = id.clone();
        intent.input.clone_from(text);
    } else {
        for (_, _, text) in &unread {
            // What ended or still runs since that move is in its text alone.
            // One that doesn't fit stays in the queue, behind this one.
            if intent.input.len() + handover::EARLIER.len() + text.len()
                <= MAX_AGENT_TIMELINE_TEXT_BYTES_V1
            {
                intent.input.push_str(handover::EARLIER);
                intent.input.push_str(text);
            }
        }
        let route = AgentQueuedInputRouteV1::First(&chat_notice);
        let queued = conversations.service().enqueue_turn(&intent, None, route);
        queued.await.ok()?;
    }
    if !settled {
        return Some(());
    }
    for (client_message_id, _, text) in unread {
        if client_message_id == intent.client_message_id || !intent.input.contains(&text) {
            continue;
        }
        let request = AgentCancelQueuedTurnV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: session.clone(),
            client_message_id,
            notice_revision: None,
        };
        // Left waiting, it is only read twice.
        let _ = conversations.cancel_queued(&request).await;
    }
    Some(())
}

/// Gives `notice` to the Chat as Dure's own input, read as its move's notice
/// when it has one; the backend's log says when it could not.
async fn tell_conversation(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    mut notice: SuccessorNotice,
    operation_id: &OperationIdV1,
) {
    let chat_notice = notice.chat_notice.take();
    let mut message = inbox_message(notice, operation_id);
    message.chat_notice = chat_notice;
    if AgentInbox::Conversation(binding.clone())
        .deliver(state, message)
        .await
        .is_err()
    {
        backend_log::record(successor_not_told(
            SuccessorTarget::Conversation,
            ChangeId::of(operation_id),
            ConversationId::of(&binding.interaction_session_id),
            false,
        ));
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
            backend_log::record(move_context_not_read(
                MoveReadStep::StillStopped,
                None,
                ConversationId::of(&binding.interaction_session_id),
                None,
            ));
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
        Err(_) => {
            backend_log::record(move_context_not_read(
                MoveReadStep::RecoveryOwner,
                None,
                None,
                ChangeId::of(&intent.operation_id),
            ));
            true
        }
    }
}

enum Prompt<'a> {
    Now,
    Restore,
    Switch {
        change: &'a str,
        retry: Option<&'a AgentRuntimeSelectionV1>,
    },
}

/// Sends `notice` to `session` as its first prompt, or leaves it in the
/// session's inbox. The provider runs either way, so a notice that could not
/// be sent never undoes the change. A restore caps the wait for a starting
/// provider. `shown` is the Agent of a notice whose loss its clients say:
/// one with the prompts scheduled in the last session, that hands the work to
/// another provider, or that continues a stopped turn
/// ([`super::schedule_notice`]).
async fn send_successor_prompt(
    state: &ServiceState,
    notice: SuccessorNotice,
    runtime_kind_id: &RuntimeKindIdV1,
    session: &WorkflowSessionGenerationV1,
    operation_id: &OperationIdV1,
    prompt: Prompt<'_>,
    shown: Option<AgentIdV1>,
) {
    let delivery = WorkflowPromptDeliveryRequestV1 {
        runtime_kind_id: runtime_kind_id.clone(),
        delivery_idempotency_key: format!("transition-prompt:{}", operation_id.as_str()),
        session: session.clone(),
        intent: WorkflowPromptDeliveryIntentV1::FreshAgent,
        handoff: notice.text.clone(),
        start_wait: matches!(prompt, Prompt::Restore).then_some(RESTORE_NOTICE_START_WAIT),
    };
    // The Host owns a held first prompt. After a restart its projection
    // still decides whether the same notice needs the inbox.
    if let Prompt::Switch {
        change,
        retry: Some(current),
    } = prompt
    {
        let replaced = current.selected_by_operation_id.as_ref() != Some(operation_id);
        let standing = if replaced {
            state
                .first_prompts
                .standing_of_replaced(&session.terminal_epoch)
        } else {
            let Ok(host) = crate::agent_inbox::prompt_host(state, session).await else {
                return;
            };
            state
                .first_prompts
                .standing(&session.terminal_epoch, Some(&host))
        };
        if standing == FirstPrompt::Written {
            let _ = state.store.consume_restart_outcomes(change).await;
            return;
        }
        if replaced || matches!(standing, FirstPrompt::LetGo(_)) {
            let recipient = crate::child_result_delivery::ChildParent::Agent {
                agent_id: current.agent_id.clone(),
                session: None,
            };
            if let Ok(Some(inbox)) = AgentInbox::of(state, &recipient).await {
                switch_inbox(state, inbox, notice, operation_id, change).await;
            }
            return;
        }
        if standing != FirstPrompt::NotSaid {
            return;
        }
    }
    let host = match state.workflow_prompt_deliverer.deliver(delivery).await {
        Ok(_) => {
            super::schedule_notice::told(state, operation_id).await;
            if let Prompt::Switch { change, .. } = prompt {
                let _ = state.store.consume_restart_outcomes(change).await;
            }
            return;
        }
        // Kept for the agent's start: what becomes of it then is followed.
        Err(failure) if failure.code == WORKFLOW_PROMPT_HELD_FOR_START => {
            let held = HeldNotice {
                switch: match prompt {
                    Prompt::Switch { change, .. } => Some(change.to_owned()),
                    _ => None,
                },
                notice,
                operation_id: operation_id.clone(),
                shown,
            };
            state
                .first_prompts
                .follow(session.clone(), HeldFor::Notice(Box::new(held)));
            return;
        }
        Err(failure) => failure,
    };
    // A notice that may have reached the provider is not repeated as a
    // Message, which would say it twice.
    if let Prompt::Switch { change, .. } = prompt {
        if !host.may_have_written {
            let inbox = crate::agent_inbox::terminal_inbox(state, session.clone()).await;
            switch_inbox(state, inbox, notice, operation_id, change).await;
            return;
        }
        let _ = state.store.consume_restart_outcomes(change).await;
    } else if !host.may_have_written
        && AgentInbox::Session(session.clone())
            .deliver(state, inbox_message(notice, operation_id))
            .await
            .is_ok()
    {
        super::schedule_notice::told(state, operation_id).await;
        return;
    }
    not_told(state, operation_id, host.may_have_written, shown.as_ref()).await;
}

async fn switch_inbox(
    state: &ServiceState,
    inbox: AgentInbox,
    notice: SuccessorNotice,
    operation_id: &OperationIdV1,
    change: &str,
) {
    if inbox
        .deliver(state, inbox_message(notice, operation_id))
        .await
        .is_ok()
    {
        let _ = state.store.consume_restart_outcomes(change).await;
    }
}

async fn not_told(
    state: &ServiceState,
    operation_id: &OperationIdV1,
    may_have_read_it: bool,
    shown: Option<&AgentIdV1>,
) {
    backend_log::record(successor_not_told(
        SuccessorTarget::Session,
        ChangeId::of(operation_id),
        None,
        may_have_read_it,
    ));
    if let Some(agent_id) = shown {
        // The move has committed. Even a failed journal write must leave the
        // new session available.
        let _ =
            super::schedule_notice::missed(state, agent_id, operation_id, may_have_read_it).await;
    }
}

/// A notice the new session's Host holds as the session's first prompt.
pub(crate) struct HeldNotice {
    switch: Option<String>,
    notice: SuccessorNotice,
    operation_id: OperationIdV1,
    shown: Option<AgentIdV1>,
}

impl HeldNotice {
    /// One the session never got waits in its inbox instead, as one its Host
    /// would not take does. The inbox is the Agent's, so a session that ended
    /// leaves it to the next one.
    pub(crate) async fn settle(
        self,
        state: &ServiceState,
        session: &WorkflowSessionGenerationV1,
        answer: FirstPrompt,
    ) {
        if let Some(change) = self.switch {
            // A written prompt can be forgotten immediately. Otherwise the
            // at-rest tick follows the Host and rebuilds the notice afresh.
            if answer == FirstPrompt::Written {
                let _ = state.store.consume_restart_outcomes(&change).await;
            }
            return;
        }
        let uncertain = match answer {
            FirstPrompt::NotSaid | FirstPrompt::Written => {
                super::schedule_notice::told(state, &self.operation_id).await;
                return;
            }
            FirstPrompt::LetGo(_) => {
                let message = inbox_message(self.notice, &self.operation_id);
                if AgentInbox::Session(session.clone())
                    .deliver(state, message)
                    .await
                    .is_ok()
                {
                    super::schedule_notice::told(state, &self.operation_id).await;
                    return;
                }
                false
            }
            FirstPrompt::Held | FirstPrompt::Unknown => true,
        };
        not_told(state, &self.operation_id, uncertain, self.shown.as_ref()).await;
    }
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
    let digest = short_digest(operation_id.as_str());
    InboxMessageIds {
        interaction_id: format!("message.transition-prompt.{digest}"),
        input_id: format!("transition-prompt-{digest}"),
    }
}

/// The first 16 bytes of `text`'s SHA-256, in hex.
fn short_digest(text: &str) -> String {
    Sha256::digest(text.as_bytes())[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_that_says_to_wait_comes_last() {
        let left = " Dure could not check.";
        assert_eq!(
            with_rest(format!("Its work.\n\n{}", handover::WAITS), left),
            format!("Its work.\n\nDure could not check.\n\n{}", handover::WAITS)
        );
        // A text that fills its room still fits the prompt.
        let full = format!("Its work.\n\n{}", handover::WAITS);
        let room = full.len() + left.len() + APART.len();
        assert!(with_rest(full, left).len() <= room);
        assert_eq!(
            with_rest("Go on.".to_owned(), left),
            "Go on. Dure could not check."
        );
    }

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
        let cron = Some(&prompts[..]);
        let gap = Some(RestartGap {
            from_unix_ms: 0,
            to_unix_ms: 11_000,
        });
        let workflows = [CutOffWorkflow {
            id: "wf_abc-123".into(),
            label: Some("review-all".into()),
        }];
        assert!(notice_of(chat, true, None, cron, gap, None, &[], 0).is_none());
        // Nor is a Chat handed a wakeup to set again.
        assert!(notice_of(chat, true, None, cron, gap, Some(&pending), &[], 0).is_none());
        let told = notice_of(chat, true, stopped, cron, gap, None, &[], 0).unwrap();
        assert_eq!(
            told.title,
            "Continue the turn your previous account stopped"
        );
        assert_eq!(
            told.text,
            stopped_turn_notice(AgentTurnFailureReasonV1::UsageLimit, true)
        );
        // A Chat that continues a turn hears of the wakeup the move dropped,
        // as a terminal does (#2662), and any cut-off workflows, without the
        // terminal-only cron gap.
        let told = notice_of(
            chat,
            true,
            stopped,
            cron,
            gap,
            Some(&pending),
            &workflows,
            0,
        )
        .unwrap();
        assert_eq!(
            told.text,
            stopped_turn_notice(AgentTurnFailureReasonV1::UsageLimit, true)
                + &session_continuation_addons(None, &workflows, Some(&pending), 0)
        );
        let told = notice_of(terminal, true, None, cron, gap, None, &[], 0).unwrap();
        assert_eq!(told.title, "Your cron jobs carried over to this session");
        // With when the restart was asked for and when this session started (#2954).
        assert_eq!(
            told.text,
            scheduled_prompts_notice(&prompts, gap, None, &[], 0)
        );
        assert!(
            told.text.contains(
                " The restart was asked for at 1970-01-01T00:00:00Z and this session started at \
                1970-01-01T00:00:11Z, 11 seconds later: a cron job due in between may not have fired."
            ),
            "{}",
            told.text
        );
        // A terminal move at the limit or sign-out hears the restart gap,
        // cut-off workflows, and any dropped wakeup once (#2662, #4645).
        let told = notice_of(
            terminal,
            true,
            stopped,
            None,
            gap,
            Some(&pending),
            &workflows,
            0,
        )
        .unwrap();
        assert_eq!(
            told.text,
            stopped_turn_notice(AgentTurnFailureReasonV1::UsageLimit, true)
                + &session_continuation_addons(gap, &workflows, Some(&pending), 0)
        );
        assert!(told.text.contains("check the deploy"));
        assert!(told.text.contains("wf_abc-123 (review-all)"));
        assert_eq!(told.text.matches("did not carry over").count(), 1);
        assert_eq!(told.text.matches("a cron job due in between").count(), 1);
        // A same-account restart after a new sign-in uses restart wording and
        // still carries the gap and cut-off workflows, without an AccountMove
        // chat notice.
        let same_account = notice_of(
            terminal,
            false,
            Some(AgentTurnFailureReasonV1::AuthenticationFailed),
            None,
            gap,
            None,
            &workflows,
            0,
        )
        .unwrap();
        assert_eq!(
            same_account.title,
            "Continue the turn your previous sign-in stopped"
        );
        assert!(same_account.chat_notice.is_none());
        assert_eq!(
            same_account.text,
            stopped_turn_notice(AgentTurnFailureReasonV1::AuthenticationFailed, false)
                + &session_continuation_addons(gap, &workflows, None, 0)
        );
        let told = notice_of(terminal, true, stopped, None, gap, None, &[], 0).unwrap();
        assert_eq!(
            told.text,
            stopped_turn_notice(AgentTurnFailureReasonV1::UsageLimit, true)
                + &session_continuation_addons(gap, &[], None, 0)
        );
        assert!(!told.text.contains("ScheduleWakeup"));
        let told = notice_of(
            terminal,
            true,
            stopped,
            cron,
            gap,
            Some(&pending),
            &workflows,
            0,
        )
        .unwrap();
        assert_eq!(
            told.title,
            "Continue the turn your previous account stopped"
        );
        assert_eq!(
            told.text,
            format!(
                "{}\n\n{}",
                stopped_turn_notice(AgentTurnFailureReasonV1::UsageLimit, true),
                scheduled_prompts_notice(&prompts, gap, Some(&pending), &workflows, 0)
            )
        );
        assert_eq!(told.text.matches("a cron job due in between").count(), 1);
        assert_eq!(told.text.matches("wf_abc-123").count(), 1);
    }
}
