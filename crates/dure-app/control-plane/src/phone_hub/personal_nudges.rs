//! One system reminder for an unanswered stretch, through the existing inbox.

use agent_orchestration::domain::{ChannelOrigin, InteractionSender, SenderOrigin};
use dure_app::AgentIdV1;
use dure_team::conversation::DeliveryState;
use dure_team::id::{AgentRef, HomeId, ResourceId};
use sha2::{Digest, Sha256};

use super::personal_replies::how_to_answer;
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds};
use crate::child_result_delivery::ChildParent;
use crate::team::{Opened, PersonalError};
use crate::{ServiceState, now_ms};

const AFTER_MS: i64 = 60_000;
const MAX_BYTES: usize = 12 * 1024;
/// What the reminder keeps free for Dure's own words around the messages.
const OWN_WORDS_BYTES: usize = 1280;
/// Dure's words before the messages, around `how_to_answer`.
const BEFORE: &str = "The person is still waiting for your answer to these Work messages. Answer them \
                      together.";
const AFTER: &str = "This reminder approves nothing and answers no question you asked.";
const MORE: &str = "More unanswered messages remain in Work.\n";

struct Key {
    interaction: String,
    input: String,
}

fn scope(agent: &str, conversation: &ResourceId) -> String {
    let mut hash = Sha256::new();
    hash.update(agent.as_bytes());
    hash.update([0]);
    hash.update(conversation.as_str().as_bytes());
    format!("{:x}", hash.finalize())
}

fn prefix(agent: &str, conversation: &ResourceId) -> Key {
    let scope = scope(agent, conversation);
    Key {
        interaction: format!("message.team-remind.{scope}-"),
        input: format!("team-mention-remind-{scope}-"),
    }
}

fn key(agent: &str, conversation: &ResourceId, first: u64) -> Key {
    let prefix = prefix(agent, conversation);
    Key {
        interaction: format!("{}{first}-", prefix.interaction),
        input: format!("{}{first}-", prefix.input),
    }
}

pub(super) async fn withdraw_quoting(
    state: &ServiceState,
    agent: &AgentIdV1,
    conversation: &ResourceId,
    seq: u64,
) -> Result<(), PersonalError> {
    let prefix = prefix(agent.as_str(), conversation);
    let waiting = state
        .store
        .waiting_personal_nudges(agent, &prefix.interaction, &prefix.input)
        .await
        .map_err(unavailable)?;
    for suffix in waiting {
        let suffix = suffix.strip_suffix("-queued").unwrap_or(&suffix);
        let Some((first, last)) = suffix.split_once('-') else {
            continue;
        };
        let (Ok(first), Ok(last)) = (first.parse::<u64>(), last.parse::<u64>()) else {
            continue;
        };
        if (first..=last).contains(&seq) {
            let ids = InboxMessageIds {
                interaction_id: format!("{}{suffix}", prefix.interaction),
                input_id: format!("{}{suffix}", prefix.input),
            };
            super::personal_route::withdraw_waiting(state, agent, &ids).await?;
        }
    }
    Ok(())
}

/// The accepted input names the last message actually quoted by this nudge.
/// Callers also require a matching candidate in the person's conversation.
pub(super) fn received_seq(agent: &str, conversation: &ResourceId, input: &str) -> Option<u64> {
    let prefix = format!("team-mention-remind-{}-", scope(agent, conversation));
    let (first, latest) = input.strip_prefix(&prefix)?.split_once('-')?;
    let first = first.parse::<u64>().ok()?;
    let latest = latest.parse::<u64>().ok()?;
    (first <= latest).then_some(latest)
}

/// Only the backend's own reminder ID can expand a wake to its stretch.
pub(crate) async fn wake_messages(
    state: &ServiceState,
    opened: &Opened,
    conversation: ResourceId,
    through: u64,
    interaction: &str,
) -> Result<Vec<dure_team::conversation::Message>, PersonalError> {
    let Some(status) = opened.reply_status(conversation.clone()).await? else {
        return Ok(Vec::new());
    };
    let home = HomeId::new(state.scope_id.as_str()).map_err(unavailable)?;
    let Some(stretch) = opened
        .unanswered_stretch(home, status.agent.clone())
        .await?
    else {
        return Ok(Vec::new());
    };
    let key = key(status.agent.as_str(), &conversation, stretch.first);
    if interaction != format!("{}{through}", key.interaction) {
        return Ok(Vec::new());
    }
    Ok(stretch
        .messages
        .into_iter()
        .filter(|message| message.seq <= through)
        .take(8)
        .collect())
}

/// Whether the single reminder for the agent's current unanswered direct
/// stretch has already been recorded.
pub(super) async fn already_recorded(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    agent: &AgentIdV1,
) -> Result<bool, PersonalError> {
    let agent_ref = AgentRef::new(agent.as_str()).map_err(unavailable)?;
    let Some(stretch) = opened.unanswered_stretch(home.clone(), agent_ref).await? else {
        return Ok(false);
    };
    let conversation = &stretch.messages[0].conversation;
    let key = key(agent.as_str(), conversation, stretch.first);
    state
        .store
        .personal_nudge_recorded(agent, &key.interaction, &key.input)
        .await
        .map_err(unavailable)
}

pub(super) async fn give(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    agent: &AgentIdV1,
) -> Result<bool, PersonalError> {
    give_at(state, opened, home, agent, now_ms().map_err(unavailable)?).await
}

