//! What a chat-runtime Agent's committed conversation says it is doing. A chat
//! runtime has no terminal and no Host state, so its timeline is the one
//! authority for every reader: a schedule deciding whether the agent is idle,
//! and a parent told what its child did. The timeline is provider-neutral, so
//! one reading serves every chat provider.
//!
//! Only committed facts count: the running turn, queued input, open requests,
//! the goal and committed rows. Streamed text belongs to the active turn and is
//! never evidence on its own.
use dure_app::{
    AgentClientMessageIdV1, AgentCloudChangesWaitingV1, AgentCloudResultV1, AgentGoalStatusV1,
    AgentIdV1, AgentInteractionBindingV1, AgentInteractionProfileV1, AgentInteractionRequestIdV1,
    AgentPendingRequestKindV1, AgentQueuedTurnStateV1, AgentRestAfterFailureV1,
    AgentRuntimeBindingAuthorityV1, AgentRuntimeCloseStateV1, AgentRuntimeTransitionStateV1,
    AgentTimelineCursorV1, AgentTimelineItemBodyV1, AgentTimelineItemDraftV1,
    AgentTimelineItemIdV1, AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1,
    AgentTimelinePageV1, AgentTimelineReadDirectionV1, AgentTimelineReadRequestV1,
    AgentTimelineReadV1, AgentTimelineRowV1, AgentTimelineStore, AgentTurnEffectStateV1,
    AgentTurnFailureCauseV1, AgentTurnFailureReasonV1, CODEX_CLOUD_ANSWER_INPUT_PREFIX,
    CodexCloudContactLostV1, DomainStoreErrorV1,
};
use dure_app_sqlite::SqliteDomainStore;
use serde_json::{Value, json};

use crate::ServiceState;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::limit_stop::is_limit;
use crate::runtime_login_failures::{PersonWait, ReattachFailure, wire_reason_code};

/// How much of a conversation one outcome reading takes. A finished turn's
/// row is the newest; its answer is usually just before it.
pub(crate) const OUTCOME_TAIL_ROWS: usize = 64;

/// How long recovery gets to take up a turn that a passing fault cut off.
const TAKEN_UP_WITHIN_MS: i64 = 45_000;

/// What a chat conversation is waiting on, if anything.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConversationAttention {
    None,
    ApprovalRequired,
    InputRequired,
    Error,
}

impl ConversationAttention {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::ApprovalRequired => "approval_required",
            Self::InputRequired => "input_required",
            Self::Error => "error",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ConversationActivity {
    pub(crate) working: bool,
    pub(crate) attention: ConversationAttention,
    /// Nothing would continue the conversation on its own: no turn, queued
    /// input, open question, active goal or wait after a passing fault.
    pub(crate) quiescent: bool,
    pub(crate) last_activity_ms: i64,
    /// The login or the person the error attention waits on
    /// ([`Self::waiting_on_person`]); `None` for any other attention.
    pub(crate) person_wait: Option<PersonWait>,
}

impl ConversationActivity {
    pub(crate) fn from_page(page: &AgentTimelinePageV1) -> Self {
        // Streamed text belongs to the active turn; a stray fragment after
        // the turn ended does not keep a finished agent awake.
        // A lost cloud turn whose answer Dure asks for still works there.
        let working = page.active_turn.is_some()
            || !page.queued_inputs.inputs.is_empty()
            || lost_turn(&page.binding, &page.rows).is_some_and(|lost| lost.awaits_answer);
        let repairing = goes_on_by_itself(page);
        let attention = if page
            .pending_requests
            .iter()
            .any(|pending| pending.request.kind == AgentPendingRequestKindV1::Permission)
        {
            ConversationAttention::ApprovalRequired
        } else if !page.pending_requests.is_empty() {
            ConversationAttention::InputRequired
        } else if !working && page.latest_failure.is_some() && !repairing {
            ConversationAttention::Error
        } else {
            ConversationAttention::None
        };
        let goal_active = page
            .goal
            .as_ref()
            .is_some_and(|goal| goal.status == AgentGoalStatusV1::Active);
        let last_activity_ms = page
            .rows
            .iter()
            .map(|row| row.item.created_at_ms)
            .chain(
                page.latest_failure
                    .iter()
                    .map(|failure| failure.created_at_ms),
            )
            .fold(page.binding.updated_at_ms, i64::max);
        Self {
            working,
            attention,
            quiescent: !working && page.pending_requests.is_empty() && !goal_active && !repairing,
            last_activity_ms,
            person_wait: None,
        }
    }

    /// The reading while runtime recovery or a Resume could not reattach the
    /// conversation's runtime (`failure`, as the runtime registry keeps it;
    /// #2662): on its own login, or at all until a person resumes it.
    /// Nothing takes the input that waits for that runtime until someone
    /// signs in again or resumes it, so the conversation waits on that
    /// error, unless it waits on a person already. Nothing is settled by it:
    /// the input stays queued and the conversation stays not quiescent, so
    /// no reader takes it for idle, finished or ready to sleep, and once a
    /// runtime registers, or the input is withdrawn, it reads as its
    /// timeline says.
    pub(crate) fn waiting_on_person(
        mut self,
        page: &AgentTimelinePageV1,
        failure: Option<ReattachFailure>,
    ) -> Self {
        let (Some(failure), Some(first)) = (failure, page.queued_inputs.inputs.first()) else {
            return self;
        };
        self.working = false;
        if self.attention == ConversationAttention::None {
            self.attention = ConversationAttention::Error;
            self.person_wait = Some(failure.waiting(&first.client_message_id));
        }
        self
    }

    /// The observation added to a chat occurrence's `runtime`. It rides next
    /// to the `schedule_runtime_not_native` code so a client that predates it
    /// keeps reading the occurrence as before.
    pub(crate) fn observation(&self) -> Value {
        activity_observation(self.working, self.attention)
    }

