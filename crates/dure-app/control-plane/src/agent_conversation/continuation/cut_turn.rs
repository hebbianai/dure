//! A turn its runtime's replacement cut off is told once (#3099). When a
//! Chat's provider ended inside a turn, as in a crash, after an attach it
//! refused for too long, or on an update from a backend older than 0.2.147,
//! the replacement closes the turn as `runtime_replaced` and the new runtime
//! resumes the conversation. The agent was never told, so it waited until
//! the person wrote. Once the new runtime takes input, the conversation is
//! given Dure's own input, as after an account move (#2790): its last turn
//! was cut off, its commands ended, and what its last step was.
//!
//! It is told only while the conversation still stands where the cut left
//! it: no turn runs, nothing is queued, the person hasn't written since and
//! its session hasn't ended since. A turn this input started is never told
//! of again when it is cut too, and a cut from more than an hour ago is not
//! told: the agent's work has moved on, or the person's has.
//!
//! This input is input like any other to the store: when its own provider's
//! process ended before reading it, the store gives it again once, as it
//! does the messages below, unless it holds such messages (the last two
//! paragraphs).
//!
//! A cut turn whose provider's process ended with nothing in it but the
//! message that began it, and messages steered into it since, is not told of
//! (#3633): its provider had taken them, so they read as sent, and a
//! provider that froze before it ended never read them. The store queued
//! each again under its second ID in the replacement's own transaction
//! (`requeue_unread_on`), so the new runtime's next turn begins with the
//! first, and that is all the agent hears of the cut, also once its sender
//! withdrew it from the queue.
//!
//! Where the store did not, because no exit status of the provider's process
//! says that the messages went unread, the turn still held nothing but the
//! person's messages, and nothing shows that the agent began on them. The
//! notice of the cut then holds each, whole and in the order sent
//! ([`dure_app::cut_notice_with_messages`]), and is given under the second
//! ID of the message that began the turn: the conversation shows messages
//! queued again, once ([`dure_app::input_shown_once`]), and the notice's own
//! words are the agent's ([`dure_app::without_cut_notice`]).
//!
//! The notice is one input, so it holds every message of the turn or none.
//! Only messages their provider acknowledged are given so: the sender of any
//! other was not told that it was delivered, and the store never sends such
//! a message again by itself. A turn that held a notice of Dure's own, or a
//! prompt its provider dropped, is told of in the plain words
//! ([`dure_app::cut_turn_only_messages`]). A message its sender deleted
//! while the turn held it is no message of the turn any more (#4937): the
//! notice leaves it out, takes the second ID of the first that is left, and
//! is not given where none is. One deleted while the notice still waits
//! leaves it then ([`leave_out_withdrawn`], #5005). A second ID has none of its own,
//! so the store does not queue this notice again, and when the turn it began
//! or joined is cut too, the agent is told of that cut in the plain words,
//! once.

use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentCancelQueuedTurnV1, AgentClientMessageIdV1, AgentIdV1,
    AgentInteractionBindingV1, AgentInteractionSessionIdV1, AgentNoticeV1, AgentQueuedInputRouteV1,
    AgentQueuedTurnStateV1, AgentQueuedTurnStore as _, AgentTimelineItemBodyV1,
    AgentTimelineLifecycleStateV1, AgentTimelineLiveTextV1, AgentTimelineMessageRoleV1,
    AgentTimelinePageV1, AgentTimelineReadDirectionV1, AgentTimelineReadRequestV1,
    AgentTimelineReadV1, AgentTimelineRowV1, AgentTimelineStore as _, AgentTurnEffectStateV1,
    AgentTurnFailureReasonV1, CODEX_CLOUD_ANSWER_INPUT_PREFIX,
};
use dure_app_sqlite::SqliteDomainStore;
use sha2::{Digest, Sha256};

use super::super::Admission;
use super::Stalled;
use crate::agent_conversation_api::AgentConversationApiErrorV1;
use crate::agent_conversation_outcome::lost_turn;
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds, input_intent};
use crate::agent_runtime_transition_apply::newest_step;
use crate::{ServiceState, now_ms};

/// The newest rows read for the cut: its end, what came after, and the steps
/// before it.
const TAIL_ROWS: usize = 64;
/// How long after its cut a turn is told of.
const TOLD_WITHIN_MS: i64 = 60 * 60 * 1000;
/// How long after a lost cloud turn Dure asks for its answer.
const ASKED_WITHIN_MS: i64 = 24 * 60 * 60 * 1000;

/// How soon the loop looks whether the last try came to anything.
const LAST_TRY_RECHECK_MS: i64 = 60 * 1000;
/// The last step's line, in characters.
const STEP_CHARS: usize = 200;
/// What the input that tells a cut turn starts with, its turn's ID too.
const INPUT_PREFIX: &str = "cut-turn-";

/// A cut turn to tell: the input that tells it alone, its last step, when it
/// started, or, when its start is past the rows read, the oldest it may
/// have, and its messages when it held nothing else.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Cut {
    pub(crate) input_id: String,
    step: Option<(&'static str, String)>,
    since_ms: i64,
    given_again: Option<GivenAgain>,
}

/// The messages of a cut turn which held nothing else, oldest first and each
/// with its ID, and the second ID they are given again under: that of the
/// first, which began the turn unless its sender deleted that one.
#[derive(Debug, Eq, PartialEq)]
struct GivenAgain {
    again: String,
    messages: Vec<(AgentClientMessageIdV1, String)>,
}

impl Cut {
    /// The input that tells the cut, as its ID and what the agent reads. A
    /// turn that held nothing but messages is told with them, under the
    /// second ID of the first. Messages that do not fit beside the notice's
    /// words are never cut: the agent is pointed at the conversation.
    fn input(self) -> (String, String) {
        let Some(given) = self.given_again else {
            return (self.input_id, text(self.step.as_ref()));
        };
        let messages: Vec<&str> = given
            .messages
            .iter()
            .map(|(_, text)| text.as_str())
            .collect();
        match (text_with_messages(&messages), messages.len()) {
            (Some(text), _) => (given.again, text),
            (None, 1) => (self.input_id, MESSAGE_TOO_LONG.into()),
            (None, _) => (self.input_id, MESSAGES_TOO_LONG.into()),
        }
    }
}

