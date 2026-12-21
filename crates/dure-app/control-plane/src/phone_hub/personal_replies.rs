//! The backend returns a completed turn's own words to the person whose
//! Work input that turn received. Both interfaces use this one owner.

use std::collections::BTreeSet;

use agent_orchestration::domain::SenderOrigin;
use dure_app::AgentIdV1;
use dure_provider_profile::transcript::final_turn::InputOrigin;
use dure_team::id::{AgentRef, ClientId, HomeId};
use sha2::{Digest, Sha256};

use crate::agent_final_response::{cut, turn};
use crate::team::{Decided, Opened, PersonalError};
use crate::{ServiceState, caller_agent_claim::CallerAgentClaimV1};

use super::personal_direct::KeptAt;
use super::personal_route::mention_ids;

pub(super) async fn finish(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    agent: &AgentIdV1,
) -> Result<bool, PersonalError> {
    let candidates = opened
        .reply_candidates(
            home.clone(),
            AgentRef::new(agent.as_str()).map_err(unavailable)?,
        )
        .await?;
    let Some(first) = candidates.first() else {
        return Ok(false);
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
        return Ok(false);
    }
    let Some(completed) = turn::read(state, agent).await.map_err(unavailable)? else {
        return Ok(false);
    };
    answer(state, opened, home, agent, &completed).await
}

pub(crate) async fn answer(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    agent: &AgentIdV1,
    turn: &turn::Completed,
) -> Result<bool, PersonalError> {
    let Some(started_at_ms) = turn.started_at_ms else {
        return Ok(false);
    };
    if !turn.inputs_complete
        || turn
            .finished_at_ms
            .is_some_and(|finished| finished < started_at_ms)
    {
        return Ok(false);
    }
    let Some(text) = turn
        .response
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    else {
        return Ok(false);
    };
    let agent_ref = AgentRef::new(agent.as_str()).map_err(unavailable)?;
    let candidates = opened
        .reply_candidates(home.clone(), agent_ref.clone())
        .await?;
    let Some(first) = candidates.first() else {
        return Ok(false);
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
    let mut received = None;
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
        return Ok(false);
    };
    let client_id = client_id(agent.as_str(), &turn.key, received);
    let (text, _) = cut(text, dure_team::conversation::MAX_BODY_BYTES);
    let posted = opened
        .answer_turn(
            home,
            agent_ref,
            conversation.clone(),
            received,
            started_at_ms,
            text.to_owned(),
            client_id,
        )
        .await?;
    let Decided::Done(Some(seq)) = posted else {
        return Ok(false);
    };
    let claim = CallerAgentClaimV1 {
        agent_id: Some(agent.clone()),
        session: None,
    };
    if let Some(sender) = super::notices::resolve(state, &claim).await {
        super::notices::alert_kept(
            state,
            &sender,
            &text,
            KeptAt {
                organization: opened.organization.clone(),
                conversation,
                seq,
                answers_the_person: true,
            },
        )
        .await;
    }
    Ok(true)
}

fn client_id(agent: &str, turn: &str, received: u64) -> ClientId {
    let mut digest = Sha256::new();
    digest.update(agent.as_bytes());
    digest.update([0]);
    digest.update(turn.as_bytes());
    ClientId::new(format!("reply-{:x}-{received}", digest.finalize()))
        .expect("the reply ID uses at most 91 ASCII identifier characters")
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
}
