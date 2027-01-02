//! Verifiable references to a single person-authored message (#5695).
//!
//! Minting a quote requires reading the source conversation; resolving it by
//! its unguessable id returns only that message (and any question it directly
//! settled), never the rest of the conversation.

use serde::{Deserialize, Serialize};

use crate::ask::{AskAnswer, AskResponse};
use crate::conversation::{ConversationKind, PersonOrigin};
use crate::id::{
    AgentRef, DeviceId, Handle, PrincipalId, PrincipalKind, QuoteId, ResourceId, RoleName,
};
use crate::principal::{OrganizationKind, Standing};

/// A stored quote reference pointing to one message in a conversation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Quote {
    pub id: QuoteId,
    pub conversation: ResourceId,
    pub seq: u64,
    pub created_by: PrincipalId,
    pub created_at_ms: i64,
}

/// Who wrote the quoted message: always a person. In a team space, their
/// membership record names which person spoke and whether their device signed
/// the message as it stands.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotedAuthor {
    pub principal: PrincipalId,
    pub kind: PrincipalKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<Handle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<RoleName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<Standing>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub signed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_at_ms: Option<u64>,
    /// How the person's message arrived when the backend proved the connection
    /// (`app` or `phone`), never taken from a request body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<PersonOrigin>,
}

/// Minimal provenance of where the person spoke, without revealing the
/// conversation id, sequence number, private channel name, or any other
/// message in it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotedPlace {
    pub organization_kind: OrganizationKind,
    pub conversation_kind: ConversationKind,
    /// Shown only for an open channel. Private channel names are omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_name: Option<String>,
    /// In a direct conversation with an agent, which agent the person was
    /// speaking with, so a receiver can tell whether words were directed to
    /// another agent or explicitly extend to them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with_agent: Option<AgentRef>,
    /// Filled by the backend when the agent's current or last name is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with_agent_name: Option<String>,
    /// True when the quoted message was posted inside a thread.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_thread: bool,
    /// True when the quoted message replied to an earlier non-question message
    /// (without exposing the earlier message's text or sequence number).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_reply: bool,
}

/// The question the quoted message directly settled, such as an answered
/// permission question (`permission: true`). Never included for a secret
/// prompt or a plain reply to an ordinary message.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotedQuestion {
    pub body: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub permission: bool,
    pub asked_by: PrincipalId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_by_agent: Option<AgentRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_by_agent_name: Option<String>,
    pub asked_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<AskResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<AskAnswer>,
}

/// Authoritative facts returned when resolving a verifiable quote reference.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedQuote {
    pub id: QuoteId,
    pub author: QuotedAuthor,
    pub body: String,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_at_ms: Option<i64>,
    pub quoted_at_ms: i64,
    pub place: QuotedPlace,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<QuotedQuestion>,
}