/// Tells the conversation of the turn its runtime's replacement cut off, if
/// it still stands there. True once its notice is given.
pub(super) async fn tell(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> Result<bool, Stalled> {
    // Only a runtime that takes input now is told: this never starts one.
    if state.agent_conversation_runtimes.resolve(binding).is_err() {
        return Ok(false);
    }
    let now = now_ms().map_err(|_| Stalled::owed("agent_conversation_clock_unavailable"))?;
    let Some(cut) = cut_to_tell(&state.store, binding, now).await? else {
        return Ok(false);
    };
    // Given with the messages of the turn, it shows as those.
    let plain = cut.input_id.clone();
    let (input_id, markdown) = cut.input();
    let chat_notice = (input_id == plain).then(AgentNoticeV1::cut_turn);
    AgentInbox::Conversation(binding.clone())
        .deliver(
            state,
            InboxMessage {
                ids: InboxMessageIds {
                    interaction_id: format!("message.{input_id}"),
                    input_id,
                },
                title: "Last turn cut off".into(),
                markdown,
                from: None,
                hearing: Hearing::NextStep,
                chat_notice,
            },
        )
        .await
        .map_err(|_| Stalled::owed("agent_cut_turn_tell_failed"))?;
    Ok(true)
}

/// Asks a cloud thread for the answer of a turn whose client ended while the
/// cloud worked on: Dure restarted, or the connection was lost (#4436). The
/// Codex CLI reads a thread's answer only by continuing the thread, and the
/// cloud refuses that while the turn still runs, so the question waits in the
/// conversation's queue, which tries until the thread is free, ahead of the
/// messages that were sent behind the lost turn. It goes there also while no
/// provider runs: the queue starts one, and shows what holds it. A question
/// that still waits a day after the loss gets one last try, for the computer
/// can have slept that day. When that is refused, or no provider can run, it
/// is withdrawn, which reports the loss. `Some` is when to look again.
pub(crate) async fn ask_for_lost_answer(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    now_ms: i64,
) -> Result<Option<i64>, Stalled> {
    let failed = || Stalled::owed("agent_cloud_answer_ask_failed");
    let store = &state.store;
    if binding.provider_id.as_str() != "codex"
        // A closed conversation takes no input.
        || matches!(
            state.agent_conversation_runtimes.resolve(binding),
            Err(AgentConversationApiErrorV1::NotFound)
        )
        || !store
            .agent_runs_in_cloud(&binding.agent_id)
            .await
            .map_err(|_| failed())?
    {
        return Ok(None);
    }
    let Some(page) = tail_between_turns(store, binding, TAIL_ROWS).await? else {
        return Ok(None);
    };
    let Some(lost) = lost_turn(binding, &page.rows).filter(|lost| lost.awaits_answer) else {
        return Ok(None);
    };
    let until = lost.exit.created_at_ms.saturating_add(ASKED_WITHIN_MS);
    if let Some(question) = lost.question {
        if now_ms < until {
            return Ok(Some(until));
        }
        let tried = match state.agent_conversation_runtimes.resolve(binding) {
            Ok(provider) => provider
                .admission(None)
                .is_none_or(Admission::refused_last_try),
            Err(_) => state.stable_runtime_requests.left_without_provider(binding),
        };
        if !tried {
            return Ok(Some(now_ms.saturating_add(LAST_TRY_RECHECK_MS)));
        }
        let request = AgentCancelQueuedTurnV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: binding.interaction_session_id.clone(),
            client_message_id: question.clone(),
            notice_revision: None,
        };
        let withdrawn = state.agent_conversations.cancel_queued(&request).await;
        return withdrawn.map(|()| None).map_err(|_| failed());
    }
    let id = format!(
        "{CODEX_CLOUD_ANSWER_INPUT_PREFIX}{}",
        lost.exit.item_id.as_str()
    );
    let intent = input_intent(binding, id, MISSED_ANSWER.into()).map_err(|_| failed())?;
    state
        .agent_conversations
        .service()
        .enqueue_turn(
            &intent,
            None,
            AgentQueuedInputRouteV1::First(&AgentNoticeV1::lost_answer()),
        )
        .await
        .map_err(|_| failed())?;
    Ok(Some(until))
}

/// What the agent is asked after Dure missed its answer.
const MISSED_ANSWER: &str = "Dure lost its connection to your last turn, so your answer did not \
    arrive here. Repeat your final answer of that turn word for word, with the line that names \
    your pushed commit if it had one. Do no new work. If that turn did not finish, say briefly \
    what is done and what is left.";

/// The turn of `binding`'s conversation that its runtime's recovery cut off
/// and that is still to be told of as of `now_ms`, when there is one.
pub(crate) async fn cut_to_tell(
    store: &SqliteDomainStore,
    binding: &AgentInteractionBindingV1,
    now_ms: i64,
) -> Result<Option<Cut>, Stalled> {
    // The loop steps on each row a running turn writes: one row says that
    // it runs, before the tail a cut is read from.
    if tail(store, binding, 1).await?.is_none() {
        return Ok(None);
    }
    let Some(page) = tail(store, binding, TAIL_ROWS).await? else {
        return Ok(None);
    };
    let Some(mut cut) = untold_cut(
        &page.rows,
        &page.live_text,
        &binding.interaction_session_id,
        now_ms,
    ) else {
        return Ok(None);
    };
    // A message its sender deleted while the turn held it, or took back
    // since the store queued it again, is withdrawn under its second ID. No
    // later input holds it: the notice is given with the others, and not at
    // all for a turn that held no other (#4937).
    if let Some(given) = cut.given_again.take() {
        let mut left = Vec::with_capacity(given.messages.len());
        for (id, text) in given.messages {
            if !withdrawn(store, &binding.interaction_session_id, &id).await? {
                left.push((id, text));
            }
        }
        let Some((first, _)) = left.first() else {
            return Ok(None);
        };
        // An ID may be too long to make a second ID of.
        let again = dure_app::refused_steer_queue_id(first.as_str());
        cut.given_again = AgentClientMessageIdV1::new(again.clone())
            .is_ok()
            .then_some(GivenAgain {
                again,
                messages: left,
            });
    }
    // A message its provider never acknowledged read as undelivered to its
    // sender, who decides whether to send it again: the notice leaves the
    // turn's messages out, as the store never queues such a message again by
    // itself.
    let mut acknowledged = true;
    for (id, _) in cut.given_again.iter().flat_map(|given| &given.messages) {
        let effect = store
            .agent_input_effect(&binding.interaction_session_id, id)
            .await
            .map_err(|_| Stalled::owed("agent_conversation_store_failed"))?;
        acknowledged &=
            effect.is_some_and(|effect| effect.state == AgentTurnEffectStateV1::Accepted);
    }
    if !acknowledged {
        cut.given_again = None;
    }
    // A runtime transition replaced the runtime, as a Resume after the
    // person's Stop, or a move to another account or project, does: what the
    // person or the agent chose, which this never undoes. Only a turn its
    // recovery cut is told of.
    let (transitions, partial) = store
        .recent_agent_runtime_transition_times()
        .await
        .map_err(|_| Stalled::owed("agent_conversation_store_failed"))?;
    let transitions: Vec<_> = transitions
        .iter()
        .map(|(agent, admitted, moved)| (agent, *admitted, *moved))
        .collect();
    Ok((!transitioned(&transitions, partial, &binding.agent_id, cut.since_ms)).then_some(cut))
}

