//! That the sender of a message deleted it, as a row of an agent's
//! conversation says it (#5097).
//!
//! It is evidence rather than a body of its own, so a reader that does not
//! know it leaves it out. The store writes one such row where the delete
//! happened, and gives a client the message's own row as the same fact
//! (`agent_deleted_messages.rs` in `dure-app-sqlite`). The desktop chat reads
//! it in `src/lib/agents/chat/deletedMessage.ts`, and the phone hub sends it
//! on from [`AgentDeletedMessageV1::read`].

use super::AgentTimelineItemBodyV1;
use crate::AgentClientMessageIdV1;

const NAMESPACE: &str = "dure.delivery";
const KIND: &str = "deleted";
const CLIENT_MESSAGE_ID: &str = "clientMessageId";

/// The row that a client reads as the fact that its message was deleted,
/// instead of what the conversation holds there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentDeletedMessageWasV1 {
    /// The message's own row: a client says there that it was deleted,
    /// without the words.
    Message,
    /// Dure's word that the message's delivery could not be confirmed. It
    /// draws nothing. A client still reads from it why a turn that the
    /// message began ended as failed.
    Unconfirmed,
}

impl AgentDeletedMessageWasV1 {
    const fn word(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Unconfirmed => "unconfirmed",
        }
    }
}

/// That the sender of the message `client_message_id` deleted it. With no
/// `was`, the row only says so, where the delete happened or where the
/// message stood before a turn took its copy: a client draws nothing for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentDeletedMessageV1 {
    pub client_message_id: AgentClientMessageIdV1,
    pub was: Option<AgentDeletedMessageWasV1>,
}

impl AgentDeletedMessageV1 {
    /// The fact `body` holds when it says that a message was deleted; `None`
    /// for any other body.
    #[must_use]
    pub fn read(body: &AgentTimelineItemBodyV1) -> Option<Self> {
        let AgentTimelineItemBodyV1::ProviderEvidence {
            namespace,
            kind,
            value,
        } = body
        else {
            return None;
        };
        if namespace != NAMESPACE || kind != KIND {
            return None;
        }
        let client_message_id =
            AgentClientMessageIdV1::new(value.get(CLIENT_MESSAGE_ID)?.as_str()?).ok()?;
        let was = [
            AgentDeletedMessageWasV1::Message,
            AgentDeletedMessageWasV1::Unconfirmed,
        ]
        .into_iter()
        .find(|was| value.get(was.word()).and_then(serde_json::Value::as_bool) == Some(true));
        Some(Self {
            client_message_id,
            was,
        })
    }

    /// The row's body. Its value is an object so that it can say more later,
    /// such as whether the agent was told.
    #[must_use]
    pub fn into_body(self) -> AgentTimelineItemBodyV1 {
        let mut value = serde_json::Map::new();
        value.insert(
            CLIENT_MESSAGE_ID.to_owned(),
            self.client_message_id.as_str().into(),
        );
        if let Some(was) = self.was {
            value.insert(was.word().to_owned(), true.into());
        }
        AgentTimelineItemBodyV1::ProviderEvidence {
            namespace: NAMESPACE.to_owned(),
            kind: KIND.to_owned(),
            value: value.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The desktop chat and the phone hub read these words.
    #[test]
    fn the_row_reads_back_as_it_was_written() {
        let id = AgentClientMessageIdV1::new("message-1").unwrap();
        for (was, written) in [
            (None, serde_json::json!({"clientMessageId": "message-1"})),
            (
                Some(AgentDeletedMessageWasV1::Message),
                serde_json::json!({"clientMessageId": "message-1", "message": true}),
            ),
            (
                Some(AgentDeletedMessageWasV1::Unconfirmed),
                serde_json::json!({"clientMessageId": "message-1", "unconfirmed": true}),
            ),
        ] {
            let fact = AgentDeletedMessageV1 {
                client_message_id: id.clone(),
                was,
            };
            let body = fact.clone().into_body();
            assert_eq!(
                serde_json::to_value(&body).unwrap(),
                serde_json::json!({
                    "type": "provider_evidence", "namespace": "dure.delivery",
                    "kind": "deleted", "value": written,
                })
            );
            assert_eq!(AgentDeletedMessageV1::read(&body), Some(fact));
        }
    }

    #[test]
    fn another_row_says_nothing_of_a_delete() {
        let evidence =
            |namespace: &str, kind: &str, value| AgentTimelineItemBodyV1::ProviderEvidence {
                namespace: namespace.to_owned(),
                kind: kind.to_owned(),
                value,
            };
        let named = serde_json::json!({"clientMessageId": "message-1"});
        for body in [
            evidence("dure.delivery", "confirmed", named.clone()),
            evidence("provider.codex", "deleted", named),
            evidence("dure.delivery", "deleted", serde_json::json!({})),
            evidence(
                "dure.delivery",
                "deleted",
                serde_json::json!({"clientMessageId": ""}),
            ),
        ] {
            assert_eq!(AgentDeletedMessageV1::read(&body), None, "{body:?}");
        }
    }
}
