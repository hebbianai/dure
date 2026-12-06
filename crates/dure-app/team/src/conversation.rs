//! Conversations, messages and threads, as the host records them.

use serde::{Deserialize, Serialize};

use crate::id::{AgentRef, ClientId, DeliveryId, HomeId, PrincipalId, PrincipalKind, ResourceId};

/// The longest message body, in bytes.
pub const MAX_BODY_BYTES: usize = 16 * 1024;
/// The longest channel name, in bytes.
pub const MAX_NAME_BYTES: usize = 80;
/// The most principals one message may mention.
pub const MAX_MENTIONS: usize = 20;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationKind {
    Channel,
    /// A direct conversation between two principals. Always private.
    Dm,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    /// Every member of the organization may read and join.
    Open,
    Private,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub id: ResourceId,
    pub kind: ConversationKind,
    pub visibility: Visibility,
    /// A channel's name. A direct conversation has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The sequence number of its newest message, or zero.
    pub last_seq: u64,
}

/// One message. Its place is `(conversation, seq)` and never changes: an
/// edit or a delete keeps the sequence number.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    /// The message as a resource, for what is asked on one message.
    pub id: ResourceId,
    pub conversation: ResourceId,
    pub seq: u64,
    /// The top-level message this one replies to. A reply to a reply
    /// belongs to the same root: threads are one level deep.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root: Option<u64>,
    pub author: PrincipalId,
    /// The person an agent was working for when it wrote this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_behalf_of: Option<PrincipalId>,
    /// Empty once deleted.
    pub body: String,
    pub mentions: Vec<PrincipalId>,
    pub client_id: ClientId,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at_ms: Option<i64>,
    /// How many replies a top-level message has.
    #[serde(default)]
    pub replies: u32,
}

/// Which messages of a conversation or thread, in sequence order.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Range {
    /// The newest.
    Latest,
    /// The ones just before this sequence number.
    Before(u64),
    /// The ones just after this sequence number.
    After(u64),
}

/// Who a delivered message comes from.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sender {
    pub author: PrincipalId,
    /// The author's kind: an open name, least trusted when unknown.
    pub kind: PrincipalKind,
    /// The person the message goes back to: the author, or the person an
    /// authoring agent was working for.
    pub requester: PrincipalId,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryState {
    /// Waiting to be sent to the agent's home.
    Pending,
    /// The home took it: the agent has it, or will after its current turn.
    Taken,
    /// The home would not take it, by its owner's settings.
    Refused,
    /// The host withdrew it: the sender or the agent lost their place.
    Cancelled,
    #[serde(other)]
    Unknown,
}

/// One message on its way to one agent.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    pub id: DeliveryId,
    /// Where the agent runs, and what that backend calls it.
    pub home: HomeId,
    pub agent: AgentRef,
    /// The agent as this organization knows it.
    pub principal: PrincipalId,
    pub conversation: ResourceId,
    pub seq: u64,
    /// The thread a reply belongs in: the message's root, or the message.
    pub thread: u64,
    pub sender: Sender,
    /// The text as it was when the delivery was made. An edit or a delete
    /// of the message changes neither this nor what the agent was given.
    pub body: String,
    pub state: DeliveryState,
    pub created_at_ms: i64,
}

/// Why a text is not acceptable.
pub(crate) fn check_text(text: &str, max_bytes: usize) -> Result<(), &'static str> {
    if text.trim().is_empty() {
        return Err("empty");
    }
    if text.len() > max_bytes {
        return Err("too_long");
    }
    if text
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
    {
        return Err("control_character");
    }
    Ok(())
}

/// Why a channel name is not acceptable. A name is one line.
pub(crate) fn check_name(name: &str) -> Result<(), &'static str> {
    check_text(name, MAX_NAME_BYTES)?;
    if name != name.trim() || name.contains(['\n', '\t']) {
        return Err("not_one_line");
    }
    Ok(())
}