/// The notice of a cut turn that waits as `waiting` with the words `read`
/// goes on without the messages that are withdrawn since it was queued, and
/// without those `gone` names: a message its sender deletes while the notice
/// waits under that message's own second ID (#5005). The notice is one input,
/// so it is put together again from the conversation's rows with the
/// messages that are left, and takes the second ID of the first of them, in
/// the place the notice had in the queue.
///
/// True where none is left: the caller takes the notice back, as any input.
/// Nothing changes where the rows read no longer show that turn, or show a
/// message that is left and not one of the notice's.
pub(crate) async fn leave_out_withdrawn(
    state: &ServiceState,
    session: &AgentInteractionSessionIdV1,
    waiting: &AgentClientMessageIdV1,
    read: &str,
    gone: impl Fn(&str) -> bool,
) -> Result<bool, &'static str> {
    let store = &state.store;
    let Some(first) = dure_app::refused_steer_original_id(waiting.as_str()) else {
        return Ok(false);
    };
    let tail = store.read_agent_timeline(&AgentTimelineReadRequestV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: session.clone(),
        direction: AgentTimelineReadDirectionV1::Tail,
        cursor: None,
        limit: TAIL_ROWS,
    });
    let Ok(AgentTimelineReadV1::Page { page }) = tail.await else {
        return Err("agent_conversation_store_failed");
    };
    // The cut it tells of: the newest whose turn held the notice's first
    // message. What its provider wrote since is no text of that turn.
    let cuts = page.rows.iter().rev().filter(|row| {
        matches!(
            &row.item.body,
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnFailed,
                detail: Some(detail),
            } if AgentTurnFailureReasonV1::from_token(detail)
                == Some(AgentTurnFailureReasonV1::RuntimeReplaced)
        )
    });
    let Some(turn) = cuts
        .map(|cut| dure_app::cut_turn_only_messages(&page.rows, &[], &cut.item.item_id))
        .find(|turn| turn.iter().any(|(id, _)| id.as_str() == first))
    else {
        return Ok(false);
    };
    let mut left = Vec::with_capacity(turn.len());
    for (id, text) in turn {
        let taken_back = withdrawn(store, session, id).await;
        if !gone(id.as_str()) && !taken_back.map_err(|stalled| stalled.code)? {
            left.push((id, text));
        }
    }
    // Each that is left is one the notice holds, in the notice's order.
    let held = dure_app::cut_notice_messages(read);
    let mut rest = held.iter();
    let known = |(_, text): &(_, &str)| rest.any(|message| message == text);
    if left.len() >= held.len() || !left.iter().all(known) {
        return Ok(false);
    }
    let Some((next, _)) = left.first() else {
        return Ok(true);
    };
    let texts: Vec<&str> = left.iter().map(|(_, text)| *text).collect();
    let again = AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(next.as_str()));
    let (Ok(again), Some(text)) = (again, text_with_messages(&texts)) else {
        return Ok(false);
    };
    let now = now_ms().map_err(|_| "agent_conversation_clock_unavailable")?;
    let left = (&again, text.as_str());
    let reworded = store.reword_waiting_agent_input(session, waiting, read, left, now);
    if reworded.await.map_err(|_| "agent_queue_store_failed")? {
        state
            .agent_conversations
            .announce_queue_change(session)
            .await;
    }
    Ok(false)
}

/// Whether the input that would wait again for `message` is withdrawn.
async fn withdrawn(
    store: &SqliteDomainStore,
    session: &AgentInteractionSessionIdV1,
    message: &AgentClientMessageIdV1,
) -> Result<bool, Stalled> {
    let again = dure_app::refused_steer_queue_id(message.as_str());
    let Ok(again) = AgentClientMessageIdV1::new(again) else {
        return Ok(false);
    };
    let kept = store.inspect_agent_input(session, &again).await;
    let kept = kept.map_err(|_| Stalled::owed("agent_conversation_store_failed"))?;
    Ok(match kept {
        Some(dure_app::AgentInputReceiptV1::Queued { receipt }) => {
            receipt.state == AgentQueuedTurnStateV1::Canceled
        }
        _ => false,
    })
}

/// The newest `limit` rows of the conversation, while no turn runs and
/// nothing waits in its queue.
async fn tail(
    store: &SqliteDomainStore,
    binding: &AgentInteractionBindingV1,
    limit: usize,
) -> Result<Option<Box<AgentTimelinePageV1>>, Stalled> {
    let page = tail_between_turns(store, binding, limit).await?;
    Ok(page.filter(|page| page.queued_inputs.inputs.is_empty()))
}

/// The newest `limit` rows of the conversation, while no turn runs.
async fn tail_between_turns(
    store: &SqliteDomainStore,
    binding: &AgentInteractionBindingV1,
    limit: usize,
) -> Result<Option<Box<AgentTimelinePageV1>>, Stalled> {
    let read = store
        .read_agent_timeline(&AgentTimelineReadRequestV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: binding.interaction_session_id.clone(),
            direction: AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit,
        })
        .await
        .map_err(|_| Stalled::owed("agent_conversation_store_failed"))?;
    Ok(match read {
        AgentTimelineReadV1::Page { page } if page.active_turn.is_none() => Some(page),
        _ => None,
    })
}

/// Whether `transitions`, the newest first as (Agent, admitted, last moved),
/// show that `agent_id`'s runtime moved through one since `since_ms`, or
/// cannot show it did not: `partial` when older ones were left out, and the
/// oldest read is not older than that.
fn transitioned(
    transitions: &[(&AgentIdV1, i64, i64)],
    partial: bool,
    agent_id: &AgentIdV1,
    since_ms: i64,
) -> bool {
    let reaches_back = !partial
        || transitions
            .last()
            .is_some_and(|(_, admitted, _)| *admitted < since_ms);
    !reaches_back
        || transitions.iter().any(|(agent, admitted, moved)| {
            *agent == agent_id && (*admitted).max(*moved) >= since_ms
        })
}

