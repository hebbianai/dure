//! Refused sends to an Agent: its Chat's input, and what the app's composer
//! writes in its terminal. A message that comes in steps from an older client
//! is left out: there a refused step is how the next one is chosen.
//!
//! A Chat's message keeps its ID over its tries, and the store keeps it under
//! that ID once it is taken: `dure diagnostics` looks there for what became of
//! a refused one. A message in a terminal has no ID.

use std::sync::Arc;

use dure_app::{
    AgentClientMessageIdV1, AgentInputOriginV1, AgentInputReceiptV1, AgentInteractionSessionIdV1,
    AgentTurnEffectStateV1,
};
use serde_json::Value;

use super::{AskedBy, Refusal, Stage, append, link, reason};
use crate::agent_conversation_api::{
    AgentConversationApiErrorV1, DELIVER_INPUT_OPERATION, refused_steer_requeue_id,
};
use crate::{BackendDispatchError, ServiceState, control_plane_release_version, now_ms};

struct ChatMessage {
    session: AgentInteractionSessionIdV1,
    id: AgentClientMessageIdV1,
}

/// A request to send a message, kept until its answer is known.
pub(crate) struct AskedSend {
    chat: Option<ChatMessage>,
    asked_by: AskedBy,
}

impl AskedSend {
    /// None for a request that sends no message.
    pub(super) fn of(
        operation: &str,
        body: &Value,
        origin: Option<&AgentInputOriginV1>,
    ) -> Option<Self> {
        let text = |field: &str| body.get(field).and_then(Value::as_str);
        match operation {
            DELIVER_INPUT_OPERATION => Some(Self {
                chat: Some(ChatMessage {
                    session: AgentInteractionSessionIdV1::new(text("interactionSessionId")?)
                        .ok()?,
                    id: AgentClientMessageIdV1::new(text("clientMessageId")?).ok()?,
                }),
                asked_by: match origin {
                    Some(AgentInputOriginV1::Person) => AskedBy::Person,
                    _ => AskedBy::Unknown,
                },
            }),
            // Only the app's composer sends text this way.
            "agent_runtime.native.input" => text("text").map(|_| Self {
                chat: None,
                asked_by: AskedBy::Person,
            }),
            _ => None,
        }
    }

    /// Writes down that the message was refused, if it was. Returns at once.
    pub(super) fn answered(
        self,
        state: &Arc<ServiceState>,
        answer: &Result<Value, BackendDispatchError>,
    ) {
        let Some(reason) = answer.as_ref().err().and_then(reason) else {
            return;
        };
        let (Ok(at), Some(root)) = (now_ms(), state.canonical_descriptor_path.parent()) else {
            return;
        };
        let refusal = Refusal {
            at,
            release: control_plane_release_version(),
            operation: "send",
            stage: match reason.as_str() {
                "backend_busy" | "recovering" => Stage::Admission,
                _ => Stage::Delivery,
            },
            reason,
            asked_by: self.asked_by,
            // `cli/lib/local-refusals.mjs` makes the same one from the store.
            link: self
                .chat
                .as_ref()
                .map(|chat| link(&format!("send\0{}\0{}", chat.session, chat.id))),
        };
        let root = root.to_owned();
        let state = Arc::clone(state);
        tokio::spawn(async move {
            if let Some(chat) = &self.chat
                && may_have_got_through(&state, chat).await
            {
                return;
            }
            drop(state);
            let _ = tokio::task::spawn_blocking(move || append(&root, at, &refusal)).await;
        });
    }
}

/// Whether an earlier try got through, or nobody can tell: the refusal then
/// stopped no message.
async fn may_have_got_through(state: &ServiceState, chat: &ChatMessage) -> bool {
    let requeued = refused_steer_requeue_id(&chat.id).ok();
    for id in [Some(&chat.id), requeued.as_ref()].into_iter().flatten() {
        match state.agent_conversations.kept(&chat.session, id).await {
            Ok(None) | Err(AgentConversationApiErrorV1::NotFound) => {}
            Ok(Some(AgentInputReceiptV1::Turn { receipt }))
                if receipt.state == AgentTurnEffectStateV1::Failed
                    && !dure_app::agent_input_is_unconfirmed(receipt.provider_receipt.as_ref()) => {
            }
            Ok(Some(_)) | Err(_) => return true,
        }
    }
    false
}
