//! The home role: the backend where a person's agents run.
//!
//! A home decides what only it can know: what its owner allows each agent,
//! which agents manage which, and whose request an agent is working on right
//! now. It acts on an organization only by sending its host commands, and it
//! learns from the host only through what the host delivers. Every decision
//! here is a pure transition over [`HomeFacts`].

mod turn;

pub use turn::{Ended, Receipt, act, receive, spawned, start_child, turn_ended, turn_started};

use serde::{Deserialize, Serialize};

use crate::conversation::Sender;
use crate::host::Deliver;
use crate::id::{AgentRef, DeliveryId, OrgId, PrincipalId, ResourceId};

/// The most deliveries that wait for one agent's turn to end.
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
    /// Whether that person is the agent's own owner.
    pub by_owner: bool,
    pub conversation: ResourceId,
    pub thread: u64,
    /// The delivery that brought it.
    pub delivery: DeliveryId,
}

impl TeamOrigin {
    /// Whether two origins are one request: the same person, in the same
    /// thread.
    pub fn same_request(&self, other: &Self) -> bool {
        self.organization == other.organization
            && self.requester == other.requester
            && self.conversation == other.conversation
            && self.thread == other.thread
    }
}

/// Whose authority a turn runs under.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum Origin {
    /// The owner's own, or the agent's own initiative under it.
    Direct,
    Team(TeamOrigin),
}

/// Where an agent is between turns and requests.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Turn {
    /// No turn runs. What the agent does now, and the next turn nothing
    /// attributes, count under the origin it last worked under. A started
    /// agent begins here, with the origin it was started under.
    Idle {
        last: Origin,
    },
    /// A team delivery is in the agent's inbox and its turn has not begun.
    /// The next turn is that delivery's, whatever else starts it.
    Claimed(TeamOrigin),
    Running(Origin),
}

impl Turn {
    /// The origin anything the agent does right now counts under.
    pub fn origin(&self) -> Origin {
        match self {
            Self::Idle { last } => last.clone(),
            Self::Claimed(origin) => Origin::Team(origin.clone()),
            Self::Running(origin) => origin.clone(),
        }
    }
}

/// What started a turn, as the backend observed it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TurnCause {
    /// The owner's own input or message.
    Owner,
    /// Something another agent's turn produced, such as a child's result or
    /// a message from it, with the origin of the turn that produced it.
    Agent(Option<TeamOrigin>),
    /// Nothing attributable: the prompt an agent was started with, its own
    /// continuation, or something it scheduled for itself.
    Unattributed,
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
    /// Whether the request comes from the agent's own owner. Anything else
    /// never authorizes outward, destructive or credential actions.
    pub by_owner: bool,
}

/// Why a home would not take a delivery or carry out an agent's command.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeRefusal {
    UnknownAgent,
    /// The agent belongs to another organization.
    WrongOrganization,
    /// This backend has not joined the organization.
    NotJoined,
    /// The agent, or an agent that manages it, has no principal there yet.
    NotRegistered,
    /// Its owner lets only the owner mention it.
    OwnerOnly,
    /// Its owner lets nobody mention it.
    MentionsOff,
    /// Too many deliveries already wait for its turn to end.
    Busy,
    /// The manager links loop or run too deep.
    ManagerChain,
    /// Only for its owner does it start another agent.
    StartNeedsOwner,
}

/// One thing for the home's store to write.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HomeChange {
    SetTurn {
        agent: AgentRef,
        turn: Turn,
    },
    /// Keeps a delivery until the agent's turn ends.
    Hold {
        agent: AgentRef,
        deliver: Deliver,
    },
    Release {
        agent: AgentRef,
        delivery: DeliveryId,
    },
    /// Remembers a delivery, so receiving it again does nothing.
    Seen {
        delivery: DeliveryId,
    },
}

/// What the home role asks about its own backend. Agent facts come from the
/// backend's existing owners and are never copied; settings, turns and held
/// deliveries are the home's own.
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

    fn turn(&self, agent: &AgentRef) -> Turn;

    /// The deliveries waiting for the agent's turn to end, oldest first, at
    /// most [`MAX_HELD`].
    fn held(&self, agent: &AgentRef) -> Vec<Deliver>;

    fn seen(&self, delivery: &DeliveryId) -> bool;
}
