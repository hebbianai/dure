//! An agent's turns, kept in step with what its session host reports.
//!
//! The record follows the host's current truth rather than a stream of
//! events, so a report that never arrived cannot leave it stuck: a turn
//! that ended unseen is ended when the next one is seen, and an agent that
//! is gone lets go of everything that waited for it.

use super::inbox::{inbox_item, screen};
use super::{Held, HomeChange, HomeFacts, InboxRef, Origin, Released, Turn, TurnCause};
use crate::id::{AgentRef, TurnId};

/// What the session host says an agent is doing right now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Observed {
    /// The turn the host calls `turn` is running.
    Running { turn: TurnId, cause: TurnCause },
    /// The agent is there, and no turn is running.
    Waiting,
    /// The agent's process is gone.
    Exited,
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
        Observed::Exited => {
            // Nothing that waited will be read: let all of it go.
            for held in facts.held(agent) {
                drop_held(agent, &held, &mut moved);
            }
            match recorded.clone() {
                Turn::Running { origin, .. } => Turn::Idle { last: origin },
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
    let Turn::Running { origin: last, .. } = turn else {
        return turn;
    };
    let mut next: Option<Origin> = None;
    for held in facts.held(agent) {
        let (origin, released) = match &held {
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
        moved.inbox.push(released);
        next.get_or_insert(origin);
    }
    next.map_or(Turn::Idle { last }, |origin| Turn::Claimed {
        origin,
        gone: false,
    })
}

fn drop_held(agent: &AgentRef, held: &Held, moved: &mut Moved) {
    moved.changes.push(HomeChange::Release {
        agent: agent.clone(),
        held: held.id(),
    });
    moved.dropped.push(held.id());
}