    /// [`Self::observation`] for a schedule's chat occurrence. Beside an
    /// error that is the own login its queued input waits on, it names that
    /// login's code as `reasonCode` (#2662), only one that may go on the
    /// wire, as a Session listing names it. The clients read it as a
    /// sign-in, as for a terminal run (`scheduleRuntimeStatus`), and any
    /// other code as before. Every schedule reader so far ignores a field it
    /// doesn't know, so it reads the error as it did. `dure wait`'s reader of
    /// [`ConversationOutcome::observation`] refuses one, so that leaves it out.
    pub(crate) fn schedule_observation(&self) -> Value {
        let mut value = self.observation();
        if let Some(wait) = self
            .person_wait
            .as_ref()
            .filter(|wait| wire_reason_code(&wait.reason_code))
        {
            value["reasonCode"] = json!(wait.reason_code);
        }
        value
    }
}

fn activity_observation(working: bool, attention: ConversationAttention) -> Value {
    json!({
        "activity": if working { "working" } else { "waiting" },
        "attention": attention.as_str(),
    })
}

/// The newest finished turn a conversation tail holds.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CompletedTurn {
    /// The turn's `TurnCompleted` row.
    pub(crate) item_id: AgentTimelineItemIdV1,
    /// The turn's last assistant message, when the tail holds it.
    pub(crate) final_response: Option<String>,
    /// Where the changes of a cloud agent's turn are, as its parent hears it.
    pub(crate) cloud_result: Option<String>,
}

/// One reading of a chat conversation: its activity and the facts that name
/// each outcome exactly, so the same question, failure or finished turn is
/// recognized again however often it is read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ConversationOutcome {
    pub(crate) activity: ConversationActivity,
    /// The open request behind the attention: the first permission request,
    /// otherwise the first question.
    pub(crate) attention_id: Option<AgentInteractionRequestIdV1>,
    pub(crate) turn_completed: Option<CompletedTurn>,
    /// The failed turn the conversation last ended on.
    pub(crate) latest_failure: Option<AgentTimelineItemIdV1>,
    /// The `SessionExited` row of a provider that ended and has not started
    /// again ([`provider_exit`]). Nothing runs the conversation until a
    /// relaunch starts it, whatever its other facts say.
    pub(crate) provider_exit: Option<AgentTimelineItemIdV1>,
    /// That exit only says a backend start left the Chat ended ([`LEFT_ENDED`]).
    pub(crate) left_ended: bool,
    /// A per-turn client exited, but the binding still accepts input.
    pub(crate) client_exit: Option<(AgentTimelineItemIdV1, String)>,
}

/// Why a Chat's session ended that a backend start found ended with nothing
/// waiting for it, and left so (#3248). The Chat rests as it did before: input
/// given to its conversation starts it, and nothing about it is news to who
/// waits for it.
pub(crate) const LEFT_ENDED: &str = "ended_while_backend_was_down";

impl ConversationOutcome {
    /// The reading of `page`, with the login its runtime could not be
    /// reattached on, or that only a person can start it again, as
    /// `runtimes` keeps it (#2662): what a reader that shows the
    /// conversation's state reads (the activity feed, `dure wait` and the
    /// Run status, child delivery, schedules), so input that waits on that
    /// login or person waits on that error for each of them. The personal
    /// route reads the timeline alone: the turn it holds is that input's.
    pub(crate) fn read(
        page: &AgentTimelinePageV1,
        runtimes: &crate::agent_conversation_api::AgentConversationRuntimeRegistry,
    ) -> Self {
        let mut outcome = Self::from_page(page);
        outcome.activity = outcome
            .activity
            .waiting_on_person(page, runtimes.reattach_failure(&page.binding));
        outcome
    }

    pub(crate) fn from_page(page: &AgentTimelinePageV1) -> Self {
        let activity = ConversationActivity::from_page(page);
        let attention_id = page
            .pending_requests
            .iter()
            .find(|pending| pending.request.kind == AgentPendingRequestKindV1::Permission)
            .or_else(|| page.pending_requests.first())
            .map(|pending| pending.request.request_id.clone());
        let exit = provider_exit(page);
        Self {
            activity,
            attention_id,
            turn_completed: completed_turn(page),
            latest_failure: page
                .latest_failure
                .as_ref()
                .map(|failure| failure.item_id.clone()),
            left_ended: exit.is_some_and(says_left_ended),
            provider_exit: exit.map(|row| row.item.item_id.clone()),
            client_exit: client_exit(&page.binding, &page.rows),
        }
    }

    /// The exit that is news: none for a Chat a backend start left ended at
    /// rest, which reads as it did before its process ended.
    pub(crate) fn exit_to_report(&self) -> Option<&AgentTimelineItemIdV1> {
        self.provider_exit.as_ref().filter(|_| !self.left_ended)
    }

    /// What a client polling the conversation is told, such as `dure wait`.
    /// `turnCompletedSequence` is the newest finished turn's position
    /// ([`latest_turn_completed`]), so a watcher that saw a smaller one in
    /// the same conversation and timeline knows a turn finished since. It is
    /// null when no turn has finished. A provider's reported exit reads as waiting on
    /// an error: the observation has no word of its own for an exit, and the
    /// clients that read it accept only these.
    pub(crate) fn observation(
        &self,
        binding: &AgentInteractionBindingV1,
        latest_turn_completed: Option<i64>,
    ) -> Value {
        let mut value = match self.exit_to_report() {
            Some(_) => activity_observation(false, ConversationAttention::Error),
            None => self.activity.observation(),
        };
        value["state"] = json!("observed");
        value["interactionSessionId"] = json!(binding.interaction_session_id.as_str());
        value["timelineEpoch"] = json!(binding.timeline_epoch.as_str());
        value["quiescent"] = json!(self.activity.quiescent);
        value["turnCompletedSequence"] =
            json!(latest_turn_completed.map(|sequence| sequence.to_string()));
        value
    }
}

