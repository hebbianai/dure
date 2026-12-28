//! What may enter an agent's inbox now, and what must wait.
//!
//! One turn has one origin. Whatever starts a turn gives the turn its
//! origin, and anything from elsewhere waits until the turn ends: a
//! delivery from a host, and equally what another agent's turn produced. So
//! one turn never mixes two teammates' requests, or gives a teammate's
//! request the owner's authority.
//!
//! What the owner sends their own agent waits for no turn (#2973): a turn
//! may not end for as long as work runs beside it. A turn it joins keeps
//! its origin, so a teammate's turn gains no authority by it.

use super::{
    AgentSettings, Held, HomeAgent, HomeChange, HomeFacts, HomeRefusal, InboxItem, MAX_HELD,
    MentionPolicy, Origin, TeamOrigin, Turn,
};
use crate::host::{Deliver, Settlement};
use crate::id::{AgentRef, InputId, OrgId};

/// What a home did with a delivery. One that is held is settled twice with
/// its host: as held now, and as taken or dropped when the agent's turn
/// ends.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Receipt {
    Taken {
        inbox: Box<InboxItem>,
        changes: Vec<HomeChange>,
    },
    Held {
        changes: Vec<HomeChange>,
    },
    /// Received before: nothing to do. `settlement` is what became of it,
    /// whatever the host that sends it again last heard: it still waits for
    /// its agent's turn to end, it was let go unread, or the agent has it.
    Duplicate {
        settlement: Settlement,
    },
    Refused(HomeRefusal),
}

/// What a home did with something another agent's turn produced.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Produced {
    /// It may enter the agent's inbox now.
    Taken {
        changes: Vec<HomeChange>,
    },
    /// It waits until the agent's turn ends.
    Held {
        changes: Vec<HomeChange>,
    },
    Duplicate,
    Refused(HomeRefusal),
}

/// Decides what to do with a delivery from a host.
pub fn receive(facts: &dyn HomeFacts, deliver: &Deliver) -> Receipt {
    let held = Held::Team(deliver.clone());
    let id = held.id();
    if facts.seen(&id) {
        let waits = facts.held(&deliver.delivery.agent);
        let settlement = if waits.iter().any(|waits| waits.id() == id) {
            Settlement::Held
        } else if facts.dropped(&id) {
            Settlement::Dropped
        } else {
            Settlement::Taken
        };
        return Receipt::Duplicate { settlement };
    }
    let origin = match screen(facts, deliver) {
        Ok(origin) => origin,
        Err(refusal) => return Receipt::Refused(refusal),
    };
    let inbox = Box::new(inbox_item(deliver, &origin));
    match enter(facts, &deliver.delivery.agent, Origin::Team(origin), held) {
        Entry::Join(changes) => Receipt::Taken { inbox, changes },
        Entry::Wait(changes) => Receipt::Held { changes },
        Entry::Full => Receipt::Refused(HomeRefusal::Busy),
    }
}

/// Decides what to do with something another agent's turn produced for
/// `agent`: a child's result, a message. `origin` is the origin of the turn
/// that produced it, so what a teammate's request produces is still that
/// teammate's when it wakes the next agent.
pub fn receive_produced(
    facts: &dyn HomeFacts,
    agent: &AgentRef,
    input: &InputId,
    origin: &Origin,
) -> Produced {
    let held = Held::Produced {
        input: input.clone(),
        origin: origin.clone(),
    };
    if facts.seen(&held.id()) {
        return Produced::Duplicate;
    }
    if facts.agent(agent).is_none() {
        return Produced::Refused(HomeRefusal::UnknownAgent);
    }
    match enter(facts, agent, origin.clone(), held) {
        Entry::Join(changes) => Produced::Taken { changes },
        Entry::Wait(changes) => Produced::Held { changes },
        Entry::Full => Produced::Refused(HomeRefusal::Busy),
    }
}

enum Entry {
    Join(Vec<HomeChange>),
    Wait(Vec<HomeChange>),
    Full,
}

/// Whether `held`, of `origin`, waits for no turn: a delivery that is the
/// owner's own request from end to end. What another agent's turn produced
/// is not: no one sent it to this agent's conversations.
pub(super) fn waits_for_no_turn(held: &Held, origin: &Origin) -> bool {
    matches!((held, origin), (Held::Team(_), Origin::Team(origin)) if origin.by_owner)
}

