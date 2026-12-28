//! The home role: the backend where a person's agents run.
//!
//! A home decides what only it can know: what its owner allows each agent,
//! which agents manage which, and whose request an agent is working on right
//! now. It acts on an organization only by sending its host commands, and it
//! learns from the host only through what the host delivers. Every decision
//! here is a pure transition over [`HomeFacts`].

mod acting;
mod inbox;
mod turn;

pub use acting::{
    act, acting_for, chain, clear_origin, for_person, outgoing, spawned, start_child,
};
pub use inbox::{Produced, Receipt, receive, receive_produced};
pub use turn::{Moved, Observed, Settled, observe};

use serde::{Deserialize, Serialize};

use crate::conversation::Sender;
use crate::host::Deliver;
use crate::id::{AgentRef, DeliveryId, InputId, OrgId, PrincipalId, ResourceId, TurnId};

/// The most items that wait for one agent's turn to end.
pub const MAX_HELD: usize = 32;

/// An agent, as the backend it runs on knows it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HomeAgent {
    /// The one organization the agent belongs to: its project's.
    pub organization: OrgId,
    /// The agent that manages it, from the backend's one manager link.
    pub manager: Option<AgentRef>,
    /// Whether it acts without asking its owner for permission.
    pub skips_prompts: bool,
}

/// Who may reach an agent with a mention.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MentionPolicy {
    /// Anyone its conversations let mention it.
    Members,
    OwnerOnly,
    Off,
}

/// What an agent's owner has chosen for it. This backend is the authority:
/// a host shows a summary and enforces none of it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AgentSettings {
    /// `None` is the default: members, or the owner only for an agent that
    /// skips permission prompts.
    pub mentions: Option<MentionPolicy>,
    /// Whether the agent may start other agents while working on a
    /// teammate's request.
    pub starts_for_others: bool,
}

/// The team request an agent's turn belongs to.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamOrigin {
    pub organization: OrgId,
    /// The person the request goes back to, however many agents it passed
    /// through.
    pub requester: PrincipalId,
    /// The owner of every agent it passed through on its way here. Always
    /// stated, though it may be nobody.
    #[serde(deserialize_with = "crate::wire::stated")]
    pub through: Vec<PrincipalId>,
    /// Whether the request is this backend's owner's own from end to end.
    pub by_owner: bool,
    pub conversation: ResourceId,
    pub thread: u64,
    /// The delivery that brought it. The host reads whose request a turn is
    /// from its own record of this delivery.
    pub delivery: DeliveryId,
}

/// Whose authority a turn runs under.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum Origin {
    /// The owner's own, or the agent's own initiative under it.
    Direct,
    Team(TeamOrigin),
}

impl Origin {
    /// Whether two origins are one request: both the owner's own, or the
    /// same person's in the same thread by the same way.
    pub fn same_request(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Direct, Self::Direct) => true,
            (Self::Team(one), Self::Team(other)) => {
                one.organization == other.organization
                    && one.requester == other.requester
                    && one.through == other.through
                    && one.conversation == other.conversation
                    && one.thread == other.thread
            }
            _ => false,
        }
    }
}

/// Where an agent is between turns and requests. A home's store keeps it as
/// this JSON.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Turn {
    /// No turn runs. What the agent does now, and the next turn nothing
    /// attributes, count under the origin it last worked under. A started
    /// agent begins here, with the origin it was started under.
    Idle { last: Origin },
    /// Something is in the agent's inbox and its turn has not begun. The
    /// next turn is that item's, whatever else starts it. `gone` is set
    /// while the agent's process is gone and it cannot read what waits.
    Claimed { origin: Origin, gone: bool },
    /// The turn the session host calls `turn` runs.
    Running { origin: Origin, turn: TurnId },
}

impl Turn {
    /// The origin anything the agent does right now counts under.
    pub fn origin(&self) -> &Origin {
        match self {
            Self::Idle { last: origin }
            | Self::Claimed { origin, .. }
            | Self::Running { origin, .. } => origin,
        }
    }
}

/// What started a turn, as the backend observed it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnCause {
    /// The owner's own input or message.
    Owner,
    /// Nothing attributable: the prompt an agent was started with, its own
    /// continuation, or something it scheduled for itself.
    Unattributed,
}

/// Something that waits for an agent's turn to end. A home's store keeps it
/// as this JSON: what is held is the home's own copy, since the host keeps
/// none once it is told.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "held", rename_all = "snake_case")]
pub enum Held {
    /// A delivery from a host.
    Team(Deliver),
    /// Something another agent's turn produced for this one, such as a
    /// child's result, with the origin of the turn that produced it.
    Produced { input: InputId, origin: Origin },
}

impl Held {
    pub fn id(&self) -> InboxRef {
        match self {
            Self::Team(deliver) => InboxRef::Delivery(deliver.delivery.id.clone()),
            Self::Produced { input, .. } => InboxRef::Input(input.clone()),
        }
    }
}

/// One thing bound for an agent's inbox, by the id its carrier gave it.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum InboxRef {
    Delivery(DeliveryId),
    Input(InputId),
}