/// Where an Agent's chat runtime stands, from its runtime projection.
#[derive(Debug)]
pub(crate) enum ChatRuntime {
    /// It runs on this conversation, or is still being stopped: the
    /// conversation is its state.
    Running(AgentInteractionBindingV1),
    /// A change of runtime from or to chat is in progress.
    Changing(AgentInteractionBindingV1),
    /// The chat runtime hibernated while idle and waits for input to wake it.
    Dormant {
        binding: AgentInteractionBindingV1,
        /// Since when the Agent rests (#3928). `None` for one that ended at
        /// its account's limit and waits for the next one.
        resting_since_ms: Option<i64>,
        /// The failure of its last turn, if that had failed before it rested.
        after_failure: Option<AgentRestAfterFailureV1>,
    },
    /// A change of runtime stopped the source and parked for repair; nothing
    /// runs until a person resumes or repairs it (#2439).
    RepairRequired(AgentInteractionBindingV1),
    /// The chat runtime was stopped.
    Stopped(AgentInteractionBindingV1),
}

impl ChatRuntime {
    /// Whether the Agent rests since a usage limit stopped its last turn.
    pub(crate) fn rests_at_limit(&self) -> bool {
        matches!(self, Self::Dormant { after_failure: Some(failure), .. }
            if failure.reason.is_some_and(is_limit))
    }
}

/// The chat runtime the Agent is on, or `None` while it runs in a terminal
/// or has no managed runtime. It takes no Agent lock; a caller that must not
/// race an operation holds one.
pub(crate) async fn chat_runtime(
    store: &SqliteDomainStore,
    agent_id: &AgentIdV1,
) -> Result<Option<ChatRuntime>, String> {
    let observed = read_from(store, agent_id).await?;
    let resting_since_ms = observed.resting_since_ms();
    let after_failure = observed.resting_failure();
    Ok(match observed {
        AgentRuntimeObservedV1::Stable { authority, .. } => match *authority {
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
                Some(ChatRuntime::Running(binding))
            }
            AgentRuntimeBindingAuthorityV1::NativeCli { .. } => None,
        },
        AgentRuntimeObservedV1::Closed { close, .. } => {
            let stopped = close.state == AgentRuntimeCloseStateV1::Stopped;
            match close.intent.source_authority {
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } if stopped => {
                    Some(ChatRuntime::Stopped(binding))
                }
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
                    Some(ChatRuntime::Running(binding))
                }
                AgentRuntimeBindingAuthorityV1::NativeCli { .. } => None,
            }
        }
        // An Agent that ran on chat once keeps that conversation's record, also
        // while it changes from one terminal to another (it hibernates, or
        // takes another model).
        AgentRuntimeObservedV1::Transitioning { transition, .. }
            if transition.intent.source.interaction_profile
                != AgentInteractionProfileV1::StructuredProtocol
                && transition.intent.target_interaction_profile
                    != AgentInteractionProfileV1::StructuredProtocol =>
        {
            None
        }
        AgentRuntimeObservedV1::Transitioning { transition, .. } => store
            .agent_interaction_for_agent(agent_id)
            .await
            .map_err(|_| "agent_runtime_observation_store_failed".to_string())?
            .map(|binding| {
                if transition.state == AgentRuntimeTransitionStateV1::RepairRequired {
                    ChatRuntime::RepairRequired(binding)
                } else if transition.is_dormant() {
                    ChatRuntime::Dormant {
                        binding,
                        resting_since_ms,
                        after_failure,
                    }
                } else {
                    ChatRuntime::Changing(binding)
                }
            }),
        AgentRuntimeObservedV1::Unmanaged => None,
    })
}

/// The conversation the Agent runs on now, for a client that polls it. `None`
/// while the Agent runs in a terminal, is between runtimes or has no managed
/// runtime; a stopped or repair-parked chat runtime is `stopped`. A read that
/// failed is `unavailable`, never a state of the agent.
pub(crate) async fn observe_agent(state: &ServiceState, agent_id: &AgentIdV1) -> Option<Value> {
    let observed = {
        let _guard = state.agent_operations.acquire(agent_id).await;
        chat_runtime(&state.store, agent_id).await
    };
    let binding = match observed {
        Ok(Some(ChatRuntime::Running(binding))) => binding,
        Ok(Some(
            ChatRuntime::Stopped(_) | ChatRuntime::RepairRequired(_) | ChatRuntime::Dormant { .. },
        )) => {
            return Some(json!({ "state": "stopped" }));
        }
        Ok(Some(ChatRuntime::Changing(_)) | None) => return None,
        Err(code) => return Some(json!({ "state": "unavailable", "errorCode": code })),
    };
    let unavailable = || {
        Some(json!({
            "state": "unavailable",
            "errorCode": "agent_conversation_observation_unavailable",
        }))
    };
    let page = match read_tail(&state.store, &binding, OUTCOME_TAIL_ROWS).await {
        Ok(Some(page)) => page,
        // The conversation moved to another runtime since it was selected.
        Ok(None) => return None,
        Err(_) => return unavailable(),
    };
    let outcome = ConversationOutcome::read(&page, &state.agent_conversation_runtimes);
    if outcome.client_exit.is_some() && outcome.activity.person_wait.is_none() {
        // The observation ended. Released wait clients retry an unavailable
        // read, but settle a stopped observation with an unknown response.
        return Some(json!({ "state": "stopped" }));
    }
    let Ok(latest) = latest_turn_completed(&state.store, &page.binding).await else {
        return unavailable();
    };
    Some(outcome.observation(&page.binding, latest))
}

/// Whether the conversation goes on by itself after the passing fault that cut
/// off its last turn (#4529), so its failure is no error yet: recovery waits
/// with it, sends its turn, or is about to take it up.
fn goes_on_by_itself(page: &AgentTimelinePageV1) -> bool {
    let Some(failure) = &page.latest_failure else {
        return false;
    };
    if failure.reason != AgentTurnFailureReasonV1::ProviderError {
        return false;
    }
    if let Some(recovery) = &page.recovery {
        return recovery.stopped.is_none()
            && !matches!(
                recovery.turn_state,
                Some(AgentTurnEffectStateV1::Failed | AgentTurnEffectStateV1::Uncertain)
            );
    }
    let recent = crate::now_ms()
        .is_ok_and(|now_ms| now_ms.saturating_sub(failure.created_at_ms) < TAKEN_UP_WITHIN_MS);
    recent
        && page
            .rows
            .iter()
            .position(|row| row.item.item_id == failure.item_id)
            .is_some_and(|failed| {
                let turn = &page.rows[failed].item.client_message_id;
                page.rows[..failed]
                    .iter()
                    .rev()
                    .filter(|row| row.item.client_message_id == *turn)
                    .find_map(|row| AgentTurnFailureCauseV1::read(&row.item.body))
                    .is_some_and(|cause| cause.passing().is_some())
            })
}