/// The cut turn `rows` (oldest first) end in, when there is one to tell as
/// of `now_ms`. `live_text` is their page's: what a provider had written of
/// an answer that has no row yet.
fn untold_cut(
    rows: &[AgentTimelineRowV1],
    live_text: &[AgentTimelineLiveTextV1],
    session: &AgentInteractionSessionIdV1,
    now_ms: i64,
) -> Option<Cut> {
    // The newest row that starts or ends a turn, or a message the person
    // wrote, which starts one.
    let newest = |rows: &[AgentTimelineRowV1]| {
        rows.iter().rposition(|row| {
            turn_boundary(&row.item.body)
                || matches!(
                    row.item.body,
                    AgentTimelineItemBodyV1::Message {
                        role: AgentTimelineMessageRoleV1::User,
                        ..
                    }
                )
        })
    };
    let mut end = newest(rows)?;
    // A relaunched Codex reloads its thread and reports the turn the
    // replacement cut as canceled: a cancel of the same turn after the cut is
    // the cut. One before it is the person's stop, which is never told.
    if matches!(
        rows[end].item.body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnCanceled,
            ..
        }
    ) && rows[end].item.turn_id.is_some()
    {
        if let Some(before) = newest(&rows[..end]).filter(|&before| {
            rows[before].item.turn_id == rows[end].item.turn_id
                && matches!(
                    rows[before].item.body,
                    AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::TurnFailed,
                        ..
                    }
                )
        }) {
            end = before;
        }
    }
    let cut = &rows[end].item;
    let AgentTimelineItemBodyV1::Lifecycle {
        state: AgentTimelineLifecycleStateV1::TurnFailed,
        detail: Some(detail),
    } = &cut.body
    else {
        return None;
    };
    if AgentTurnFailureReasonV1::from_token(detail)
        != Some(AgentTurnFailureReasonV1::RuntimeReplaced)
        || now_ms.saturating_sub(cut.created_at_ms) > TOLD_WITHIN_MS
    {
        return None;
    }
    // A turn the person stopped before the replacement ended there.
    if cut.turn_id.is_some()
        && rows[..end].iter().any(|row| {
            row.item.turn_id == cut.turn_id
                && matches!(
                    row.item.body,
                    AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::TurnCanceled,
                        ..
                    }
                )
        })
    {
        return None;
    }
    // A session that ended since, as one that hibernated: the cut is behind
    // what the person did next.
    if rows[end + 1..].iter().any(|row| {
        matches!(
            row.item.body,
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::SessionExited
                    | AgentTimelineLifecycleStateV1::SessionFailed,
                ..
            }
        )
    }) {
        return None;
    }
    let message = cut.client_message_id.as_ref()?.as_str();
    if message.starts_with(INPUT_PREFIX) {
        return None;
    }
    // Its replacement gave the message that began it again, under its second
    // ID (#3633): the agent hears that message, or nothing once its sender
    // withdrew it, and not that the turn was cut. Where that message was
    // deleted while the turn held it, one that joined the turn was given
    // again in its place (#4937), by the replacement or in this notice:
    // queued after the cut. A steer its provider refused was queued again
    // before it, and what became of that copy since says nothing of the cut.
    let joined = |first: &str| {
        rows[..end]
            .iter()
            .rev()
            .take_while(|row| !turn_boundary(&row.item.body))
            .any(|row| {
                matches!(
                    row.item.body,
                    AgentTimelineItemBodyV1::Message {
                        role: AgentTimelineMessageRoleV1::User,
                        ..
                    } | AgentTimelineItemBodyV1::Notice { .. }
                ) && row
                    .item
                    .client_message_id
                    .as_ref()
                    .is_some_and(|id| id.as_str() == first)
            })
    };
    if rows[end + 1..].iter().any(|row| {
        let AgentTimelineItemBodyV1::QueuedInput { state } = &row.item.body else {
            return false;
        };
        let of = row.item.client_message_id.as_ref();
        of.and_then(|id| dure_app::refused_steer_original_id(id.as_str()))
            .is_some_and(|first| {
                first == message || (*state == AgentQueuedTurnStateV1::Queued && joined(first))
            })
    }) {
        return None;
    }
    let digest: String = Sha256::digest(format!("{}\n{message}", session.as_str()).as_bytes())
        [..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let step = newest_step(
        rows[..end]
            .iter()
            .rev()
            .take_while(|row| !turn_boundary(&row.item.body)),
    );
    let since_ms = rows[..end]
        .iter()
        .rev()
        .find(|row| {
            matches!(
                row.item.body,
                AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::TurnStarted,
                    ..
                }
            ) && row.item.client_message_id == cut.client_message_id
        })
        .map_or(cut.created_at_ms - TOLD_WITHIN_MS, |started| {
            started.item.created_at_ms
        });
    Some(Cut {
        input_id: format!("{INPUT_PREFIX}{digest}"),
        step,
        since_ms,
        given_again: given_again(rows, live_text, end),
    })
}

/// The messages of the turn cut at `rows[end]`, when `rows` show that the
/// turn held nothing else ([`dure_app::cut_turn_only_messages`]): no row and
/// no text of the agent's, so nothing shows that it began on them.
///
/// `None` too for a turn that held input under a second ID, a message given
/// again before or this notice itself, whether it began the turn or joined
/// it: a provider that ends on a message each time would otherwise be given
/// it for ever. And for a turn with a message that says nothing, or whose
/// first message has an ID too long to make a second ID of.
fn given_again(
    rows: &[AgentTimelineRowV1],
    live_text: &[AgentTimelineLiveTextV1],
    end: usize,
) -> Option<GivenAgain> {
    let cut = &rows[end].item;
    // An ID may be too long to make a second ID of.
    let again = dure_app::refused_steer_queue_id(cut.client_message_id.as_ref()?.as_str());
    AgentClientMessageIdV1::new(again.clone()).ok()?;
    let messages = dure_app::cut_turn_only_messages(rows, live_text, &cut.item_id);
    let whole = !messages.is_empty()
        && messages.iter().all(|(message, text)| {
            dure_app::refused_steer_original_id(message.as_str()).is_none()
                && !text.trim().is_empty()
        });
    whole.then(|| GivenAgain {
        again,
        messages: messages
            .into_iter()
            .map(|(message, text)| (message.clone(), text.to_owned()))
            .collect(),
    })
}