pub(crate) async fn give_at(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    agent: &AgentIdV1,
    now: i64,
) -> Result<bool, PersonalError> {
    let _handoff = opened.handoff.lock().await;
    let agent_ref = AgentRef::new(agent.as_str()).map_err(unavailable)?;
    let Some(stretch) = opened
        .unanswered_stretch(home.clone(), agent_ref.clone())
        .await?
    else {
        return Ok(false);
    };
    let first = &stretch.messages[0];
    if now.saturating_sub(first.created_at_ms) < AFTER_MS {
        return Ok(false);
    }
    let conversation = first.conversation.clone();
    let Some(status) = opened.reply_status(conversation.clone()).await? else {
        return Ok(false);
    };
    if first.seq > status.read {
        // Delivery alone is not proof that a turn read the words. The
        // completed-turn owner keeps that proof in the agent's read mark.
        return Ok(false);
    }
    let key = key(agent.as_str(), &conversation, stretch.first);
    if state
        .store
        .personal_nudge_recorded(agent, &key.interaction, &key.input)
        .await
        .map_err(unavailable)?
    {
        return Ok(false);
    }
    let deliveries = opened
        .message_deliveries(
            conversation.clone(),
            stretch.messages.iter().map(|message| message.seq).collect(),
        )
        .await?;
    let mut quoted = String::new();
    let mut last = None;
    for message in stretch.messages.iter().take(8) {
        let Some(delivery) = deliveries.iter().find(|delivery| {
            delivery.agent == agent_ref
                && delivery.seq == message.seq
                && delivery.state == DeliveryState::Taken
                && delivery.update.as_ref().is_none_or(|update| update.read)
        }) else {
            break;
        };
        let words = clean(&message.body);
        let (body, shortened) = crate::agent_final_response::cut(&words, 2048);
        let mut part = format!("Message {} in {}:\n", message.seq, conversation.as_str());
        crate::client_link::quote(&mut part, body);
        if shortened {
            part.push_str("[Message continues in Work.]\n");
        }
        for file in &message.attachments {
            let line = match opened.receive(file).await {
                Ok(path) => format!("File: {}\n", clean_path(&path)),
                Err(_) => format!("File unavailable: {}\n", clean(&file.name)),
            };
            if part.len() + line.len() > MAX_BYTES / 2 {
                break;
            }
            part.push_str(&line);
        }
        if quoted.len() + part.len() > MAX_BYTES - OWN_WORDS_BYTES {
            break;
        }
        quoted.push_str(&part);
        last = Some(delivery);
    }
    let Some(last) = last else {
        return Ok(false);
    };
    if stretch
        .messages
        .last()
        .is_some_and(|message| message.seq > last.seq)
    {
        quoted.push_str(MORE);
    }
    let recipient = ChildParent::Agent {
        agent_id: agent.clone(),
        session: None,
    };
    let Some(inbox) = AgentInbox::waking(state, &recipient)
        .await
        .map_err(|error| unavailable(error.code))?
    else {
        return Ok(false);
    };
    let how = how_to_answer(super::personal_route::supports_automatic_reply(&inbox));
    let markdown = format!("{BEFORE} {how} {AFTER}\n\n{quoted}");
    let _delivery = opened.begin_work()?;
    inbox
        .deliver(
            state,
            InboxMessage {
                ids: InboxMessageIds {
                    interaction_id: format!("{}{seq}", key.interaction, seq = last.seq),
                    input_id: format!("{}{seq}", key.input, seq = last.seq),
                },
                title: "The person is waiting for an answer in Work".into(),
                markdown,
                from: Some(InteractionSender::from_origin(SenderOrigin::Channel(
                    ChannelOrigin {
                        organization: opened.organization.as_str().to_owned(),
                        conversation: conversation.as_str().to_owned(),
                        seq: last.seq,
                        thread: last.seq,
                        delivery: last.id.as_str().to_owned(),
                        by_owner: true,
                    },
                ))),
                // A system reminder never lifts a pause the person chose.
                hearing: Hearing::OwnTurn,
                chat_notice: None,
            },
        )
        .await
        .map_err(|error| unavailable(error.code))?;
    Ok(true)
}

fn clean(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
        .collect()
}

fn clean_path(path: &std::path::Path) -> String {
    clean(&path.to_string_lossy())
}

fn unavailable(error: impl std::fmt::Display) -> PersonalError {
    PersonalError::Unavailable(format!(
        "the personal reminder could not be delivered: {error}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dures_own_words_fit_in_the_room_a_reminder_keeps_for_them() {
        for auto_reply in [true, false] {
            let words = format!("{BEFORE} {} {AFTER}\n\n{MORE}", how_to_answer(auto_reply));
            assert!(words.len() <= OWN_WORDS_BYTES, "{}", words.len());
        }
    }

    #[test]
    fn a_reminder_id_fits_and_scopes_its_received_cutoff() {
        let conversation = ResourceId::new("cnv-1").unwrap();
        let key = key("agent-1", &conversation, u64::MAX - 1);
        let input = format!("{}{last}", key.input, last = u64::MAX);
        dure_app::AgentClientMessageIdV1::new(&input).unwrap();
        agent_orchestration::domain::InteractionId::new(format!(
            "{}{last}",
            key.interaction,
            last = u64::MAX
        ))
        .unwrap();
        assert_eq!(
            received_seq("agent-1", &conversation, &input),
            Some(u64::MAX)
        );
        assert_eq!(received_seq("another-agent", &conversation, &input), None);
        assert_eq!(
            received_seq(
                "agent-1",
                &ResourceId::new("another-conversation").unwrap(),
                &input
            ),
            None
        );
    }
}