/// Codex Cloud's exec session belongs to one turn. Its exit and the
/// binding's readiness are committed together. Never infer a disconnect
/// from the words of a message, or carry it past the next input. A turn whose
/// answer Dure asks for has not ended for anyone.
fn client_exit(
    binding: &AgentInteractionBindingV1,
    rows: &[AgentTimelineRowV1],
) -> Option<(AgentTimelineItemIdV1, String)> {
    lost_turn(binding, rows)
        .filter(|lost| !lost.awaits_answer)
        .map(|lost| lost.report())
}

/// The cloud turn a conversation's newest rows lost contact with.
pub(crate) struct LostTurn<'a> {
    pub(crate) exit: &'a AgentTimelineItemDraftV1,
    cause: String,
    resumable: bool,
    /// Dure asks the cloud thread for the answer, or is about to.
    pub(crate) awaits_answer: bool,
    /// The input that asks for it, once it is in the conversation.
    pub(crate) question: Option<&'a AgentClientMessageIdV1>,
}

impl LostTurn<'_> {
    /// What is told of it once nobody asks for its answer any more. Its row
    /// leaves out what to do next.
    fn report(&self) -> (AgentTimelineItemIdV1, String) {
        let unasked = CodexCloudContactLostV1::new(&self.cause, self.resumable);
        (self.exit.item_id.clone(), unasked.reason)
    }
}

pub(crate) fn lost_turn<'a>(
    binding: &AgentInteractionBindingV1,
    rows: &'a [AgentTimelineRowV1],
) -> Option<LostTurn<'a>> {
    use AgentTimelineItemBodyV1::Lifecycle;
    if binding.provider_id.as_str() != "codex" {
        return None;
    }
    let last = rows
        .iter()
        .rposition(|row| matches!(row.item.body, Lifecycle { .. }))?;
    let ready = &rows[last].item;
    let exit = &rows[..last].last()?.item;
    if !matches!(
        ready.body,
        Lifecycle {
            state: AgentTimelineLifecycleStateV1::SessionReady,
            ..
        }
    ) || ready.turn_id != exit.turn_id
        || ready.client_message_id != exit.client_message_id
    {
        return None;
    }
    let lost = exit.codex_cloud_client_exit(&binding.provider_id)?;
    let question = rows[last + 1..]
        .iter()
        .rev()
        .filter(|row| {
            row.item
                .client_message_id
                .as_ref()
                .is_some_and(|id| id.as_str().starts_with(CODEX_CLOUD_ANSWER_INPUT_PREFIX))
        })
        .find_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::QueuedInput { state } => {
                Some((state, row.item.client_message_id.as_ref()?))
            }
            _ => None,
        });
    Some(LostTurn {
        exit,
        cause: lost.cause,
        resumable: lost.resumable,
        awaits_answer: lost.followed
            && question.is_none_or(|(state, _)| *state == AgentQueuedTurnStateV1::Queued),
        question: question.map(|(_, id)| id),
    })
}

/// The queue commits its dispatch and TurnStarted together. A lead polling
/// after that commit can still hear what happened just before it, without
/// making the new turn itself read as exited.
pub(crate) fn client_exit_before_queued_turn(
    page: &AgentTimelinePageV1,
) -> Option<(AgentTimelineItemIdV1, String)> {
    use AgentTimelineItemBodyV1::{Lifecycle, QueuedInput};
    if page.binding.provider_id.as_str() != "codex" {
        return None;
    }
    let start = page.rows.iter().rposition(|row| {
        matches!(
            row.item.body,
            Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnStarted,
                ..
            }
        )
    })?;
    let (dispatch, before) = page.rows[..start].split_last()?;
    if !matches!(
        dispatch.item.body,
        QueuedInput {
            state: dure_app::AgentQueuedTurnStateV1::Dispatched
        }
    ) || dispatch.item.client_message_id != page.rows[start].item.client_message_id
    {
        return None;
    }
    // The question for the lost answer is the one turn that brings it.
    let asks = page.rows[start]
        .item
        .client_message_id
        .as_ref()
        .is_some_and(|id| id.as_str().starts_with(CODEX_CLOUD_ANSWER_INPUT_PREFIX));
    lost_turn(&page.binding, before)
        .filter(|_| !asks)
        .map(|lost| lost.report())
}

fn completed_turn(page: &AgentTimelinePageV1) -> Option<CompletedTurn> {
    let index = page.rows.iter().rposition(|row| {
        matches!(
            row.item.body,
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnCompleted,
                ..
            }
        )
    })?;
    let completed = &page.rows[index];
    // The answer is the turn's own: the search stops where the turn began,
    // so a turn that only ran tools never reports an earlier turn's text.
    let turn = || {
        page.rows[..index]
            .iter()
            .rev()
            .take_while(|row| !starts_or_ends_turn(&row.item.body))
    };
    let final_response = turn().find_map(|row| match &row.item.body {
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::Assistant,
            markdown,
        } => Some(markdown.clone()),
        _ => None,
    });
    Some(CompletedTurn {
        item_id: completed.item.item_id.clone(),
        final_response,
        cloud_result: turn().find_map(|row| {
            let body = &row.item.body;
            AgentCloudResultV1::read(body)
                .map(|result| result.summary())
                .or_else(|| Some(AgentCloudChangesWaitingV1::read(body)?.summary()))
        }),
    })
}