/// A row that starts or ends a turn.
fn turn_boundary(body: &AgentTimelineItemBodyV1) -> bool {
    matches!(
        body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnStarted
                | AgentTimelineLifecycleStateV1::TurnCompleted
                | AgentTimelineLifecycleStateV1::TurnFailed
                | AgentTimelineLifecycleStateV1::TurnCanceled,
            ..
        }
    )
}

/// What the agent is told: `step` is its cut turn's last step, how it ended
/// and what it ran.
fn text(step: Option<&(&'static str, String)>) -> String {
    let mut text = String::from(
        "Your last turn was cut off before it finished: Dure restarted this conversation's \
         runtime, which lost the commands that turn started; a script may still run on by itself. Check what already happened \
         before you repeat a step that changes something.",
    );
    if let Some((status, summary)) = step {
        text.push_str(&format!(
            " Its last step: {} ({status}).",
            one_line(summary, STEP_CHARS)
        ));
    }
    text.push_str(" Continue where you left off.");
    text
}

/// What the agent is told of a cut turn that held nothing but `messages`,
/// the one that began it first: Dure cannot tell whether the agent began on
/// them, so each is given again, whole, with its references to the files
/// attached to it, which are lines of its text. `None` for messages that do
/// not fit in one input beside these words.
fn text_with_messages(messages: &[&str]) -> Option<String> {
    let text = dure_app::cut_notice_with_messages(messages);
    (text.len() <= dure_app::MAX_AGENT_TIMELINE_TEXT_BYTES_V1).then_some(text)
}

/// What the agent is told in place of a message that does not fit.
const MESSAGE_TOO_LONG: &str = "Your last turn was cut off before it finished: Dure restarted this \
    conversation's runtime. Nothing shows that you began on the message of that turn, and it is \
    too long to give again here. It is the last message before this one in this conversation: \
    `dure transcript <your agent name> --json` prints the conversation with every message whole, \
    and `dure whoami` prints your name. If you had begun on it, check what already happened before \
    you repeat a step that changes something.";

/// The same of a turn that held more than one message.
const MESSAGES_TOO_LONG: &str = "Your last turn was cut off before it finished: Dure restarted \
    this conversation's runtime. Nothing shows that you began on the messages of that turn, and \
    they are too long to give again here. They are the last messages before this one in this \
    conversation: `dure transcript <your agent name> --json` prints the conversation with every \
    message whole, and `dure whoami` prints your name. If you had begun on them, check what \
    already happened before you repeat a step that changes something.";

/// `text` on one line of at most `chars` characters, cut on a word: an
/// ellipsis marks what was left out.
fn one_line(text: &str, chars: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= chars {
        return line;
    }
    let kept: String = line.chars().take(chars).collect();
    let kept = match kept.rfind(' ') {
        Some(at) if at > 0 => &kept[..at],
        _ => kept.as_str(),
    };
    format!("{kept}…")
}

#[cfg(test)]
mod tests {
    use dure_app::{
        AgentTimelineCursorV1, AgentTimelineEpochV1, AgentTimelineItemDraftV1,
        AgentTimelineItemIdV1, AgentTimelineToolStateV1, AgentTurnIdV1,
    };
    use serde_json::json;

    use super::*;

    const NOW: i64 = 10_000_000;

    fn session() -> AgentInteractionSessionIdV1 {
        AgentInteractionSessionIdV1::new("interaction-cut").unwrap()
    }

    fn row(
        sequence: i64,
        message: Option<&str>,
        body: AgentTimelineItemBodyV1,
    ) -> AgentTimelineRowV1 {
        AgentTimelineRowV1 {
            cursor: AgentTimelineCursorV1 {
                epoch: AgentTimelineEpochV1::new("timeline-cut").unwrap(),
                sequence,
            },
            item: AgentTimelineItemDraftV1 {
                item_id: AgentTimelineItemIdV1::new(format!("item-{sequence}")).unwrap(),
                turn_id: message.map(|message| AgentTurnIdV1::new(message).unwrap()),
                client_message_id: message
                    .map(|message| AgentClientMessageIdV1::new(message).unwrap()),
                provider_message_id: None,
                body,
                created_at_ms: NOW - 1_000,
            },
        }
    }

    fn lifecycle(
        state: AgentTimelineLifecycleStateV1,
        detail: Option<&str>,
    ) -> AgentTimelineItemBodyV1 {
        AgentTimelineItemBodyV1::Lifecycle {
            state,
            detail: detail.map(Into::into),
        }
    }

    fn person(markdown: &str) -> AgentTimelineItemBodyV1 {
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown: markdown.into(),
        }
    }

    fn command(command: &str, state: AgentTimelineToolStateV1) -> AgentTimelineItemBodyV1 {
        AgentTimelineItemBodyV1::Tool {
            tool_call_id: "call-1".into(),
            name: "Bash".into(),
            state,
            input: Some(json!({ "command": command })),
            output: None,
        }
    }

    /// A turn that ran `steps` and was cut off by its runtime's replacement,
    /// as the store records one: its start, then the message that began it.
    fn cut_turn(message: &str, steps: Vec<AgentTimelineItemBodyV1>) -> Vec<AgentTimelineRowV1> {
        let mut rows = vec![
            row(
                1,
                Some(message),
                lifecycle(AgentTimelineLifecycleStateV1::TurnStarted, None),
            ),
            row(2, Some(message), person("run the tests")),
        ];
        for step in steps {
            rows.push(row(rows.len() as i64 + 1, Some(message), step));
        }
        rows.push(row(
            rows.len() as i64 + 1,
            Some(message),
            lifecycle(
                AgentTimelineLifecycleStateV1::TurnFailed,
                Some("runtime_replaced"),
            ),
        ));
        rows.push(row(
            rows.len() as i64 + 1,
            None,
            lifecycle(AgentTimelineLifecycleStateV1::SessionReady, None),
        ));
        rows
    }

    #[test]
    fn a_cut_turn_is_told_with_its_last_step_under_one_id() {
        let rows = cut_turn(
            "message-1",
            vec![
                command("git status", AgentTimelineToolStateV1::Completed),
                command("cargo test --workspace", AgentTimelineToolStateV1::Running),
            ],
        );

        let cut = untold_cut(&rows, &[], &session(), NOW).unwrap();

        assert!(cut.input_id.starts_with(INPUT_PREFIX));
        assert_eq!(
            cut.step,
            Some(("no result", "Bash: cargo test --workspace".to_owned()))
        );
        assert_eq!(
            untold_cut(&rows, &[], &session(), NOW).unwrap().input_id,
            cut.input_id,
            "the same cut is told under the same ID, so only once"
        );
        assert_eq!(
            text(cut.step.as_ref()),
            "Your last turn was cut off before it finished: Dure restarted this conversation's \
             runtime, which lost the commands that turn started; a script may still run on by itself. Check what already happened \
             before you repeat a step that changes something. Its last step: Bash: cargo test \
             --workspace (no result). Continue where you left off."
        );
        assert_eq!(
            text(None),
            "Your last turn was cut off before it finished: Dure restarted this conversation's \
             runtime, which lost the commands that turn started; a script may still run on by itself. Check what already happened \
             before you repeat a step that changes something. Continue where you left off."
        );
    }

    #[test]
    fn a_cut_is_dated_from_its_turns_start_or_the_oldest_it_may_have() {
        let rows = cut_turn("message-1", Vec::new());
        assert_eq!(
            untold_cut(&rows, &[], &session(), NOW).unwrap().since_ms,
            NOW - 1_000
        );

        // Its start is past the rows read.
        assert_eq!(
            untold_cut(&rows[2..], &[], &session(), NOW)
                .unwrap()
                .since_ms,
            NOW - 1_000 - TOLD_WITHIN_MS
        );
    }

    #[test]
    fn a_turn_a_runtime_transition_cut_is_not_told() {
        let agent = AgentIdV1::new("agent-cut").unwrap();
        let other = AgentIdV1::new("agent-other").unwrap();
        let since = NOW - 1_000;

        // None of the Agent's since, all read: a recovery cut it.
        assert!(!transitioned(&[], false, &agent, since));
        assert!(!transitioned(
            &[(&other, since, since)],
            false,
            &agent,
            since
        ));
        assert!(!transitioned(
            &[(&agent, since - 5, since - 1)],
            false,
            &agent,
            since
        ));
        // Its Resume after a Stop, admitted or moved on since.
        assert!(transitioned(
            &[(&agent, since + 5, since + 5)],
            false,
            &agent,
            since
        ));
        assert!(transitioned(
            &[(&agent, since - 5, since + 5)],
            false,
            &agent,
            since
        ));
        // Older ones left out, and the oldest read is not older than the cut
        // turn: one of the Agent's may be among them.
        assert!(transitioned(&[(&other, since, since)], true, &agent, since));
        assert!(!transitioned(
            &[
                (&other, since + 5, since + 5),
                (&other, since - 5, since - 5)
            ],
            true,
            &agent,
            since
        ));
    }

    #[test]
    fn nothing_is_told_once_the_conversation_moved_on() {
        let told = |rows: &[AgentTimelineRowV1]| untold_cut(rows, &[], &session(), NOW).is_some();
        assert!(told(&cut_turn("message-1", Vec::new())));

        // The person wrote since.
        let mut rows = cut_turn("message-1", Vec::new());
        rows.push(row(9, Some("message-2"), person("go on")));
        assert!(!told(&rows));

        // Its session ended since, as one that hibernated.
        let mut rows = cut_turn("message-1", Vec::new());
        rows.push(row(
            9,
            None,
            lifecycle(AgentTimelineLifecycleStateV1::SessionExited, None),
        ));
        assert!(!told(&rows));

        // A turn that ended otherwise.
        let mut rows = cut_turn("message-1", Vec::new());
        let end = rows.len() - 2;
        rows[end].item.body = lifecycle(AgentTimelineLifecycleStateV1::TurnCompleted, None);
        assert!(!told(&rows));
        rows[end].item.body = lifecycle(
            AgentTimelineLifecycleStateV1::TurnFailed,
            Some("provider_error"),
        );
        assert!(!told(&rows));

        // A cut more than an hour ago.
        let rows = cut_turn("message-1", Vec::new());
        assert!(untold_cut(&rows, &[], &session(), NOW - 1_000 + TOLD_WITHIN_MS).is_some());
        assert!(untold_cut(&rows, &[], &session(), NOW - 1_000 + TOLD_WITHIN_MS + 1).is_none());
    }

    /// `rows` with a cancel of turn `message` put in before row `at`.
    fn canceled_at(
        mut rows: Vec<AgentTimelineRowV1>,
        at: usize,
        message: &str,
    ) -> Vec<AgentTimelineRowV1> {
        rows.insert(
            at,
            row(
                0,
                Some(message),
                lifecycle(AgentTimelineLifecycleStateV1::TurnCanceled, None),
            ),
        );
        rows
    }

    #[test]
    fn a_cut_turn_its_relaunched_provider_reports_canceled_is_told_as_the_cut() {
        let steps = || vec![command("sleep 900", AgentTimelineToolStateV1::Running)];
        let plain = cut_turn("message-1", steps());
        // After the cut, before the relaunched session's ready row: Codex
        // reloads its thread and lists the cut turn as interrupted.
        let replayed = canceled_at(cut_turn("message-1", steps()), plain.len() - 1, "message-1");

        let told = untold_cut(&replayed, &[], &session(), NOW).unwrap();

        assert_eq!(Some(told), untold_cut(&plain, &[], &session(), NOW));
    }

    #[test]
    fn a_turn_the_person_stopped_is_not_told_whatever_comes_after() {
        let steps = || vec![command("sleep 900", AgentTimelineToolStateV1::Running)];
        // The person's stop, before the replacement's row.
        let cut_at = cut_turn("message-1", steps()).len() - 2;
        let stopped = canceled_at(cut_turn("message-1", steps()), cut_at, "message-1");
        // The person's stop alone.
        let mut stopped_only = cut_turn("message-1", steps());
        stopped_only.truncate(cut_at);
        let stopped_only = canceled_at(stopped_only, cut_at, "message-1");
        // A cancel of another turn after the cut is not this turn's.
        let other = canceled_at(cut_turn("message-1", steps()), cut_at + 1, "message-2");

        assert_eq!(untold_cut(&stopped, &[], &session(), NOW), None);
        assert_eq!(untold_cut(&stopped_only, &[], &session(), NOW), None);
        assert_eq!(untold_cut(&other, &[], &session(), NOW), None);
    }

    #[test]
    fn a_turn_its_own_notice_started_is_never_told_of_again() {
        let first = untold_cut(&cut_turn("message-1", Vec::new()), &[], &session(), NOW).unwrap();

        assert_eq!(
            untold_cut(&cut_turn(&first.input_id, Vec::new()), &[], &session(), NOW),
            None
        );
    }

    #[test]
    fn a_cut_turn_that_held_only_its_message_is_told_with_the_message_under_its_second_id() {
        let rows = cut_turn("message-1", Vec::new());

        let (input_id, text) = untold_cut(&rows, &[], &session(), NOW).unwrap().input();

        assert_eq!(input_id, "message-1-queued");
        assert_eq!(
            text,
            "Your last turn was cut off before it finished: Dure restarted this conversation's \
             runtime. Nothing shows that you began on this message, so here it is again:\n\nrun \
             the tests\n\nIf you had begun on it, check what already happened before you repeat a \
             step that changes something."
        );
    }

    /// A cut turn that held the message that began it and `steered`, each a
    /// message that joined it since under an ID of its own.
    fn cut_turn_of_messages(steered: &[&str]) -> Vec<AgentTimelineRowV1> {
        let mut rows = cut_turn("message-1", steered.iter().copied().map(person).collect());
        for (index, row) in rows[2..2 + steered.len()].iter_mut().enumerate() {
            row.item.client_message_id =
                Some(AgentClientMessageIdV1::new(format!("message-{}", index + 2)).unwrap());
        }
        rows
    }

    #[test]
    fn a_cut_turn_that_held_only_messages_is_told_with_each_under_the_second_id_of_the_first() {
        let rows = cut_turn_of_messages(&["and the linter", "then push"]);

        let (input_id, text) = untold_cut(&rows, &[], &session(), NOW).unwrap().input();

        assert_eq!(input_id, "message-1-queued");
        assert_eq!(
            text,
            "Your last turn was cut off before it finished: Dure restarted this conversation's \
             runtime. Nothing shows that you began on the messages of that turn, so here they \
             are again:\n\nrun the tests\n\nThe message sent after it:\n\nand the linter\n\nThe \
             message sent after it:\n\nthen push\n\nIf you had begun on them, check what already \
             happened before you repeat a step that changes something."
        );
    }

    #[test]
    fn messages_that_do_not_fit_together_are_never_cut() {
        let longest = dure_app::MAX_AGENT_TIMELINE_TEXT_BYTES_V1;
        let room = longest - text_with_messages(&["", "and the linter"]).unwrap().len();
        let told = |bytes: usize| {
            let mut rows = cut_turn_of_messages(&["and the linter"]);
            rows[1].item.body = person(&"#".repeat(bytes));
            untold_cut(&rows, &[], &session(), NOW).unwrap().input()
        };

        // The longest first message that fits beside the second is whole.
        let (input_id, text) = told(room);
        assert_eq!(input_id, "message-1-queued");
        assert_eq!(text.len(), longest);

        // One byte more, and the notice says so and holds neither.
        let (input_id, text) = told(room + 1);
        assert!(input_id.starts_with(INPUT_PREFIX));
        assert_eq!(
            text,
            "Your last turn was cut off before it finished: Dure restarted this conversation's \
             runtime. Nothing shows that you began on the messages of that turn, and they are \
             too long to give again here. They are the last messages before this one in this \
             conversation: `dure transcript <your agent name> --json` prints the conversation \
             with every message whole, and `dure whoami` prints your name. If you had begun on \
             them, check what already happened before you repeat a step that changes something."
        );
    }

    #[test]
    fn a_cut_turn_is_told_with_every_message_it_held_or_in_the_plain_words() {
        let plain = |rows: Vec<AgentTimelineRowV1>| {
            let cut = untold_cut(&rows, &[], &session(), NOW).unwrap();
            assert_eq!(cut.given_again, None);
            let (input_id, told) = cut.input();
            assert!(input_id.starts_with(INPUT_PREFIX));
            assert_eq!(told, text(None));
        };
        // A steered message that says nothing.
        plain(cut_turn_of_messages(&[" \n"]));
        // A notice of Dure's own that joined the turn: it waits again only
        // as the notice it was.
        let mut rows = cut_turn_of_messages(&["and the linter"]);
        rows[2].item.body = AgentTimelineItemBodyV1::Notice {
            notice: dure_app::AgentNoticeV1::account_move(AgentTurnFailureReasonV1::UsageLimit),
            markdown: "Your conversation moved to another account. Continue.".into(),
        };
        plain(rows);
        // A prompt its provider dropped: a steered message, or the one that
        // began the turn, which the notice of a turn of one message held
        // before.
        let dropped = || AgentTimelineItemBodyV1::ProviderEvidence {
            namespace: "provider.claude".into(),
            kind: dure_app::AGENT_PROMPT_STATE_EVIDENCE_KIND_V1.into(),
            value: json!({ "state": "canceled" }),
        };
        let mut rows = cut_turn_of_messages(&["and the linter", "then push"]);
        rows[3].item.body = dropped();
        rows[3].item.client_message_id = Some(AgentClientMessageIdV1::new("message-2").unwrap());
        plain(rows);
        plain(cut_turn("message-1", vec![dropped()]));
        // Input under a second ID that joined the turn was given again
        // before: a message, or the notice of an earlier cut.
        let mut rows = cut_turn_of_messages(&["and the linter"]);
        rows[2].item.client_message_id =
            Some(AgentClientMessageIdV1::new("message-0-queued").unwrap());
        plain(rows);
    }

    #[test]
    fn the_message_is_given_whole_with_the_lines_that_name_its_attached_files() {
        let message = "Compare the two screens.\n\n```rust\nfn main() {}\n```\n\n\
             Read the attached image 1 before starting: /home/ada/.dure/chat-attachments/before.png\n\
             Read the attached file 2 before starting: /home/ada/notes/layout.pdf";
        let mut rows = cut_turn("message-1", Vec::new());
        rows[1].item.body = person(message);

        let (_, text) = untold_cut(&rows, &[], &session(), NOW).unwrap().input();

        assert_eq!(
            text,
            format!(
                "Your last turn was cut off before it finished: Dure restarted this conversation's \
                 runtime. Nothing shows that you began on this message, so here it is \
                 again:\n\n{message}\n\nIf you had begun on it, check what already happened before \
                 you repeat a step that changes something."
            )
        );
    }

    #[test]
    fn a_message_that_does_not_fit_is_never_cut() {
        let longest = dure_app::MAX_AGENT_TIMELINE_TEXT_BYTES_V1;
        let room = longest - text_with_messages(&[""]).unwrap().len();
        let told = |bytes: usize| {
            let mut rows = cut_turn("message-1", Vec::new());
            rows[1].item.body = person(&"#".repeat(bytes));
            untold_cut(&rows, &[], &session(), NOW).unwrap().input()
        };

        // The longest message that fits beside the notice's words is whole.
        let (input_id, text) = told(room);
        assert_eq!(input_id, "message-1-queued");
        assert_eq!(text.len(), longest);
        assert_eq!(text.matches('#').count(), room);

        // One byte more, and the notice says so and holds none of it.
        let (input_id, text) = told(room + 1);
        assert!(input_id.starts_with(INPUT_PREFIX));
        assert_eq!(
            text,
            "Your last turn was cut off before it finished: Dure restarted this conversation's \
             runtime. Nothing shows that you began on the message of that turn, and it is too long \
             to give again here. It is the last message before this one in this conversation: \
             `dure transcript <your agent name> --json` prints the conversation with every message \
             whole, and `dure whoami` prints your name. If you had begun on it, check what already \
             happened before you repeat a step that changes something."
        );
    }

    #[test]
    fn a_cut_turn_that_held_anything_of_the_agents_is_told_without_its_message() {
        let answer = AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::Assistant,
            markdown: "Two things are left.".into(),
        };
        let cut = untold_cut(&cut_turn("message-1", vec![answer]), &[], &session(), NOW).unwrap();
        assert_eq!(cut.given_again, None);
        let (input_id, told) = cut.input();
        assert!(input_id.starts_with(INPUT_PREFIX));
        assert_eq!(told, text(None));

        // A step it ran.
        let step = command("git status", AgentTimelineToolStateV1::Completed);
        let cut = untold_cut(&cut_turn("message-1", vec![step]), &[], &session(), NOW).unwrap();
        assert_eq!(cut.given_again, None);

        // The start of an answer the cut left without a row.
        let written = AgentTimelineLiveTextV1 {
            stream_id: dure_app::AgentTimelineStreamIdV1::new("stream-1").unwrap(),
            item_id: AgentTimelineItemIdV1::new("item-live").unwrap(),
            kind: dure_app::AgentTimelineTextKindV1::Assistant,
            text: "Two things".into(),
            turn_id: Some(AgentTurnIdV1::new("message-1").unwrap()),
            client_message_id: Some(AgentClientMessageIdV1::new("message-1").unwrap()),
            provider_message_id: dure_app::AgentProviderMessageIdV1::new("answer-1").unwrap(),
            updated_at_ms: NOW - 500,
        };
        let rows = cut_turn("message-1", Vec::new());
        let cut = untold_cut(&rows, &[written], &session(), NOW).unwrap();
        assert_eq!(cut.given_again, None);

        // Its start is past the rows read: they do not show all it held.
        assert_eq!(
            untold_cut(&rows[1..], &[], &session(), NOW)
                .unwrap()
                .given_again,
            None
        );
    }

    #[test]
    fn a_message_given_again_before_is_not_given_a_third_time() {
        // The turn that this notice began under the message's second ID, or
        // that the store's copy began, is cut too.
        let rows = cut_turn("message-1-queued", Vec::new());

        let cut = untold_cut(&rows, &[], &session(), NOW).unwrap();

        assert_eq!(cut.given_again, None);
        assert_eq!(cut.input().1, text(None));
    }

    #[test]
    fn a_message_that_says_nothing_or_has_no_second_id_is_not_given_again() {
        let mut rows = cut_turn("message-1", Vec::new());
        rows[1].item.body = person(" \n");
        let cut = untold_cut(&rows, &[], &session(), NOW).unwrap();
        assert_eq!(cut.given_again, None);
        assert_eq!(cut.input().1, text(None));

        // The longest ID has no second ID.
        let longest = (1..=4096)
            .rev()
            .map(|length| "m".repeat(length))
            .find(|id| AgentClientMessageIdV1::new(id.clone()).is_ok())
            .unwrap();
        let rows = cut_turn(&longest, Vec::new());
        let cut = untold_cut(&rows, &[], &session(), NOW).unwrap();
        assert_eq!(cut.given_again, None);
        assert_eq!(cut.input().1, text(None));
    }

    #[test]
    fn a_cut_whose_message_was_given_again_is_not_told() {
        let queued = |state| AgentTimelineItemBodyV1::QueuedInput { state };
        let waiting = dure_app::AgentQueuedTurnStateV1::Queued;
        let withdrawn = dure_app::AgentQueuedTurnStateV1::Canceled;
        // The replacement queued the message again under its second ID
        // (#3633), and its sender withdrew it there: nothing more is told.
        let mut rows = cut_turn("message-1", Vec::new());
        rows.push(row(9, Some("message-1-queued"), queued(waiting)));
        rows.push(row(10, Some("message-1-queued"), queued(withdrawn)));
        assert_eq!(untold_cut(&rows, &[], &session(), NOW), None);

        // Where the message that began the turn was deleted while the turn
        // held it, the next one was given again in its place (#4937).
        let mut rows = cut_turn_of_messages(&["and the linter"]);
        rows.push(row(9, Some("message-2-queued"), queued(waiting)));
        rows.push(row(10, Some("message-2-queued"), queued(withdrawn)));
        assert_eq!(untold_cut(&rows, &[], &session(), NOW), None);

        // A steer its provider refused was queued again before the cut: its
        // sender's withdrawal since leaves the cut to tell.
        let mut rows = cut_turn_of_messages(&["and the linter"]);
        rows.push(row(9, Some("message-2-queued"), queued(withdrawn)));
        assert!(untold_cut(&rows, &[], &session(), NOW).is_some());

        // Other input that was queued and withdrawn since leaves the cut to
        // tell, also as the copy that waited after a cloud thread was busy.
        for other in ["message-2", "message-2-queued"] {
            let mut rows = cut_turn("message-1", Vec::new());
            rows.push(row(9, Some(other), queued(waiting)));
            rows.push(row(10, Some(other), queued(withdrawn)));
            assert!(untold_cut(&rows, &[], &session(), NOW).is_some());
        }
    }

    #[test]
    fn the_last_step_is_one_line_of_about_200_characters_cut_on_a_word() {
        let long = format!("cargo test {}", "--package dure-control-plane\n".repeat(12));

        let line = one_line(&long, STEP_CHARS);

        assert!(!line.contains('\n'));
        assert!(line.chars().count() <= STEP_CHARS + 1);
        // The 200th character falls in the 7th "--package dure-": the cut
        // comes before that word.
        assert!(line.ends_with("dure-control-plane --package…"), "{line}");
        assert_eq!(
            one_line("cargo   test\n-p x", STEP_CHARS),
            "cargo test -p x"
        );
        assert_eq!(one_line(&"x".repeat(300), 200).chars().count(), 201);
    }
}
