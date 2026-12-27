//! The person's words in a wake, taken from the personal store. The origin
//! names a place to look; neither its label nor an agent's claim makes it
//! the person's message. Reading this preview marks nothing read.
use agent_orchestration::domain::SenderOrigin;
use dure_app_sqlite::WokenInteractionV1;
use dure_provider_profile::transcript::inbox_wake::InboxWake;
use dure_team::id::ResourceId;

use crate::{BackendDispatchError, ServiceState, orchestration_store_error};

const MAX_PREVIEW_BYTES: usize = 12 * 1024;
const MAX_WORD_BYTES: usize = 2048;
pub(super) const UNAVAILABLE: &str = "provider_wake_person_message_unavailable";

pub(super) struct WorkMessage {
    pub sent_at_ms: i64,
    pub conversation: ResourceId,
    pub seq: u64,
}

pub(super) async fn include(
    state: &ServiceState,
    handoff: String,
    reference: &str,
    through: Option<u64>,
    queued_input: bool,
) -> Result<(String, Option<WorkMessage>), BackendDispatchError> {
    let messages = match through {
        Some(through) => {
            state
                .store
                .orchestration_pending_channel_wakes(reference, through)
                .await
        }
        None => state.store.orchestration_wake_messages(reference).await,
    }
    .map_err(orchestration_store_error)?;
    if !messages.iter().any(|message| origin(message).is_some()) {
        return Ok((handoff, None));
    }
    let (opened, _) = crate::phone_hub::personal_ops::opened(state, None).await?;
    let mut preview = String::new();
    let mut work_message = None;
    let mut seen = std::collections::BTreeSet::new();
    'previews: for message in &messages {
        let Some(origin) = origin(message) else {
            continue;
        };
        if origin.organization != opened.organization.as_str() {
            continue;
        }
        // The words are a preview: leave out anything that cannot be named
        // or read, so the wake still reaches the agent's inbox.
        let Ok(conversation) = ResourceId::new(&origin.conversation) else {
            continue;
        };
        let work = queued_input && dure_app_sqlite::owner_work_message(&message.interaction);
        // A post can advance the reply position past a message still held
        // by a draft. Only the provider record decides whether to replay it.
        let people = if work {
            opened
                .authored_message(conversation, origin.seq)
                .await
                .map(|person| person.into_iter().collect())
        } else if message
            .interaction
            .common()
            .id
            .as_str()
            .starts_with("message.team-remind.")
        {
            crate::phone_hub::personal_nudges::wake_messages(
                state,
                &opened,
                conversation,
                origin.seq,
                message.interaction.common().id.as_str(),
            )
            .await
        } else {
            opened
                .person_message(conversation, origin.seq)
                .await
                .map(|person| person.into_iter().collect())
        };
        let Ok(people) = people else {
            continue;
        };
        for person in people {
            if !seen.insert((person.conversation.clone(), person.seq)) {
                continue;
            }
            let words = clean(&person.body);
            let (words, cut) = crate::agent_final_response::cut(&words, MAX_WORD_BYTES);
            let mut part = format!(
                "Message {} in {}:\n{words}\n",
                person.seq, origin.conversation
            );
            if cut {
                part.push_str("[Message continues in the inbox.]\n");
            }
            for file in &person.attachments {
                let path = match opened.receive(file).await {
                    Ok(path) => format!("File: {}\n", clean(&path.to_string_lossy())),
                    Err(_) => format!("File unavailable: {}\n", clean(&file.name)),
                };
                if part.len() + path.len() > MAX_PREVIEW_BYTES / 2 {
                    part.push_str("[More file paths are in the inbox.]\n");
                    break;
                }
                part.push_str(&path);
            }
            if quoted_bytes(&preview) + quoted_bytes(&part) > MAX_PREVIEW_BYTES - 64 {
                preview.push_str("[More messages are in the inbox.]\n");
                break 'previews;
            }
            if work {
                work_message = Some(WorkMessage {
                    sent_at_ms: message.recorded_at_ms,
                    conversation: person.conversation.clone(),
                    seq: person.seq,
                });
            }
            preview.push_str(&part);
        }
    }
    if !preview.is_empty() {
        return Ok((
            InboxWake::with_person_messages(&handoff, &preview),
            work_message,
        ));
    }
    Ok((handoff, None))
}

fn origin(message: &WokenInteractionV1) -> Option<&agent_orchestration::domain::ChannelOrigin> {
    if message.answered {
        return None;
    }
    match message
        .interaction
        .common()
        .sender
        .as_ref()?
        .origin
        .as_ref()?
    {
        SenderOrigin::Channel(origin) => Some(origin),
    }
}

fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .collect()
}

fn quoted_bytes(text: &str) -> usize {
    text.len() + text.lines().count() * 2
}
