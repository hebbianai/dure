//! Whose request an agent is working on, and what follows from it.
//!
//! One turn has one origin. A delivery that starts a turn gives the turn its
//! origin; everything the agent does in that turn, and every agent it starts,
//! carries the person that origin goes back to. A delivery from anywhere else
//! waits until the turn ends, so one turn never mixes two people's requests
//! or a teammate's request with the owner's authority.

use super::{
    AgentSettings, HomeAgent, HomeChange, HomeFacts, HomeRefusal, InboxItem, MAX_HELD,
    MentionPolicy, Origin, TeamOrigin, Turn, TurnCause,
};
use crate::host::{Acting, Deliver};
use crate::id::{AgentRef, OrgId, PrincipalId};
use crate::policy::MAX_MANAGERS;

/// What a home did with a delivery. Taken and held are both "taken" to the
/// host: the agent has the message, or will when its turn ends.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Receipt {
    Taken {
        inbox: Box<InboxItem>,
        changes: Vec<HomeChange>,
    },
    Held {
        changes: Vec<HomeChange>,
    },
    /// Received before: nothing to do, and still taken.
    Duplicate,
    Refused(HomeRefusal),
}

/// What ending a turn released.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Ended {
    pub changes: Vec<HomeChange>,
    /// The deliveries that waited and now go to the agent's inbox: one
    /// request's worth.
    pub inbox: Vec<InboxItem>,
}

/// Decides what to do with a delivery from a host.
pub fn receive(facts: &dyn HomeFacts, deliver: &Deliver) -> Receipt {
    let delivery = &deliver.delivery;
    if facts.seen(&delivery.id) {
        return Receipt::Duplicate;
    }
    let origin = match screen(facts, deliver) {
        Ok(origin) => origin,
        Err(refusal) => return Receipt::Refused(refusal),
    };
    let agent = delivery.agent.clone();
    let seen = HomeChange::Seen {
        delivery: delivery.id.clone(),
    };
    let joins_turn = match facts.turn(&agent) {
        Turn::Idle { .. } => true,
        Turn::Claimed(current) | Turn::Running(Origin::Team(current)) => {
            current.same_request(&origin)
        }
        Turn::Running(Origin::Direct) => false,
    };
    if joins_turn {
        let mut changes = vec![seen];
        if matches!(facts.turn(&agent), Turn::Idle { .. }) {
            changes.push(HomeChange::SetTurn {
                agent,
                turn: Turn::Claimed(origin.clone()),
            });
        }
        return Receipt::Taken {
            inbox: Box::new(inbox_item(deliver, &origin)),
            changes,
        };
    }
    if facts.held(&agent).len() >= MAX_HELD {
        return Receipt::Refused(HomeRefusal::Busy);
    }
    Receipt::Held {
        changes: vec![
            seen,
            HomeChange::Hold {
                agent,
                deliver: deliver.clone(),
            },
        ],
    }
}

/// A turn began. A delivery already in the agent's inbox makes the turn its
/// own, whatever else started it: the agent will read it in this turn. A
/// turn nothing attributes keeps the origin the agent last worked under, so
/// an agent that wakes itself after a teammate's request, or was started for
/// one, stays that teammate's until its owner speaks to it.
pub fn turn_started(facts: &dyn HomeFacts, agent: &AgentRef, cause: &TurnCause) -> Vec<HomeChange> {
    let origin = match facts.turn(agent) {
        Turn::Running(_) => return Vec::new(),
        Turn::Claimed(origin) => Origin::Team(origin),
        Turn::Idle { last } => match cause {
            TurnCause::Owner => Origin::Direct,
            TurnCause::Agent(origin) => origin.clone().map_or(Origin::Direct, Origin::Team),
            TurnCause::Unattributed => last,
        },
    };
    vec![HomeChange::SetTurn {
        agent: agent.clone(),
        turn: Turn::Running(origin),
    }]
}

/// A turn ended. The oldest delivery that waited, and any that belong to the
/// same request, go to the agent's inbox; the rest keep waiting.
pub fn turn_ended(facts: &dyn HomeFacts, agent: &AgentRef) -> Ended {
    let last = match facts.turn(agent) {
        Turn::Running(origin) => origin,
        // No turn was running: nothing ends, and nothing is released.
        Turn::Idle { .. } | Turn::Claimed(_) => {
            return Ended {
                changes: Vec::new(),
                inbox: Vec::new(),
            };
        }
    };
    let mut changes = Vec::new();
    let mut inbox = Vec::new();
    let mut next: Option<TeamOrigin> = None;
    for deliver in facts.held(agent) {
        // What the owner allows may have changed while the delivery waited.
        let Ok(origin) = screen(facts, &deliver) else {
            changes.push(release(agent, &deliver));
            continue;
        };
        if next
            .as_ref()
            .is_some_and(|next| !next.same_request(&origin))
        {
            continue;
        }
        changes.push(release(agent, &deliver));
        inbox.push(inbox_item(&deliver, &origin));
        next.get_or_insert(origin);
    }
    let turn = next.map_or(Turn::Idle { last }, Turn::Claimed);
    changes.push(HomeChange::SetTurn {
        agent: agent.clone(),
        turn,
    });
    Ended { changes, inbox }
}

