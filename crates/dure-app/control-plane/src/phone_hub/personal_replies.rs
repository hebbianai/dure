//! The backend returns a completed turn's own words to the person whose
//! Work input that turn received. Both interfaces use this one owner.

use std::collections::BTreeSet;

use agent_orchestration::domain::SenderOrigin;
use dure_app::{AgentIdV1, AgentSpawnJournalStore, AgentSpawnStageEvidenceV1};
use dure_provider_profile::transcript::final_turn::InputOrigin;
use dure_team::conversation::ConversationKind;
use dure_team::host::{Answer, Command, Query};
use dure_team::id::{AgentRef, ClientId, HomeId};
use sha2::{Digest, Sha256};

use crate::agent_final_response::{cut, turn};
use crate::team::{Decided, Opened, PersonalError, Who};
use crate::{ServiceState, caller_agent_claim::CallerAgentClaimV1};

use super::personal_direct::KeptAt;
use super::personal_route::mention_ids;

macro_rules! command_block_reminder {
    () => {
        "When asking the person to run a command, explain why first. Put only the exact text to \
         paste in a separate fenced code block, without a prompt or commentary. Use one block per \
         independent action."
    };
}

macro_rules! kept_answer_note {
    () => {
        "An answer kept in this conversation is there for the person to read, even when no app or \
         phone could be notified: the command's receipt says both, and a kept answer is never \
         sent again."
    };
}

/// Shared reminder for putting a command the person should run in its own
/// copyable fenced block (#3501).
pub(crate) const COMMAND_BLOCK_REMINDER: &str = command_block_reminder!();

/// How the person's words are answered, as the agent that received them or
/// is reminded of them is told. Being kept is not being notified: an agent
/// that takes one for the other reports it wrongly, or sends it again.
pub(super) const HOW_TO_ANSWER: &str = concat!(
    "Your final response returns to this conversation automatically unless you already wrote to \
     the person during this turn. You can write directly with `dure notify -- <text>`. If you do, \
     send your final answer with it too. ",
    kept_answer_note!(),
    " ",
    command_block_reminder!(),
);

/// How a native provider whose transcript Dure cannot read answers the
/// person's words. Keeps the same kept-vs-notified distinction as
/// [`HOW_TO_ANSWER`].
pub(super) const HOW_TO_ANSWER_MANUALLY: &str = concat!(
    "Your terminal response is not sent to this conversation automatically. To answer the user, \
     run `dure notify -- <text>`. ",
    kept_answer_note!(),
    " ",
    command_block_reminder!(),
);

