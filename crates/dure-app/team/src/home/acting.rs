//! What an agent does under the origin its turn has, and what its owner
//! sees and may change about that.

use super::inbox::known_in;
use super::turn::release;
use super::{HomeAgent, HomeChange, HomeFacts, HomeRefusal, Moved, Origin, TeamOrigin, Turn};
use crate::conversation::MAX_BODY_BYTES;
use crate::host::{Acting, Command};
use crate::id::{AgentRef, OrgId, PrincipalId};
use crate::policy::MAX_MANAGERS;
use crate::redact::redact;

/// How an agent's command or query goes to its host: as which principal,
/// and for the turn started by which delivery. The agent supplies neither,
/// and the host reads whose request that delivery was from its own record.
pub fn act(
    facts: &dyn HomeFacts,
    agent: &AgentRef,
    organization: &OrgId,
) -> Result<Acting, HomeRefusal> {
    known_in(facts, agent, organization)?;
    let principal = facts
        .principal_of(agent)
        .ok_or(HomeRefusal::NotRegistered)?;
    let for_delivery = match facts.turn(agent).origin() {
        Origin::Direct => None,
        Origin::Team(origin) => Some(origin.delivery.clone()),
    };
    Ok(Acting {
        agent: principal,
        for_delivery,
    })
}

/// An agent's command as it leaves its backend: what looks like a secret is
/// taken out of what the agent wrote before it goes anywhere, its question's
/// lines too. The host does the same again when it arrives.
///
/// A text longer than a message may be is not sent, and nothing reads
/// through it: the host would refuse it for its length whatever it held.
pub fn outgoing(command: &Command) -> Result<Command, HomeRefusal> {
    let mut command = command.clone();
    if let Command::Post { body, .. } | Command::Edit { body, .. } = &mut command {
        if body.len() > MAX_BODY_BYTES {
            return Err(HomeRefusal::TooLong);
        }
        *body = redact(body).text;
    }
    if let Command::Post { ask: Some(ask), .. } = &mut command {
        **ask = ask.redacted();
    }
    Ok(command)
}

/// A person's command as it leaves their backend: the commands to send in
/// its place, in order.
///
/// What a backend knows of its own agents is its to say, whatever the
/// person's client put in the command:
/// - the agents that manage an agent it registers come from the backend's
///   own manager links, and what the command named is not read;
/// - before one of its agents is seated, the host is told who manages that
///   agent now, so the seat is asked of the chain as it is.
///
/// What only a backend says on its own, a chain by itself or what became
/// of a delivery, is not something a person's client sends through it.
pub fn for_person(
    facts: &dyn HomeFacts,
    organization: &OrgId,
    command: &Command,
) -> Result<Vec<Command>, HomeRefusal> {
    match command {
        Command::SetManagers { .. } | Command::Settle { .. } => Err(HomeRefusal::BackendOnly),
        Command::RegisterAgent { agent, .. } => Ok(vec![Command::RegisterAgent {
            agent: agent.clone(),
            managers: chain(facts, agent, organization)?,
        }]),
        // Seating an agent, and opening a direct conversation with one,
        // both seat it beside whoever manages it. So the host is told who
        // that is now, first.
        Command::SeatAgent { agent: seated, .. } | Command::OpenDm { with: seated, .. } => {
            let mut commands = Vec::new();
            // Someone else's agent, or a person, is asked of the host as
            // it is: this backend knows nothing of who manages it.
            if let Some(agent) = facts.agent_of(organization, seated) {
                commands.push(Command::SetManagers {
                    agent: seated.clone(),
                    managers: chain(facts, &agent, organization)?,
                });
            }
            commands.push(command.clone());
            Ok(commands)
        }
        other => Ok(vec![other.clone()]),
    }
}

/// The agents above `agent`, nearest first, as principals of its
/// organization: what its backend tells the host when the agent is
/// registered and whenever a manager link changes. A link to an agent of
/// another organization is no link: the chain ends there. A loop, or a
/// chain deeper than a tree may be, refuses.
pub fn chain(
    facts: &dyn HomeFacts,
    agent: &AgentRef,
    organization: &OrgId,
) -> Result<Vec<PrincipalId>, HomeRefusal> {
    let known = known_in(facts, agent, organization)?;
    let mut above: Vec<AgentRef> = Vec::new();
    let mut principals = Vec::new();
    let mut next = known.manager.clone();
    while let Some(manager) = next {
        let Some(HomeAgent {
            organization,
            manager: further,
            ..
        }) = facts.agent(&manager)
        else {
            break;
        };
        if organization != known.organization {
            break;
        }
        if &manager == agent || above.contains(&manager) || above.len() >= MAX_MANAGERS {
            return Err(HomeRefusal::ManagerChain);
        }
        principals.push(
            facts
                .principal_of(&manager)
                .ok_or(HomeRefusal::NotRegistered)?,
        );
        above.push(manager);
        next = further;
    }
    Ok(principals)
}

/// Whether an agent may start another agent now, and the origin the started
/// agent begins under. An agent starts others only under its own owner: for
/// a teammate's request it needs its owner's standing permission.
pub fn start_child(facts: &dyn HomeFacts, agent: &AgentRef) -> Result<Origin, HomeRefusal> {
    if facts.agent(agent).is_none() {
        return Err(HomeRefusal::UnknownAgent);
    }
    match facts.turn(agent).origin() {
        Origin::Team(origin) if !origin.by_owner && !facts.settings(agent).starts_for_others => {
            Err(HomeRefusal::StartNeedsOwner)
        }
        origin => Ok(origin.clone()),
    }
}

/// An agent was started under `origin`: that is what it last worked under,
/// so it keeps it on every turn until its owner speaks to it.
pub fn spawned(child: &AgentRef, origin: Origin) -> Vec<HomeChange> {
    vec![HomeChange::SetTurn {
        agent: child.clone(),
        turn: Turn::Idle { last: origin },
    }]
}

/// The teammate's request an agent is acting for, if it is: what its owner
/// is shown beside the agent for as long as it lasts.
pub fn acting_for(facts: &dyn HomeFacts, agent: &AgentRef) -> Option<TeamOrigin> {
    match facts.turn(agent).origin() {
        Origin::Team(origin) if !origin.by_owner => Some(origin.clone()),
        _ => None,
    }
}

/// The owner returns an agent to their own authority without speaking to
/// it. A turn that runs keeps the origin it started with, and something
/// unread in the inbox keeps its claim on the next turn while the agent is
/// there to read it. Once the agent is gone its owner may clear that claim
/// too: whatever it reads when it comes back, it then reads as its owner's.
/// What came meanwhile and waited behind that claim is next.
pub fn clear_origin(facts: &dyn HomeFacts, agent: &AgentRef) -> Result<Moved, HomeRefusal> {
    if facts.agent(agent).is_none() {
        return Err(HomeRefusal::UnknownAgent);
    }
    let mut moved = Moved::default();
    let direct = Origin::Direct;
    let turn = match facts.turn(agent) {
        Turn::Idle {
            last: Origin::Direct,
        } => return Ok(moved),
        Turn::Idle { .. } => Turn::Idle { last: direct },
        Turn::Claimed { gone: true, .. } => release(facts, agent, direct, true, &mut moved),
        Turn::Claimed { gone: false, .. } | Turn::Running { .. } => {
            return Err(HomeRefusal::TurnInProgress);
        }
    };
    moved.changes.push(HomeChange::SetTurn {
        agent: agent.clone(),
        turn,
    });
    Ok(moved)
}