/// The provider behind the conversation has ended: of the tail's
/// `SessionReady` and `SessionExited` rows, the newest is its exit. A
/// relaunched provider records its start as soon as it is up, which ends the
/// episode, so an exit that lasts stays at the end of the tail. The desktop
/// reads the same fact (`observedProviderExit`).
fn provider_exit(page: &AgentTimelinePageV1) -> Option<&AgentTimelineRowV1> {
    let newest = page.rows.iter().rev().find(|row| {
        matches!(
            row.item.body,
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::SessionReady
                    | AgentTimelineLifecycleStateV1::SessionExited,
                ..
            }
        )
    })?;
    matches!(
        newest.item.body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::SessionExited,
            ..
        }
    )
    .then_some(newest)
}

fn says_left_ended(exit: &AgentTimelineRowV1) -> bool {
    let AgentTimelineItemBodyV1::Lifecycle {
        detail: Some(detail),
        ..
    } = &exit.item.body
    else {
        return false;
    };
    serde_json::from_str::<Value>(detail).is_ok_and(|detail| detail["reason"] == LEFT_ENDED)
}

fn starts_or_ends_turn(body: &AgentTimelineItemBodyV1) -> bool {
    match body {
        AgentTimelineItemBodyV1::Message { role, .. } => *role == AgentTimelineMessageRoleV1::User,
        AgentTimelineItemBodyV1::Lifecycle { state, .. } => matches!(
            state,
            AgentTimelineLifecycleStateV1::TurnStarted
                | AgentTimelineLifecycleStateV1::TurnCompleted
                | AgentTimelineLifecycleStateV1::TurnFailed
                | AgentTimelineLifecycleStateV1::TurnCanceled
        ),
        _ => false,
    }
}

/// How much of a conversation [`cloud_turn_unconfirmed`] reads: as much as
/// the desktop reads for the same question (`agentChatSessionRuntime.ts`).
pub(crate) const CLOUD_TURN_ROWS: usize = 32;

/// Whether Dure doesn't know how the last turn of the conversation's Agent
/// ended, which `in_cloud` says runs in a cloud: its client can be gone while
/// that turn still runs there. The desktop keeps an ended Agent's row by the
/// same rule (`observedCloudTurnUnconfirmed` in
/// `src/lib/agents/chat/observedRuntimeFacts.ts`), held with this one to
/// `testdata/cloud-turn-unconfirmed-v1.json`.
pub(crate) fn cloud_turn_unconfirmed(page: &AgentTimelinePageV1, in_cloud: bool) -> bool {
    (in_cloud && (page.active_turn.is_some() || remote_turn_unconfirmed(page)))
        || last_turn_lost_contact(page)
}

/// Whether contact with the cloud was lost in the last turn. The session a
/// loss makes ready again, and Dure's waiting question for the answer, leave
/// it so; a turn or a message after it settles it.
fn last_turn_lost_contact(page: &AgentTimelinePageV1) -> bool {
    page.rows
        .iter()
        .rev()
        .find_map(|AgentTimelineRowV1 { item, .. }| {
            let lost = item.codex_cloud_client_exit(&page.binding.provider_id);
            (lost.is_some() || starts_or_ends_turn(&item.body)).then_some(lost.is_some())
        })
        .unwrap_or(false)
}

/// Whether the remote CLI of an Antigravity cloud left the status of its
/// newest turn, which runs no more, unknown: only that turn's own evidence
/// counts (`remoteCloudSession` in `cli/lib/contracts/remote-cloud.mjs`).
fn remote_turn_unconfirmed(page: &AgentTimelinePageV1) -> bool {
    use AgentTimelineItemBodyV1::{Lifecycle, Message, ProviderEvidence};
    if page.binding.provider_id.as_str() != "antigravity" {
        return false;
    }
    let turn = page
        .rows
        .iter()
        .rev()
        .find_map(|row| row.item.turn_id.as_ref());
    let bodies = || {
        page.rows
            .iter()
            .rev()
            .filter(|row| turn.is_some() && row.item.turn_id.as_ref() == turn)
            .map(|row| &row.item.body)
    };
    let evidence = bodies().find_map(|body| match body {
        ProviderEvidence {
            namespace,
            kind,
            value,
        } if namespace == "antigravity" && kind == "cloud_delivery" => Some(value),
        _ => None,
    });
    let Some(evidence) = evidence else {
        return true;
    };
    if matches!(
        evidence["delivery"].as_str(),
        Some("blocked" | "waiting_owner")
    ) {
        return false;
    }
    let ended = bodies().find_map(|body| match body {
        Lifecycle { state, .. } => Some(state),
        _ => None,
    });
    let answered = || {
        bodies()
            .find_map(|body| match body {
                Message {
                    role: AgentTimelineMessageRoleV1::Assistant,
                    markdown,
                } => Some(!markdown.trim().is_empty()),
                _ => None,
            })
            .unwrap_or(false)
    };
    let known = page.binding.provider_conversation_ref.is_some()
        && match ended {
            Some(AgentTimelineLifecycleStateV1::TurnCompleted) => answered(),
            Some(AgentTimelineLifecycleStateV1::TurnCanceled) => true,
            _ => false,
        };
    !known
}

/// The newest `limit` rows of the binding's conversation, or `None` when the
/// conversation no longer belongs to this exact binding.
pub(crate) async fn read_tail(
    store: &SqliteDomainStore,
    binding: &AgentInteractionBindingV1,
    limit: usize,
) -> Result<Option<AgentTimelinePageV1>, DomainStoreErrorV1> {
    let read = store
        .read_agent_timeline(&AgentTimelineReadRequestV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            direction: AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit,
        })
        .await?;
    Ok(match read {
        AgentTimelineReadV1::Page { page }
            if page.binding.interaction_session_id == binding.interaction_session_id
                && page.binding.runtime == binding.runtime =>
        {
            Some(*page)
        }
        _ => None,
    })
}