/// How an agent's command goes to its host: as which principal, for whom,
/// under which managers. The agent supplies none of this.
pub fn act(
    facts: &dyn HomeFacts,
    agent: &AgentRef,
    organization: &OrgId,
) -> Result<Acting, HomeRefusal> {
    let known = known_in(facts, agent, organization)?;
    let principal = facts
        .principal_of(agent)
        .ok_or(HomeRefusal::NotRegistered)?;
    let on_behalf_of = match facts.turn(agent).origin() {
        Origin::Direct => None,
        Origin::Team(origin) => Some(origin.requester),
    };
    Ok(Acting {
        agent: principal,
        on_behalf_of,
        managers: managers(facts, agent, &known)?,
    })
}

/// Whether an agent may start another agent now, and the origin the started
/// agent inherits. An agent starts others only under its own owner: for a
/// teammate's request it must have its owner's standing permission.
pub fn start_child(
    facts: &dyn HomeFacts,
    agent: &AgentRef,
) -> Result<Option<TeamOrigin>, HomeRefusal> {
    if facts.agent(agent).is_none() {
        return Err(HomeRefusal::UnknownAgent);
    }
    match facts.turn(agent).origin() {
        Origin::Direct => Ok(None),
        Origin::Team(origin) if origin.by_owner || facts.settings(agent).starts_for_others => {
            Ok(Some(origin))
        }
        Origin::Team(_) => Err(HomeRefusal::StartNeedsOwner),
    }
}

/// An agent was started under `origin`: that is what it last worked under,
/// so it keeps it on every turn until its owner speaks to it.
pub fn spawned(child: &AgentRef, origin: Option<TeamOrigin>) -> Vec<HomeChange> {
    let last = origin.map_or(Origin::Direct, Origin::Team);
    vec![HomeChange::SetTurn {
        agent: child.clone(),
        turn: Turn::Idle { last },
    }]
}

/// The agent, if it exists and belongs to `organization`.
fn known_in(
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

/// Whether the owner's settings let this delivery reach its agent, and the
/// origin it carries if so.
fn screen(facts: &dyn HomeFacts, deliver: &Deliver) -> Result<TeamOrigin, HomeRefusal> {
    let delivery = &deliver.delivery;
    let agent = known_in(facts, &delivery.agent, &deliver.organization)?;
    let me = facts
        .me(&deliver.organization)
        .ok_or(HomeRefusal::NotJoined)?;
    let by_owner = facts.hosted_here(&deliver.organization) && delivery.sender.requester == me;
    match mention_policy(&agent, facts.settings(&delivery.agent)) {
        MentionPolicy::Members => {}
        MentionPolicy::OwnerOnly if by_owner => {}
        MentionPolicy::OwnerOnly => return Err(HomeRefusal::OwnerOnly),
        MentionPolicy::Off => return Err(HomeRefusal::MentionsOff),
    }
    Ok(TeamOrigin {
        organization: deliver.organization.clone(),
        requester: delivery.sender.requester.clone(),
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

/// The agents above `agent`, nearest first, as principals of its
/// organization. A link to an agent of another organization is no link: the
/// chain ends there. A loop, or a chain deeper than a tree may be, refuses.
fn managers(
    facts: &dyn HomeFacts,
    agent: &AgentRef,
    known: &HomeAgent,
) -> Result<Vec<PrincipalId>, HomeRefusal> {
    let mut chain: Vec<AgentRef> = Vec::new();
    let mut principals = Vec::new();
    let mut next = known.manager.clone();
    while let Some(manager) = next {
        let Some(above) = facts.agent(&manager) else {
            break;
        };
        if above.organization != known.organization {
            break;
        }
        if &manager == agent || chain.contains(&manager) || chain.len() >= MAX_MANAGERS {
            return Err(HomeRefusal::ManagerChain);
        }
        principals.push(
            facts
                .principal_of(&manager)
                .ok_or(HomeRefusal::NotRegistered)?,
        );
        chain.push(manager);
        next = above.manager;
    }
    Ok(principals)
}

fn release(agent: &AgentRef, deliver: &Deliver) -> HomeChange {
    HomeChange::Release {
        agent: agent.clone(),
        delivery: deliver.delivery.id.clone(),
    }
}

fn inbox_item(deliver: &Deliver, origin: &TeamOrigin) -> InboxItem {
    let delivery = &deliver.delivery;
    InboxItem {
        agent: delivery.agent.clone(),
        delivery: delivery.id.clone(),
        organization: deliver.organization.clone(),
        conversation: delivery.conversation.clone(),
        thread: delivery.thread,
        body: delivery.body.clone(),
        sender: delivery.sender.clone(),
        by_owner: origin.by_owner,
    }
}