/// Whether something of `origin` joins what the agent is doing, or waits.
fn enter(facts: &dyn HomeFacts, agent: &AgentRef, origin: Origin, held: Held) -> Entry {
    let seen = HomeChange::Seen(held.id());
    match facts.turn(agent) {
        // Nothing runs and nothing waits: the next turn is this item's.
        Turn::Idle { .. } => {
            let turn = Turn::Claimed {
                origin,
                gone: false,
            };
            let claim = HomeChange::SetTurn {
                agent: agent.clone(),
                turn,
            };
            Entry::Join(vec![seen, claim])
        }
        Turn::Claimed {
            origin: current, ..
        }
        | Turn::Running {
            origin: current, ..
        } if current.same_request(&origin) || waits_for_no_turn(&held, &origin) => {
            Entry::Join(vec![seen])
        }
        _ if facts.held(agent).len() >= MAX_HELD => Entry::Full,
        _ => Entry::Wait(vec![
            seen,
            HomeChange::Hold {
                agent: agent.clone(),
                held,
            },
        ]),
    }
}

/// The agent, if it exists and belongs to `organization`.
pub(super) fn known_in(
    facts: &dyn HomeFacts,
    agent: &AgentRef,
    organization: &OrgId,
) -> Result<HomeAgent, HomeRefusal> {
    let known = facts.agent(agent).ok_or(HomeRefusal::UnknownAgent)?;
    if &known.organization != organization {
        return Err(HomeRefusal::WrongOrganization);
    }
    Ok(known)
}

/// Whether this delivery is for the agent it names and its owner's settings
/// let it through, and the origin it carries if so.
pub(super) fn screen(facts: &dyn HomeFacts, deliver: &Deliver) -> Result<TeamOrigin, HomeRefusal> {
    let delivery = &deliver.delivery;
    if !delivery.valid_update() {
        return Err(HomeRefusal::InvalidUpdate);
    }
    let agent = known_in(facts, &delivery.agent, &deliver.organization)?;
    // The name a backend gives an agent is not proof of which agent a host
    // means: the principal is.
    if facts.principal_of(&delivery.agent).as_ref() != Some(&delivery.principal) {
        return Err(HomeRefusal::WrongAgent);
    }
    let me = facts
        .me(&deliver.organization)
        .ok_or(HomeRefusal::NotJoined)?;
    // A host on another backend is believed about nothing, the length of
    // the list it sends included.
    if !delivery.sender.in_bounds() {
        return Err(HomeRefusal::TooManyHops);
    }
    // The owner's own request: they asked, it passed through nobody's
    // agents but theirs, and the host saying so is this same backend.
    let by_owner = facts.hosted_here(&deliver.organization) && delivery.sender.wholly(&me);
    match mention_policy(&agent, facts.settings(&delivery.agent)) {
        MentionPolicy::Members => {}
        MentionPolicy::OwnerOnly if by_owner => {}
        MentionPolicy::OwnerOnly => return Err(HomeRefusal::OwnerOnly),
        MentionPolicy::Off => return Err(HomeRefusal::MentionsOff),
    }
    Ok(TeamOrigin {
        organization: deliver.organization.clone(),
        requester: delivery.sender.requester.clone(),
        through: delivery.sender.through.clone(),
        by_owner,
        conversation: delivery.conversation.clone(),
        thread: delivery.thread,
        delivery: delivery.id.clone(),
    })
}

/// The owner's choice, or the default: an agent that acts without asking
/// its owner is reached by its owner only.
fn mention_policy(agent: &HomeAgent, settings: AgentSettings) -> MentionPolicy {
    settings.mentions.unwrap_or(if agent.skips_prompts {
        MentionPolicy::OwnerOnly
    } else {
        MentionPolicy::Members
    })
}

pub(super) fn inbox_item(deliver: &Deliver, origin: &TeamOrigin) -> InboxItem {
    let delivery = &deliver.delivery;
    InboxItem {
        agent: delivery.agent.clone(),
        delivery: delivery.id.clone(),
        organization: deliver.organization.clone(),
        conversation: delivery.conversation.clone(),
        thread: delivery.thread,
        body: delivery.words(&delivery.body),
        sender: delivery.sender.clone(),
        by_owner: origin.by_owner,
    }
}