/// The newest finished turn of the binding's conversation, however far back
/// it is, for a reading whose tail holds none: a long turn since, or one a
/// resume lost, leaves it behind the tail. `None` when no turn has finished,
/// or the conversation moved to another runtime.
pub(crate) async fn completed_turn_behind(
    store: &SqliteDomainStore,
    binding: &AgentInteractionBindingV1,
) -> Result<Option<CompletedTurn>, DomainStoreErrorV1> {
    let Some(sequence) = latest_turn_completed(store, binding).await? else {
        return Ok(None);
    };
    let read = store
        .read_agent_timeline(&AgentTimelineReadRequestV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            direction: AgentTimelineReadDirectionV1::Before,
            cursor: Some(AgentTimelineCursorV1 {
                epoch: binding.timeline_epoch.clone(),
                sequence: sequence + 1,
            }),
            limit: OUTCOME_TAIL_ROWS,
        })
        .await?;
    Ok(match read {
        AgentTimelineReadV1::Page { page } if page.binding.runtime == binding.runtime => {
            completed_turn(&page)
        }
        _ => None,
    })
}

/// The row of the newest finished turn in the binding's timeline, however
/// far back it is; `None` when no turn has finished there. It grows exactly
/// when a turn finishes, the way a Host's completed-turn count does, so a
/// reader that compares two values sees each finished turn once however long
/// the turn ran.
pub(crate) async fn latest_turn_completed(
    store: &SqliteDomainStore,
    binding: &AgentInteractionBindingV1,
) -> Result<Option<i64>, DomainStoreErrorV1> {
    Ok(store
        .latest_agent_turn_completed(&binding.interaction_session_id)
        .await?
        .filter(|cursor| cursor.epoch == binding.timeline_epoch)
        .map(|cursor| cursor.sequence))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::{
        AgentClientMessageIdV1, AgentExecutionProfileV1, AgentIdV1, AgentInteractionSessionIdV1,
        AgentPendingRequestDraftV1, AgentPendingRequestV1, AgentProviderRuntimeFenceV1,
        AgentQueuedInputPageV1, AgentTimelineActiveTurnV1, AgentTimelineCursorV1,
        AgentTimelineEpochV1, AgentTimelineFailureV1, AgentTimelineItemDraftV1, AgentTimelineRowV1,
        AgentTurnFailureReasonV1, AgentTurnIdV1, ProviderIdV1,
    };

    fn page(bodies: Vec<AgentTimelineItemBodyV1>) -> AgentTimelinePageV1 {
        let binding = AgentInteractionBindingV1 {
            schema_version: 1,
            interaction_session_id: AgentInteractionSessionIdV1::new("interaction-1").unwrap(),
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            provider_conversation_ref: Some("conversation-1".into()),
            runtime: AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-1".into(),
                provider_epoch: "provider-1".into(),
            },
            timeline_epoch: AgentTimelineEpochV1::new("timeline-1").unwrap(),
            binding_revision: 1,
            history_complete: true,
            created_at_ms: 10,
            updated_at_ms: 10,
        };
        let rows: Vec<_> = bodies
            .into_iter()
            .enumerate()
            .map(|(index, body)| {
                let sequence = i64::try_from(index).unwrap() + 1;
                AgentTimelineRowV1 {
                    cursor: AgentTimelineCursorV1 {
                        epoch: binding.timeline_epoch.clone(),
                        sequence,
                    },
                    item: AgentTimelineItemDraftV1 {
                        item_id: AgentTimelineItemIdV1::new(format!("item-{sequence}")).unwrap(),
                        turn_id: None,
                        client_message_id: None,
                        provider_message_id: None,
                        body,
                        created_at_ms: 20 + sequence,
                    },
                }
            })
            .collect();
        AgentTimelinePageV1 {
            final_cursor: AgentTimelineCursorV1 {
                epoch: binding.timeline_epoch.clone(),
                sequence: i64::try_from(rows.len()).unwrap(),
            },
            rows,
            live_text: Vec::new(),
            pending_requests: Vec::new(),
            active_turn: None,
            latest_failure: None,
            recovery: None,
            goal: None,
            queued_inputs: AgentQueuedInputPageV1 {
                interaction_session_id: binding.interaction_session_id.clone(),
                inputs: Vec::new(),
                next_after: None,
            },
            has_more: false,
            binding,
        }
    }

    fn lifecycle(state: AgentTimelineLifecycleStateV1) -> AgentTimelineItemBodyV1 {
        AgentTimelineItemBodyV1::Lifecycle {
            state,
            detail: None,
        }
    }

    fn message(role: AgentTimelineMessageRoleV1, markdown: &str) -> AgentTimelineItemBodyV1 {
        AgentTimelineItemBodyV1::Message {
            role,
            markdown: markdown.into(),
        }
    }

    fn turn(answer: Option<&str>) -> Vec<AgentTimelineItemBodyV1> {
        let mut rows = vec![
            message(AgentTimelineMessageRoleV1::User, "Fix it"),
            lifecycle(AgentTimelineLifecycleStateV1::TurnStarted),
        ];
        if let Some(answer) = answer {
            rows.push(message(AgentTimelineMessageRoleV1::Assistant, "Looking"));
            rows.push(AgentTimelineItemBodyV1::Reasoning {
                text: "thinking".into(),
            });
            rows.push(message(AgentTimelineMessageRoleV1::Assistant, answer));
        }
        rows.push(lifecycle(AgentTimelineLifecycleStateV1::TurnCompleted));
        rows
    }

    fn pending(
        id: &str,
        kind: AgentPendingRequestKindV1,
        page: &AgentTimelinePageV1,
    ) -> AgentPendingRequestV1 {
        AgentPendingRequestV1 {
            interaction_session_id: page.binding.interaction_session_id.clone(),
            runtime: page.binding.runtime.clone(),
            request: AgentPendingRequestDraftV1 {
                request_id: AgentInteractionRequestIdV1::new(id).unwrap(),
                kind,
                turn_id: None,
                client_message_id: AgentClientMessageIdV1::new("message-1").unwrap(),
                payload: json!({}),
                created_at_ms: 40,
            },
        }
    }

    /// Held with the desktop's `observedCloudTurnUnconfirmed` to one list of
    /// cases, so the phone and the desktop keep the same rows (#4607).
    #[test]
    fn an_unconfirmed_cloud_turn_reads_as_on_the_desktop() {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Vectors {
            schema_version: u8,
            cases: Vec<Case>,
        }
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Case {
            case: String,
            cloud: bool,
            provider_id: ProviderIdV1,
            provider_conversation_ref: Option<String>,
            active_turn: Option<AgentTimelineActiveTurnV1>,
            rows: Vec<Row>,
            unconfirmed: bool,
        }
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Row {
            turn_id: Option<AgentTurnIdV1>,
            client_message_id: Option<AgentClientMessageIdV1>,
            body: AgentTimelineItemBodyV1,
        }
        let vectors: Vectors = serde_json::from_str(include_str!(
            "../../testdata/cloud-turn-unconfirmed-v1.json"
        ))
        .unwrap();
        assert_eq!(vectors.schema_version, 1);
        let differ: Vec<_> = vectors
            .cases
            .into_iter()
            .filter_map(|case| {
                let bodies = case.rows.iter().map(|row| row.body.clone()).collect();
                let mut page = page(bodies);
                page.binding.provider_id = case.provider_id;
                page.binding.provider_conversation_ref = case.provider_conversation_ref;
                page.active_turn = case.active_turn;
                for (row, given) in page.rows.iter_mut().zip(case.rows) {
                    row.item.turn_id = given.turn_id;
                    row.item.client_message_id = given.client_message_id;
                }
                (cloud_turn_unconfirmed(&page, case.cloud) != case.unconfirmed).then_some(case.case)
            })
            .collect();
        assert_eq!(differ, Vec::<String>::new());
    }

    #[test]
    fn a_finished_turn_is_named_by_its_row_and_carries_its_last_answer() {
        let finished = page(turn(Some("Done: https://github.com/o/r/pull/1")));
        let outcome = ConversationOutcome::from_page(&finished);
        assert!(outcome.activity.quiescent);
        assert_eq!(outcome.activity.attention, ConversationAttention::None);
        assert_eq!(
            outcome.turn_completed,
            Some(CompletedTurn {
                item_id: AgentTimelineItemIdV1::new("item-6").unwrap(),
                final_response: Some("Done: https://github.com/o/r/pull/1".into()),
                cloud_result: None,
            })
        );
        assert_eq!(outcome.attention_id, None);
        assert_eq!(outcome.latest_failure, None);
    }

    #[test]
    fn a_turn_without_an_answer_never_reports_an_earlier_turns_text() {
        let mut rows = turn(Some("First answer"));
        rows.extend(turn(None));
        let outcome = ConversationOutcome::from_page(&page(rows));
        let completed = outcome.turn_completed.unwrap();
        assert_eq!(completed.item_id.as_str(), "item-9");
        assert_eq!(completed.final_response, None);

        // A tail that starts inside the turn still finds the answer it holds.
        let tail = turn(Some("Answer"))[2..].to_vec();
        assert_eq!(
            ConversationOutcome::from_page(&page(tail))
                .turn_completed
                .unwrap()
                .final_response
                .as_deref(),
            Some("Answer")
        );
    }

    #[test]
    fn a_watcher_sees_the_newest_finished_turn_by_its_position() {
        let mut rows = turn(Some("First answer"));
        rows.extend(turn(Some("Second answer")));
        let finished = page(rows);
        assert_eq!(
            ConversationOutcome::from_page(&finished).observation(&finished.binding, Some(12)),
            json!({
                "state": "observed",
                "interactionSessionId": "interaction-1",
                "timelineEpoch": "timeline-1",
                "activity": "waiting",
                "attention": "none",
                "quiescent": true,
                "turnCompletedSequence": "12",
            })
        );

        // A conversation that has finished no turn has no position.
        let mut running = page(vec![
            message(AgentTimelineMessageRoleV1::User, "Fix it"),
            lifecycle(AgentTimelineLifecycleStateV1::TurnStarted),
        ]);
        running.active_turn = Some(AgentTimelineActiveTurnV1 {
            turn_id: AgentTurnIdV1::new("turn-1").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("message-1").unwrap(),
        });
        let observed = ConversationOutcome::from_page(&running).observation(&running.binding, None);
        assert_eq!(observed["activity"], "working");
        assert_eq!(observed["quiescent"], false);
        assert_eq!(observed["turnCompletedSequence"], Value::Null);
    }

    #[test]
    fn an_active_turn_is_working_and_not_quiescent() {
        let mut running = page(turn(Some("Earlier answer")));
        running.active_turn = Some(AgentTimelineActiveTurnV1 {
            turn_id: AgentTurnIdV1::new("turn-2").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("message-2").unwrap(),
        });
        let outcome = ConversationOutcome::from_page(&running);
        assert!(outcome.activity.working);
        assert!(!outcome.activity.quiescent);
    }

    #[test]
    fn open_requests_name_the_one_a_person_must_answer() {
        let mut asking = page(Vec::new());
        asking.pending_requests = vec![
            pending("question-1", AgentPendingRequestKindV1::Question, &asking),
            pending(
                "permission-2",
                AgentPendingRequestKindV1::Permission,
                &asking,
            ),
        ];
        let outcome = ConversationOutcome::from_page(&asking);
        assert_eq!(
            outcome.activity.attention,
            ConversationAttention::ApprovalRequired
        );
        assert_eq!(outcome.attention_id.unwrap().as_str(), "permission-2");
        assert!(!outcome.activity.quiescent);

        asking.pending_requests.truncate(1);
        let outcome = ConversationOutcome::from_page(&asking);
        assert_eq!(
            outcome.activity.attention,
            ConversationAttention::InputRequired
        );
        assert_eq!(outcome.attention_id.unwrap().as_str(), "question-1");
    }

    #[test]
    fn a_failed_turn_is_named_by_its_failure() {
        let mut failed = page(vec![
            message(AgentTimelineMessageRoleV1::User, "Fix it"),
            lifecycle(AgentTimelineLifecycleStateV1::TurnStarted),
            lifecycle(AgentTimelineLifecycleStateV1::TurnFailed),
        ]);
        failed.latest_failure = Some(AgentTimelineFailureV1 {
            item_id: AgentTimelineItemIdV1::new("item-3").unwrap(),
            created_at_ms: 23,
            reason: AgentTurnFailureReasonV1::ProviderError,
            user_input: Some("Fix it".into()),
        });
        let outcome = ConversationOutcome::from_page(&failed);
        assert_eq!(outcome.activity.attention, ConversationAttention::Error);
        assert_eq!(outcome.latest_failure.unwrap().as_str(), "item-3");
        assert_eq!(outcome.turn_completed, None);
    }

    /// A turn that a passing fault cut off is no error while Dure repairs it
    /// (#4529): from the failure on, until recovery stops.
    #[test]
    fn a_turn_that_goes_on_after_a_passing_fault_is_no_error() {
        let now_ms = crate::now_ms().unwrap();
        let cut = |status, created_at_ms| {
            let cause = AgentTurnFailureCauseV1 {
                error: Some("server_error".into()),
                status,
                required_runtime_version: None,
            };
            let mut cut = page(vec![
                message(AgentTimelineMessageRoleV1::User, "Fix it"),
                lifecycle(AgentTimelineLifecycleStateV1::TurnStarted),
                cause.into_body("provider.claude"),
                lifecycle(AgentTimelineLifecycleStateV1::TurnFailed),
            ]);
            cut.latest_failure = Some(AgentTimelineFailureV1 {
                item_id: cut.rows[3].item.item_id.clone(),
                created_at_ms,
                reason: AgentTurnFailureReasonV1::ProviderError,
                user_input: Some("Fix it".into()),
            });
            cut
        };
        let shown = |page: &AgentTimelinePageV1| {
            let activity = ConversationActivity::from_page(page);
            (activity.attention, activity.quiescent)
        };
        let waits = (ConversationAttention::None, false);
        let failed = (ConversationAttention::Error, true);
        assert_eq!(shown(&cut(None, now_ms)), waits);
        assert_eq!(shown(&cut(Some(400), now_ms)), failed);
        assert_eq!(shown(&cut(None, now_ms - 60_000)), failed);
        let mut held = cut(None, now_ms - 60_000);
        for (stopped, turn_state, expected) in [
            (None, None, waits),
            (Some(dure_app::AgentRecoveryStopV1::Exhausted), None, failed),
            (None, Some(AgentTurnEffectStateV1::Failed), failed),
        ] {
            held.recovery = Some(dure_app::AgentRecoveryObservationV1 {
                attempt_id: "recovery-1".into(),
                failure_item_id: held.rows[3].item.item_id.clone(),
                target: None,
                resume_at_ms: Some(now_ms),
                stopped,
                turn_state,
                created_at_ms: now_ms,
            });
            assert_eq!(shown(&held), expected);
        }
    }

    fn exited(detail: &str) -> AgentTimelineItemBodyV1 {
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::SessionExited,
            detail: Some(detail.into()),
        }
    }

    #[test]
    fn the_newest_session_row_says_whether_the_provider_exited() {
        // A tail without a session row says nothing about the provider.
        assert_eq!(
            ConversationOutcome::from_page(&page(turn(Some("Done")))).provider_exit,
            None
        );

        // An exit after a finished turn ends the session; the turn is still
        // its newest answer.
        let mut rows = vec![lifecycle(AgentTimelineLifecycleStateV1::SessionReady)];
        rows.extend(turn(Some("Tests run in the background")));
        rows.push(exited(
            r#"{"reason":"sdk_stream_failed:initialize_cwd_mismatch"}"#,
        ));
        let outcome = ConversationOutcome::from_page(&page(rows.clone()));
        assert_eq!(outcome.provider_exit.unwrap().as_str(), "item-8");
        assert_eq!(outcome.turn_completed.unwrap().item_id.as_str(), "item-7");

        // A relaunched provider's start ends that episode.
        rows.push(lifecycle(AgentTimelineLifecycleStateV1::SessionReady));
        assert_eq!(
            ConversationOutcome::from_page(&page(rows)).provider_exit,
            None
        );

        // The exit a backend start wrote for a Chat it left ended is no news.
        let mut left = turn(Some("Done"));
        left.push(exited(&json!({ "reason": LEFT_ENDED }).to_string()));
        let outcome = ConversationOutcome::from_page(&page(left));
        assert!(outcome.provider_exit.is_some());
        assert_eq!(outcome.exit_to_report(), None);

        // An exit inside a turn ends the session too.
        let inside = page(vec![
            lifecycle(AgentTimelineLifecycleStateV1::SessionReady),
            message(AgentTimelineMessageRoleV1::User, "Fix it"),
            lifecycle(AgentTimelineLifecycleStateV1::TurnStarted),
            exited(r#"{"code":76,"signal":null}"#),
        ]);
        let outcome = ConversationOutcome::from_page(&inside);
        assert_eq!(outcome.provider_exit.unwrap().as_str(), "item-4");
        assert_eq!(outcome.turn_completed, None);
    }

    #[test]
    fn a_watcher_reads_an_exited_provider_as_waiting_on_an_error() {
        let mut rows = turn(Some("Tests run in the background"));
        rows.push(exited(r#"{"code":76,"signal":null}"#));
        let ended = page(rows);
        assert_eq!(
            ConversationOutcome::from_page(&ended).observation(&ended.binding, Some(6)),
            json!({
                "state": "observed",
                "interactionSessionId": "interaction-1",
                "timelineEpoch": "timeline-1",
                "activity": "waiting",
                "attention": "error",
                "quiescent": true,
                "turnCompletedSequence": "6",
            })
        );
        // The conversation's own activity, which the desktop and schedules
        // read, is unchanged.
        let outcome = ConversationOutcome::from_page(&ended);
        assert_eq!(outcome.activity.attention, ConversationAttention::None);
        assert!(outcome.activity.quiescent);
    }
}
