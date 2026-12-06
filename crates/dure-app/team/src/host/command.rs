//! What can be asked of a host, what it answers, and what it writes.

use serde::{Deserialize, Serialize};

use crate::conversation::{Conversation, Delivery, DeliveryState, Message, Visibility};
use crate::id::{
    AgentRef, ClientId, DeliveryId, DeviceId, HomeId, PrincipalId, RelationId, ResourceId,
};
use crate::policy::{Actor, Context, DenyReason, RelationRow, RowError};
use crate::principal::PrincipalFacts;

/// Who sends a command, as the transport proved it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Caller {
    /// The principal the transport authenticated: a person, or an invite.
    pub principal: PrincipalId,
    pub device: Option<DeviceId>,
    /// Set by an agent's own backend when the command is the agent's. The
    /// caller must be the person who owns that agent.
    pub acting: Option<Acting>,
    pub context: Context,
}

impl Caller {
    /// The caller as itself: the person on their device, speaking for no
    /// agent.
    pub(super) fn person(&self) -> Actor {
        Actor {
            device: self.device.clone(),
            ..Actor::of(self.principal.clone())
        }
    }
}

/// An agent acting through its backend.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Acting {
    pub agent: PrincipalId,
    /// The person the agent's current turn is for, as its backend recorded
    /// it when the turn began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_behalf_of: Option<PrincipalId>,
    /// The agents that manage it, nearest first.
    #[serde(default)]
    pub managers: Vec<PrincipalId>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "do", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum Command {
    CreateChannel {
        id: ResourceId,
        name: String,
        visibility: Visibility,
    },
    /// Opens the direct conversation with `with`, or names the one that
    /// exists. `via` is a conversation both can read: nobody is reached who
    /// shares none.
    OpenDm {
        id: ResourceId,
        with: PrincipalId,
        via: ResourceId,
    },
    Join {
        conversation: ResourceId,
    },
    Leave {
        conversation: ResourceId,
    },
    /// Makes one of the caller's agents known here, or names the principal
    /// it already has.
    RegisterAgent {
        home: HomeId,
        agent: AgentRef,
    },
    /// Seats an agent in a conversation. Every agent that manages it must be
    /// seated there too: already, or by this command when `with_managers`.
    SeatAgent {
        conversation: ResourceId,
        agent: PrincipalId,
        #[serde(default)]
        managers: Vec<PrincipalId>,
        #[serde(default)]
        with_managers: bool,
    },
    UnseatAgent {
        conversation: ResourceId,
        agent: PrincipalId,
    },
    /// Posts a message, as a reply when `thread` names a message.
    Post {
        conversation: ResourceId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<u64>,
        body: String,
        #[serde(default)]
        mentions: Vec<PrincipalId>,
        client_id: ClientId,
    },
    Edit {
        conversation: ResourceId,
        seq: u64,
        body: String,
    },
    Delete {
        conversation: ResourceId,
        seq: u64,
    },
    /// Removes someone else's message, as a moderator.
    Moderate {
        conversation: ResourceId,
        seq: u64,
    },
    /// An agent's backend says what became of a delivery.
    Settle {
        delivery: DeliveryId,
        settlement: Settlement,
    },
    /// A command this build does not know. It is refused, never guessed at.
    #[serde(other)]
    Unsupported,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Settlement {
    Taken,
    Refused,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "reply",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Reply {
    Done,
    Conversation { id: ResourceId },
    Agent { principal: PrincipalId },
    Posted { seq: u64 },
}

/// Why a command was not carried out. Nothing was changed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Refusal {
    Denied(DenyReason),
    /// A relation row the command would write is not one that may exist.
    Row(RowError),
    UnknownConversation,
    UnknownMessage,
    UnknownPrincipal,
    UnknownDelivery,
    IdTaken,
    NameTaken,
    /// The client id was already used for another message.
    ClientIdReused,
    InvalidName(&'static str),
    InvalidBody(&'static str),
    TooManyMentions,
    /// A mentioned principal cannot read the conversation.
    MentionOutside,
    /// Only people and agents are mentioned or written to.
    NotAddressable,
    /// The two share no conversation the command named.
    NotShared,
    /// A direct conversation is neither joined nor left.
    NotAChannel,
    /// An agent that manages the one being seated is not seated.
    ManagerNotSeated,
    TooManyManagers,
    NotAnAgent,
    /// A command or query this build does not know.
    Unsupported,
}

impl From<DenyReason> for Refusal {
    fn from(reason: DenyReason) -> Self {
        Self::Denied(reason)
    }
}

/// One thing for the store to write. A transition's changes are applied
/// together.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Change {
    PutConversation(Conversation),
    /// A new agent principal, with where it runs.
    AddAgent {
        id: PrincipalId,
        facts: PrincipalFacts,
        home: HomeId,
        agent: AgentRef,
    },
    AddRelation(RelationRow),
    RevokeRelation(RelationId),
    /// Appends the message, makes its sequence number the conversation's
    /// newest, and counts it on the message it replies to.
    AppendMessage(Message),
    EditMessage {
        conversation: ResourceId,
        seq: u64,
        body: String,
        edited_at_ms: i64,
    },
    /// Empties the body and marks the message deleted. Its place stays.
    DeleteMessage {
        conversation: ResourceId,
        seq: u64,
        deleted_at_ms: i64,
    },
    AddDelivery(Delivery),
    SettleDelivery {
        id: DeliveryId,
        state: DeliveryState,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Outcome {
    pub changes: Vec<Change>,
    pub reply: Reply,
}

/// Where new ids come from. The store's adapter makes them; a transition
/// never invents one, so the same inputs always give the same outcome.
pub trait IdSource {
    fn relation(&mut self) -> RelationId;
    fn principal(&mut self) -> PrincipalId;
    fn message(&mut self) -> ResourceId;
    fn delivery(&mut self) -> DeliveryId;
}