/// One message for an agent's inbox.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InboxItem {
    pub agent: AgentRef,
    pub delivery: DeliveryId,
    pub organization: OrgId,
    pub conversation: ResourceId,
    pub thread: u64,
    pub body: String,
    pub sender: Sender,
    /// Whether the request is the agent's own owner's from end to end.
    /// Anything else never authorizes outward, destructive or credential
    /// actions.
    pub by_owner: bool,
}

/// Something that waited and may now enter the agent's inbox.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Released {
    Team(Box<InboxItem>),
    Produced(InputId),
}

/// Why a home would not take something or carry something out.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeRefusal {
    UnknownAgent,
    /// The agent belongs to another organization.
    WrongOrganization,
    /// The delivery names this agent as a principal it is not.
    WrongAgent,
    /// This backend has not joined the organization.
    NotJoined,
    /// The agent, or an agent that manages it, has no principal there yet.
    NotRegistered,
    /// Its owner lets only the owner mention it.
    OwnerOnly,
    /// Its owner lets nobody mention it.
    MentionsOff,
    /// The request has passed through the agents of more owners than one
    /// request may.
    TooManyHops,
    /// A host sent an invalid correction or retraction.
    InvalidUpdate,
    /// Too much already waits for its turn to end.
    Busy,
    /// The manager links loop or run too deep.
    ManagerChain,
    /// Only for its owner does it start another agent.
    StartNeedsOwner,
    /// A turn runs, or something waits in the inbox for an agent that is
    /// there to read it.
    TurnInProgress,
    /// Only the backend says this, on its own: a person's client does not
    /// send it through.
    BackendOnly,
    /// What the agent wrote is longer than a message may be.
    TooLong,
    /// A reason a newer backend gives that this build does not know.
    #[serde(other)]
    Unknown,
}

/// One thing for the home's store to write.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HomeChange {
    SetTurn {
        agent: AgentRef,
        turn: Turn,
    },
    /// Keeps something until the agent's turn ends.
    Hold {
        agent: AgentRef,
        held: Held,
    },
    Release {
        agent: AgentRef,
        held: InboxRef,
    },
    /// Lets go of something that waited, unread, and remembers that it did:
    /// a host that sends it again is told so.
    Drop {
        agent: AgentRef,
        held: InboxRef,
    },
    /// Remembers something, so receiving it again does nothing.
    Seen(InboxRef),
    /// A personal message's delivery notices while its home types it into
    /// a terminal without an inbox. Only the local route changes these.
    DeliveryNotices {
        // Starting a write requires a live message. Clearing the attempt
        // after the Host answers is harmless if it has since gone.
        starting: bool,
        message: ResourceId,
        notices: Vec<crate::conversation::NotDelivered>,
    },
    /// A local deadline on the original card, kept together with its answer.
    SecretDeadline {
        message: ResourceId,
        deadline_ms: i64,
    },
    /// A person's offer, stored with the new post in this home only.
    SecretOffer {
        message: ResourceId,
        label: String,
        phone_name: Option<String>,
    },
    /// Keeps the name this backend knows one of its agents by now, so that
    /// the agent's conversation with its person still says whose it is
    /// once the agent is gone (#2651).
    Named {
        agent: AgentRef,
        name: String,
    },
}

/// What the home role asks about its own backend. Agent facts come from the
/// backend's existing owners and are never copied; settings, turns and what
/// is held are the home's own.
pub trait HomeFacts {
    fn agent(&self, agent: &AgentRef) -> Option<HomeAgent>;

    fn settings(&self, agent: &AgentRef) -> AgentSettings;

    /// The owner's own principal in an organization this backend joined.
    fn me(&self, organization: &OrgId) -> Option<PrincipalId>;

    /// Whether the organization's host is this same backend. What another
    /// backend says about who sent a message makes nobody this backend's
    /// owner: over a link to another backend, only the owner's own signed
    /// word will.
    fn hosted_here(&self, organization: &OrgId) -> bool;

    /// The principal an agent has in its organization, once registered.
    fn principal_of(&self, agent: &AgentRef) -> Option<PrincipalId>;

    /// The agent of this backend that is `principal` in `organization`,
    /// if one is.
    fn agent_of(&self, organization: &OrgId, principal: &PrincipalId) -> Option<AgentRef>;

    fn turn(&self, agent: &AgentRef) -> Turn;

    /// What waits for the agent's turn to end, oldest first, at most
    /// [`MAX_HELD`].
    fn held(&self, agent: &AgentRef) -> Vec<Held>;

    /// Whether it was received before, whatever became of it.
    fn seen(&self, item: &InboxRef) -> bool;

    /// Whether it waited and was let go unread ([`HomeChange::Drop`]).
    fn dropped(&self, item: &InboxRef) -> bool;

    /// Whether the host took back a delivery that waits here: its message
    /// was deleted or swept since it was sent. It is let go unread, as its
    /// text is no longer anyone's to read.
    fn withdrawn(&self, deliver: &Deliver) -> bool;
}
