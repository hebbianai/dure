//! `interaction.wake.inspect`: who sent what an agent's inbox wake told it
//! about. A conversation holds only the wake's prompt, which names one
//! delivery; a view reads the messages behind it here to show them as the
//! system row they are. It marks nothing read. Like the conversation itself,
//! any client of this backend may read them, but only by a reference a wake
//! names (`names_one_delivery`): one delivery and the messages its prompt
//! was written for, never a search of the inbox.
use agent_orchestration::domain::{
    DecisionAnswer, InteractionRecord, InteractionSender, ResponseSpec,
};
use dure_app_sqlite::WokenInteractionV1;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{BackendDispatchError, ServiceState, orchestration_store_error};
use crate::interaction_wake::names_one_delivery;

/// What one answer carries: at most this many messages, together at most
/// this many bytes as sent, so it stays well inside a client's response
/// bound. The rest are only counted. One message is far smaller, so an
/// answer that names any holds the first.
const MAX_MESSAGES: usize = 50;
const MAX_MESSAGE_BYTES: usize = 512 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InspectWakeRequest {
    schema_version: u16,
    /// The delivery the wake's prompt names, as it names it.
    reference: String,
}

pub(super) async fn inspect(
    state: &ServiceState,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let invalid = || BackendDispatchError::terminal("orchestration_request_invalid");
    let request: InspectWakeRequest = serde_json::from_value(body).map_err(|_| invalid())?;
    if request.schema_version != agent_orchestration::domain::INTERACTION_SCHEMA_VERSION
        || !names_one_delivery(&request.reference)
    {
        return Err(invalid());
    }
    let mut woken = state
        .store
        .orchestration_wake_messages(&request.reference)
        .await
        .map_err(orchestration_store_error)?;
    let total = woken.len();
    for row in woken.iter_mut().take(MAX_MESSAGES) {
        crate::child_result_delivery::requests::refresh(state, &mut row.interaction).await?;
    }
    let mut sent_bytes = 0;
    let messages: Vec<Value> = woken
        .iter()
        .take(MAX_MESSAGES)
        .map(message)
        .take_while(|message| {
            sent_bytes += message.to_string().len();
            sent_bytes <= MAX_MESSAGE_BYTES
        })
        .collect();
    Ok(json!({
        "schemaVersion": request.schema_version,
        "reference": request.reference,
        "total": total,
        "messages": messages,
    }))
}

fn message(woken: &WokenInteractionV1) -> Value {
    let told = WokenMessage::of(woken);
    let common = woken.interaction.common();
    let mut message = json!({
        "interactionId": common.id,
        "kind": if woken.answered { "answer" } else { "message" },
        "title": common.title,
        "text": told.text,
        "recordedAtMs": woken.recorded_at_ms,
    });
    if told.framed {
        message["framed"] = json!(true);
    }
    if let Some(InteractionSender {
        agent,
        label,
        remote,
        origin,
        ..
    }) = told.sender
    {
        if let Some(agent) = agent {
            message["agentId"] = json!(agent);
        }
        if let Some(label) = label {
            message["label"] = json!(label);
        }
        // An agent on another backend, as a link read it (#1799), beside the
        // label an app that doesn't read this shows.
        if let Some(remote) = remote {
            message["remote"] = json!(remote);
        }
        // Where on this backend it came from: a channel that mentioned the
        // agent (#2651). A view knows a mention by this, never by the label
        // any sender can write.
        if let Some(origin) = origin {
            message["origin"] = json!(origin);
        }
    }
    message
}

/// What a wake told its agent about one interaction: who sent it and what it
/// said. The app's read and a phone's chat (`phone_hub::inbox_wakes`) show
/// the same.
pub(crate) struct WokenMessage<'a> {
    /// The message's sender, or the answer's when the wake brought one.
    pub(crate) sender: Option<&'a InteractionSender>,
    /// A link framed it around another machine's text, which the quote that
    /// ends it holds (#1799).
    pub(crate) framed: bool,
    /// The message, or the answer given.
    pub(crate) text: String,
}

impl<'a> WokenMessage<'a> {
    pub(crate) fn of(woken: &'a WokenInteractionV1) -> Self {
        let common = woken.interaction.common();
        let sender = if woken.answered {
            woken
                .interaction
                .answer()
                .and_then(|answer| answer.sender.as_ref())
        } else {
            common.sender.as_ref()
        };
        Self {
            sender,
            framed: crate::client_link::framed_by_a_link(common.id.as_str()),
            text: text_of(woken),
        }
    }
}

/// What the agent was told: the message's text, or the answer given.
fn text_of(woken: &WokenInteractionV1) -> String {
    let answer = woken
        .answered
        .then(|| woken.interaction.answer())
        .flatten()
        .map(|receipt| &receipt.answer);
    match (answer, &woken.interaction) {
        (None, interaction) => interaction.common().description_markdown.clone(),
        (Some(DecisionAnswer::Text { value }), _) => value.clone(),
        (
            Some(DecisionAnswer::Select { option_ids }),
            InteractionRecord::Decision {
                response: ResponseSpec::Select { options, .. },
                ..
            },
        ) => options
            .iter()
            .filter(|option| option_ids.contains(&option.id))
            .map(|option| option.label.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        (Some(DecisionAnswer::Select { .. }), _) => String::new(),
    }
}
