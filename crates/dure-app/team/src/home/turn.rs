//! An agent's turns, kept in step with what its session host reports.
//!
//! The record follows the host's current truth rather than a stream of
//! events, so a report that never arrived cannot leave it stuck: a turn
//! that ended unseen is ended when the next one is seen, and an agent that
//! is gone lets go of everything that waited for it.

use super::inbox::{inbox_item, screen};
use super::{Held, HomeChange, HomeFacts, InboxRef, Origin, Released, Turn, TurnCause};
use crate::host::Settlement;
use crate::id::{AgentRef, DeliveryId, OrgId, TurnId};

/// What the session host says an agent is doing right now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Observed {
    /// The turn the host calls `turn` is running.
    Running { turn: TurnId, cause: TurnCause },
    /// The agent is there, and no turn is running.
    Waiting,
    /// The agent's process is gone.
    Exited,
    /// The agent was removed: nothing given to it will be read again.
    Removed,
}

/// What bringing the record in step did.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Moved {
    pub changes: Vec<HomeChange>,
    /// What waited and now goes to the agent's inbox: one request's worth.
    pub inbox: Vec<Released>,
    /// What waited and will not be delivered: its owner has since closed
    /// the agent to it, or the agent is gone.
    pub dropped: Vec<InboxRef>,
    /// What became of each delivery that waited, for the backend to tell
    /// the host it came from: taken, or dropped.
    pub settled: Vec<Settled>,
}

/// What became of one delivery a home held.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Settled {
    pub organization: OrgId,
    pub delivery: DeliveryId,
    pub settlement: Settlement,
}

/// Brings an agent's turn record in step with what its host reports.
pub fn observe(facts: &dyn HomeFacts, agent: &AgentRef, observed: &Observed) -> Moved {
    let mut moved = Moved::default();
    let recorded = facts.turn(agent);
    let turn = match observed {
        Observed::Running { turn, cause } => {
            if matches!(&recorded, Turn::Running { turn: running, .. } if running == turn) {
                return moved;
            }
            // A different turn was running: it ended and nobody said so.
            let origin = match end(facts, agent, recorded.clone(), &mut moved) {
                // Something is in the inbox: the turn is its, whatever
                // started it, since the agent will read it in this turn.
                Turn::Claimed { origin, .. } | Turn::Running { origin, .. } => origin,
                Turn::Idle { last } => match cause {
                    TurnCause::Owner => Origin::Direct,
                    // A turn nothing attributes keeps the origin the agent
                    // last worked under: an agent that wakes itself after a
                    // teammate's request, or was started for one, stays
                    // that teammate's until its owner speaks to it.
                    TurnCause::Unattributed => last,
                },
            };
            Turn::Running {
                origin,
                turn: turn.clone(),
            }
        }
        Observed::Waiting => match end(facts, agent, recorded.clone(), &mut moved) {
            // The agent is there to read what waits in its inbox.
            Turn::Claimed { origin, .. } => Turn::Claimed {
                origin,
                gone: false,
            },
            turn => turn,
        },
        Observed::Exited | Observed::Removed => {
            // Nothing that waited will be read: let all of it go.
            for held in facts.held(agent) {
                drop_held(agent, &held, &mut moved);
            }
            match recorded.clone() {
                Turn::Running { origin, .. } => Turn::Idle { last: origin },
                // Nor will what is unread in a removed agent's inbox.
                Turn::Claimed { origin, .. } if observed == &Observed::Removed => {
                    Turn::Idle { last: origin }
                }
                // What is unread in its inbox still claims its next turn,
                // unless its owner clears that while it is gone.
                Turn::Claimed { origin, .. } => Turn::Claimed { origin, gone: true },
                idle => idle,
            }
        }
    };
    if turn != recorded {
        moved.changes.push(HomeChange::SetTurn {
            agent: agent.clone(),
            turn,
        });
    }
    moved
}

/// Ends a running turn: the oldest thing that waited, and what belongs to
/// the same request, goes to the inbox, and the rest keeps waiting. Returns
/// where the agent is afterwards. A turn that is not running is left as it
/// is.
fn end(facts: &dyn HomeFacts, agent: &AgentRef, turn: Turn, moved: &mut Moved) -> Turn {
    match turn {
        Turn::Running { origin: last, .. } => release(facts, agent, last, false, moved),
        turn => turn,
    }
}

/// Gives the agent the oldest thing that waits, and what belongs to the same
/// request. With nothing waiting it is idle, and last worked under `last`.
/// `gone` says whether it is there to read what it gets.
pub(super) fn release(
    facts: &dyn HomeFacts,
    agent: &AgentRef,
    last: Origin,
    gone: bool,
    moved: &mut Moved,
) -> Turn {
    let mut next: Option<Origin> = None;
    for held in facts.held(agent) {
        let (origin, released) = match &held {
            // Its message went while it waited: the agent is not given it.
            Held::Team(deliver) if facts.withdrawn(deliver) => {
                drop_held(agent, &held, moved);
                continue;
            }
            // What the owner allows may have changed while it waited.
            Held::Team(deliver) => match screen(facts, deliver) {
                Ok(origin) => {
                    let item = Box::new(inbox_item(deliver, &origin));
                    (Origin::Team(origin), Released::Team(item))
                }
                Err(_) => {
                    drop_held(agent, &held, moved);
                    continue;
                }
            },
            Held::Produced { input, origin } => (origin.clone(), Released::Produced(input.clone())),
        };
        if next
            .as_ref()
            .is_some_and(|next| !next.same_request(&origin))
        {
            continue;
        }
        moved.changes.push(HomeChange::Release {
            agent: agent.clone(),
            held: held.id(),
        });
        settle(&held, Settlement::Taken, moved);
        moved.inbox.push(released);
        next.get_or_insert(origin);
    }
    next.map_or(Turn::Idle { last }, |origin| Turn::Claimed { origin, gone })
}

fn drop_held(agent: &AgentRef, held: &Held, moved: &mut Moved) {
    moved.changes.push(HomeChange::Drop {
        agent: agent.clone(),
        held: held.id(),
    });
    settle(held, Settlement::Dropped, moved);
    moved.dropped.push(held.id());
}

/// Notes what became of something that waited, when a host is owed the
/// answer: a delivery it made. What an agent's turn produced came from no
/// host.
fn settle(held: &Held, settlement: Settlement, moved: &mut Moved) {
    if let Held::Team(deliver) = held {
        moved.settled.push(Settled {
            organization: deliver.organization.clone(),
            delivery: deliver.delivery.id.clone(),
            settlement,
        });
    }
}