/// Recovery discovery runs only at route startup or a workspace wake.
/// These queries never mark a message read or write as the person.
pub(crate) async fn discover(
    opened: &Opened,
    home: &HomeId,
) -> Result<BTreeSet<AgentRef>, PersonalError> {
    let mut agents = BTreeSet::new();
    let mut after = None;
    for _ in 0..4 {
        let query = Query::Recent {
            kinds: vec![ConversationKind::Dm],
            after,
            limit: 50,
        };
        let Decided::Done(Answer::Recent(page)) = opened
            .ask(
                home,
                Who::Person {
                    present: BTreeSet::new(),
                },
                query,
            )
            .await?
        else {
            break;
        };
        for item in page.items {
            for agent in item.with.into_iter().filter_map(|party| party.agent_id) {
                if !opened
                    .reply_candidates(home.clone(), agent.clone())
                    .await?
                    .is_empty()
                {
                    agents.insert(agent);
                }
            }
        }
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    Ok(agents)
}

#[derive(Default)]
pub(crate) struct Finished {
    pub posted: bool,
    pub waiting: bool,
    /// This completed turn took Work input but supplied no final text.
    pub unanswered: bool,
    /// None of the person's words that wait for a reply was taken yet.
    pub untaken: bool,
}

pub(crate) async fn finish(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    agent: &AgentIdV1,
) -> Result<Finished, PersonalError> {
    let candidates = opened
        .reply_candidates(
            home.clone(),
            AgentRef::new(agent.as_str()).map_err(unavailable)?,
        )
        .await?;
    let Some(first) = candidates.first() else {
        return Ok(Finished::default());
    };
    let deliveries = opened
        .message_deliveries(
            first.conversation.clone(),
            candidates.iter().map(|message| message.seq).collect(),
        )
        .await?;
    if !deliveries.iter().any(|delivery| {
        delivery.agent.as_str() == agent.as_str()
            && delivery.state == dure_team::conversation::DeliveryState::Taken
    }) {
        return Ok(Finished {
            waiting: true,
            untaken: true,
            ..Finished::default()
        });
    }
    let completed = match turn::read(state, agent).await {
        Ok(Some(completed)) => completed,
        Ok(None) => {
            return Ok(Finished {
                waiting: true,
                ..Finished::default()
            });
        }
        Err(error) if error.code == "agent_runtime_native_history_unsupported" => {
            return finish_unsupported_native(state, opened, home, agent, &candidates, &deliveries)
                .await;
        }
        Err(error) => return Err(unavailable(error.code)),
    };
    let answer = conclude(state, opened, home, agent, &completed).await?;
    // The next pass verifies the remaining cutoff, including any later
    // input, without another discovery query in the person's name.
    Ok(Finished {
        posted: answer == TurnAnswer::Posted,
        waiting: true,
        unanswered: answer == TurnAnswer::NoText,
        untaken: false,
    })
}

/// Native CLI providers without a transcript reader cannot return a turn's
/// final text automatically. Use authenticated inbox observation to advance
/// the agent's read mark and trigger the single unanswered reminder without
/// polling forever once nudged or when no inbox record exists.
async fn finish_unsupported_native(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    agent: &AgentIdV1,
    candidates: &[dure_team::conversation::Message],
    deliveries: &[dure_team::conversation::Delivery],
) -> Result<Finished, PersonalError> {
    let Some(first) = candidates.first() else {
        return Ok(Finished::default());
    };
    let agent_ref = AgentRef::new(agent.as_str()).map_err(unavailable)?;
    let conversation = first.conversation.clone();
    let mut has_inbox_record = false;
    let mut observed_seq: Option<u64> = None;
    for delivery in deliveries {
        if delivery.agent != agent_ref {
            continue;
        }
        let ids = mention_ids(&opened.organization, &delivery.id);
        let progress = state
            .store
            .orchestration_message_progress(&ids.interaction_id)
            .await
            .map_err(unavailable)?;
        if !progress.is_empty() {
            has_inbox_record = true;
        }
        if progress
            .iter()
            .any(|entry| entry.observed_at_ms.is_some() || entry.acknowledged_at_ms.is_some())
        {
            observed_seq = Some(observed_seq.map_or(delivery.seq, |seq| seq.max(delivery.seq)));
        }
    }
    let Some(received) = observed_seq else {
        return Ok(Finished {
            posted: false,
            waiting: has_inbox_record,
            unanswered: false,
            untaken: false,
        });
    };
    let Decided::Done(_) = opened
        .run(
            home,
            Who::Agent(agent_ref),
            Command::MarkRead {
                conversation,
                seq: received,
            },
        )
        .await?
    else {
        return Ok(Finished::default());
    };
    let nudged = super::personal_nudges::already_recorded(state, opened, home, agent).await?;
    Ok(Finished {
        posted: false,
        waiting: !nudged,
        unanswered: !nudged,
        untaken: false,
    })
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum TurnAnswer {
    Skipped,
    NoText,
    Posted,
}

#[cfg(test)]
pub(crate) async fn answer(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    agent: &AgentIdV1,
    turn: &turn::Completed,
) -> Result<bool, PersonalError> {
    Ok(conclude(state, opened, home, agent, turn).await? == TurnAnswer::Posted)
}

pub(crate) async fn conclude(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    agent: &AgentIdV1,
    turn: &turn::Completed,
) -> Result<TurnAnswer, PersonalError> {
    let Some(started_at_ms) = turn.started_at_ms else {
        return Ok(TurnAnswer::Skipped);
    };
    if !turn.inputs_complete
        || turn
            .finished_at_ms
            .is_some_and(|finished| finished < started_at_ms)
    {
        return Ok(TurnAnswer::Skipped);
    }
    if !answers_a_work_message(state, agent, turn).await? {
        return Ok(TurnAnswer::Skipped);
    }
    let agent_ref = AgentRef::new(agent.as_str()).map_err(unavailable)?;
    let candidates = opened
        .reply_candidates(home.clone(), agent_ref.clone())
        .await?;
    let Some(first) = candidates.first() else {
        return Ok(TurnAnswer::Skipped);
    };
    let conversation = first.conversation.clone();
    let deliveries = opened
        .message_deliveries(
            conversation.clone(),
            candidates.iter().map(|message| message.seq).collect(),
        )
        .await?;
    let mut wakes = BTreeSet::new();
    let mut inputs = BTreeSet::new();
    for input in &turn.inputs {
        if !input.taken {
            continue;
        }
        if turn.chat_turn_id.is_some() {
            if let Some(id) = &input.client_message_id {
                inputs.insert(id.as_str());
            }
            continue;
        }
        if let InputOrigin::InboxWake(wake) = &input.origin {
            for message in state
                .store
                .orchestration_wake_messages(&wake.reference)
                .await
                .map_err(unavailable)?
            {
                if message.answered {
                    continue;
                }
                let Some(SenderOrigin::Channel(origin)) = message
                    .interaction
                    .common()
                    .sender
                    .as_ref()
                    .and_then(|sender| sender.origin.as_ref())
                else {
                    continue;
                };
                if origin.organization == opened.organization.as_str()
                    && origin.conversation == conversation.as_str()
                {
                    wakes.insert((origin.delivery.clone(), origin.seq));
                }
            }
        }
    }
    let initial = initial_note(state, agent, turn, &candidates, &deliveries).await?;
    let mut received = inputs
        .iter()
        .filter_map(|input| {
            super::personal_nudges::received_seq(agent.as_str(), &conversation, input)
        })
        .filter(|seq| candidates.iter().any(|message| message.seq == *seq))
        .chain(initial)
        .max();
    for delivery in &deliveries {
        if delivery.agent != agent_ref {
            continue;
        }
        let ids = mention_ids(&opened.organization, &delivery.id);
        let mut taken = wakes.contains(&(delivery.id.as_str().to_owned(), delivery.seq))
            || inputs.contains(ids.input_id.as_str())
            || inputs.contains(dure_app::refused_steer_queue_id(&ids.input_id).as_str());
        // A wake may be coalesced while the first is unread. The inbox's
        // own observation time proves which further messages that same
        // turn read, even when they needed no second wake.
        if !taken
            && !wakes.is_empty()
            && let Some(finished) = turn.finished_at_ms
        {
            let progress = state
                .store
                .orchestration_message_progress(&ids.interaction_id)
                .await
                .map_err(unavailable)?;
            taken = progress.iter().any(|entry| {
                entry
                    .observed_at_ms
                    .is_some_and(|at| at >= started_at_ms && at <= finished)
            });
        }
        if taken {
            received = Some(received.map_or(delivery.seq, |seq: u64| seq.max(delivery.seq)));
        }
    }
    let Some(received) = received else {
        return Ok(TurnAnswer::Skipped);
    };
    // Acceptance can still mean waiting inside the provider. A completed
    // turn proves these inputs were taken; keep that fact in the agent's
    // existing read mark, even when the turn supplied no final text.
    let Decided::Done(_) = opened
        .run(
            home,
            Who::Agent(agent_ref.clone()),
            Command::MarkRead {
                conversation: conversation.clone(),
                seq: received,
            },
        )
        .await?
    else {
        return Ok(TurnAnswer::Skipped);
    };
    let Some(text) = turn
        .response
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    else {
        return Ok(TurnAnswer::NoText);
    };
    let client_id = client_id(agent.as_str(), &turn.key, received);
    let (text, _) = cut(text, dure_team::conversation::MAX_BODY_BYTES);
    let posted = opened
        .answer_turn(
            home,
            agent_ref,
            (conversation.clone(), received),
            started_at_ms,
            text.to_owned(),
            client_id,
        )
        .await?;
    let Decided::Done(Some(seq)) = posted else {
        return Ok(TurnAnswer::Skipped);
    };
    let claim = CallerAgentClaimV1 {
        agent_id: Some(agent.clone()),
        session: None,
    };
    if let Some(sender) = super::notices::resolve(state, &claim).await {
        super::notices::alert_kept(
            state,
            &sender,
            text,
            KeptAt {
                organization: opened.organization.clone(),
                conversation,
                seq,
                answers_the_person: true,
            },
        )
        .await;
    }
    Ok(TurnAnswer::Posted)
}

fn client_id(agent: &str, turn: &str, received: u64) -> ClientId {
    let mut digest = Sha256::new();
    digest.update(agent.as_bytes());
    digest.update([0]);
    digest.update(turn.as_bytes());
    ClientId::new(format!("reply-{:x}-{received}", digest.finalize()))
        .expect("the reply ID uses at most 91 ASCII identifier characters")
}

/// New keeps its first Work note before the Run delivers it. Correlate that
/// existing accepted input; never send the initial prompt a second time.
async fn initial_note(
    state: &ServiceState,
    agent: &AgentIdV1,
    turn: &turn::Completed,
    candidates: &[dure_team::conversation::Message],
    deliveries: &[dure_team::conversation::Delivery],
) -> Result<Option<u64>, PersonalError> {
    if !candidates
        .iter()
        .any(|message| message.client_id.as_str().starts_with("start-"))
    {
        return Ok(None);
    }
    let Some(receipt) = state
        .store
        .agent_spawn_receipt_by_agent_id(agent)
        .await
        .map_err(unavailable)?
    else {
        return Ok(None);
    };
    let client = format!("start-{}", receipt.operation_id.as_str());
    let Some(message) = candidates
        .iter()
        .find(|message| message.client_id.as_str() == client)
    else {
        return Ok(None);
    };
    if !deliveries.iter().any(|delivery| {
        delivery.seq == message.seq
            && delivery.agent.as_str() == agent.as_str()
            && delivery.state == dure_team::conversation::DeliveryState::Taken
    }) {
        return Ok(None);
    }
    Ok(received_initial(&receipt, turn).then_some(message.seq))
}

/// One source rule for automatic replies and answer-only alerts. The initial
/// Run note stays identifiable after it has been answered. This reads only;
/// an unreadable source must not authorize an additional alert.
pub(crate) async fn answers_a_work_message(
    state: &ServiceState,
    agent: &AgentIdV1,
    turn: &turn::Completed,
) -> Result<bool, PersonalError> {
    if turn.inputs.iter().any(|input| {
        matches!(&input.origin, InputOrigin::InboxWake(_))
            || input
                .client_message_id
                .as_ref()
                .is_some_and(|id| id.starts_with("team-mention-"))
    }) {
        return Ok(true);
    }
    let Some(receipt) = state
        .store
        .agent_spawn_receipt_by_agent_id(agent)
        .await
        .map_err(unavailable)?
    else {
        return Ok(false);
    };
    if !received_initial(&receipt, turn) {
        return Ok(false);
    }
    crate::agent_start::note_exists(state, &receipt)
        .await
        .map_err(|error| unavailable(error.code))
}

fn received_initial(
    receipt: &dure_app::AgentSpawnJournalReceiptV1,
    turn: &turn::Completed,
) -> bool {
    receipt.completed.iter().any(|stage| match &stage.evidence {
        AgentSpawnStageEvidenceV1::StructuredPromptDelivery {
            turn_id,
            client_message_id,
            ..
        } => {
            turn.chat_turn_id.as_ref() == Some(turn_id)
                && turn.inputs.iter().any(|input| {
                    input.taken
                        && input.client_message_id.as_deref() == Some(client_message_id.as_str())
                })
        }
        AgentSpawnStageEvidenceV1::PromptDelivery { .. } => {
            turn.chat_turn_id.is_none()
                && turn.initial_prompt_digest.is_some()
                && turn.initial_prompt_digest == receipt.plan.request.prompt_digest
        }
        _ => false,
    })
}

fn unavailable(error: impl std::fmt::Display) -> PersonalError {
    PersonalError::Unavailable(format!(
        "the completed personal reply could not be read: {error}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reply_identity_is_stable_and_fits_for_the_largest_sequence() {
        let id = client_id("agent-1", "runtime-turn-1", u64::MAX);
        assert_eq!(id, client_id("agent-1", "runtime-turn-1", u64::MAX));
        assert_ne!(id, client_id("agent-2", "runtime-turn-1", u64::MAX));
        assert_ne!(id, client_id("agent-1", "runtime-turn-2", u64::MAX));
        assert!(id.as_str().len() <= 91);
    }

    #[test]
    fn shared_person_reply_and_conversation_instructions_carry_the_command_block_reminder() {
        let agent = AgentIdV1::new("agent-1").unwrap();
        let conversation = crate::agent_goal::tool_instructions(&agent);
        for text in [HOW_TO_ANSWER, HOW_TO_ANSWER_MANUALLY, conversation.as_str()] {
            assert!(text.contains(COMMAND_BLOCK_REMINDER), "{text}");
        }
    }
}
