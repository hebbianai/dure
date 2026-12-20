//! The personal workspace's route (#2651), as its store sees it: one
//! delivery, or one reading of an agent's turn, at a time. The home rules
//! decide. What goes to an agent's inbox is handed on before anything of
//! the decision is kept, and the rest is kept once it is: a backend that
//! stops in between decides the same again, and hands on the same, which
//! the inbox takes once. What goes to no inbox is kept as it is decided,
//! the home's records and the host's in one transaction.

use std::collections::BTreeSet;

use dure_team::conversation::DeliveryState;
use dure_team::home::{
    HomeChange, HomeFacts, InboxItem, Moved, Observed, Receipt, Released, Turn, TurnCause, observe,
    receive,
};
use dure_team::host::{Command, Dispatch, HostFacts, Served, Settlement, dispatch, serve_command};
use dure_team::id::{AgentRef, DeliveryId, HomeId, PrincipalId, TurnId};

use super::{Home, Opened, PersonalError, local_caller, refused_as_unavailable};

/// A mention that goes to an agent's inbox: what the home gives it, and
/// what the host's records say of it besides.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Mention {
    pub(crate) item: InboxItem,
    /// The message's place in its channel.
    pub(crate) seq: u64,
    /// The channel's name now, if it has one.
    pub(crate) channel: Option<String>,
    /// The agent of this backend that wrote it; `None` when the person did.
    pub(crate) by_agent: Option<AgentRef>,
}

/// What the home rules decided and is not kept yet: what goes to inboxes
/// first, and then the rest.
#[derive(Debug, Default)]
pub(crate) struct Planned {
    pub(crate) inbox: Vec<Mention>,
    at_home: Vec<HomeChange>,
    settled: Vec<(DeliveryId, Settlement)>,
    /// Whether the agent's turn runs or is claimed once this is kept.
    pub(crate) busy: bool,
}

/// One reading of an agent's turns, as its runtime gives it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Reading {
    /// A turn runs, or waits for its person's answer: the turn its runtime
    /// names so.
    Working(TurnId),
    /// No turn runs. `ran` names a turn that finished since the last
    /// reading, or that may have, as after a restart: nothing saw it run.
    Waiting { ran: Option<TurnId> },
    /// Its process is gone, or it was stopped.
    Exited,
    /// It was removed: nothing given to it is read again.
    Removed,
}

impl Planned {
    /// A decision as a test makes it up.
    #[cfg(test)]
    pub(crate) fn of(at_home: Vec<HomeChange>, settled: Vec<(DeliveryId, Settlement)>) -> Self {
        Self {
            inbox: Vec::new(),
            at_home,
            settled,
            busy: false,
        }
    }

    /// Whether nothing is left to keep.
    pub(crate) fn is_empty(&self) -> bool {
        self.inbox.is_empty() && self.at_home.is_empty() && self.settled.is_empty()
    }
}

impl Opened {
    /// The deliveries that wait to go to `home`'s agents, oldest first,
    /// made after `after` when it names one, at most `limit`, each with its
    /// agent.
    pub(crate) async fn pending(
        &self,
        home: &HomeId,
        after: Option<DeliveryId>,
        limit: usize,
    ) -> Result<Vec<(DeliveryId, AgentRef)>, PersonalError> {
        let home = home.clone();
        self.look(move |facts| {
            let pending = facts.pending_deliveries(&home, after.as_ref(), limit);
            pending
                .into_iter()
                .map(|delivery| (delivery.id, delivery.agent))
                .collect()
        })
        .await
    }

    /// The agents whose turns this home follows, by name, after `after`
    /// when it names one, at most `limit`: whatever waits here waits for one
    /// of them.
    pub(crate) async fn busy(
        &self,
        after: Option<AgentRef>,
        limit: usize,
    ) -> Result<Vec<AgentRef>, PersonalError> {
        let read = self.store.serve_home(move |_, records, _| {
            let busy = Served {
                answer: Ok(records.busy(after.as_ref(), limit)),
                changes: Vec::new(),
                effects: Vec::new(),
            };
            (busy, Vec::new())
        });
        refused_as_unavailable(read.await.map_err(PersonalError::Store)?)
    }

    /// Decides what becomes of one delivery that waits, for the agents in
    /// `present`. One that goes to its agent's inbox now is planned, to be
    /// kept once it is handed on. Anything else is kept here: a delivery the
    /// host withdrew, one held until its agent's turn ends (on disk before
    /// the host hears so), one received before, and one refused.
    pub(crate) async fn plan_delivery(
        &self,
        home: &HomeId,
        delivery: DeliveryId,
        present: BTreeSet<AgentRef>,
    ) -> Result<Planned, PersonalError> {
        let (organization, person, home) =
            (self.organization.clone(), self.person.clone(), home.clone());
        let now_ms = (self.clock)();
        let planned = self.store.serve_home(move |host, records, ids| {
            let nothing = |changes| Served {
                answer: Ok(Planned::default()),
                changes,
                effects: Vec::new(),
            };
            let pending = host
                .facts
                .delivery(&delivery)
                .filter(|found| found.state == DeliveryState::Pending);
            let Some(found) = pending else {
                return (nothing(Vec::new()), Vec::new());
            };
            let deliver = match dispatch(host, &found, now_ms) {
                Dispatch::Send(deliver) => deliver,
                Dispatch::Cancel(change) => return (nothing(vec![change]), Vec::new()),
            };
            let at = Home {
                facts: host.facts,
                records,
                organization: &organization,
                person: &person,
                home: &home,
                present: &present,
                moved: None,
            };
            let (settlement, at_home) = match receive(&at, &deliver) {
                Receipt::Taken { inbox, changes } => {
                    let planned = Planned {
                        inbox: vec![mention(host.facts, &person, *inbox, found.seq)],
                        at_home: changes,
                        settled: vec![(delivery, Settlement::Taken)],
                        // It joins the turn that runs, or claims the next.
                        busy: true,
                    };
                    return (
                        Served {
                            answer: Ok(planned),
                            changes: Vec::new(),
                            effects: Vec::new(),
                        },
                        Vec::new(),
                    );
                }
                Receipt::Held { changes } => (Settlement::Held, changes),
                Receipt::Duplicate { settlement } => (settlement, Vec::new()),
                Receipt::Refused(_) => (Settlement::Refused, Vec::new()),
            };
            let caller = local_caller(&person, &home, None, now_ms);
            let settle = Command::Settle {
                delivery,
                settlement,
            };
            let Served {
                answer,
                changes,
                effects,
            } = serve_command(host, ids, &caller, &settle);
            // A settle the host refuses keeps nothing at home either.
            let settled = Served {
                answer: answer.map(|_| Planned::default()),
                changes,
                effects,
            };
            (settled, at_home)
        });
        refused_as_unavailable(planned.await.map_err(PersonalError::Store)?)
    }

    /// Brings `agent`'s turn record in step with one reading of it, for the
    /// agents in `present`: what that releases to its inbox, what it lets go
    /// of, and what the host hears of either, planned to be kept once the
    /// released is handed on.
    ///
    /// An agent whose inbox had something that claimed its next turn, and
    /// that finished a turn nobody saw run, read it in that turn: the turn
    /// ran and ended.
    pub(crate) async fn plan_turn(
        &self,
        home: &HomeId,
        agent: AgentRef,
        reading: Reading,
        present: BTreeSet<AgentRef>,
    ) -> Result<Planned, PersonalError> {
        let (organization, person, home) =
            (self.organization.clone(), self.person.clone(), home.clone());
        let planned = self.store.serve_home(move |host, records, _| {
            let mut at = Home {
                facts: host.facts,
                records,
                organization: &organization,
                person: &person,
                home: &home,
                present: &present,
                moved: None,
            };
            let running = |turn| Observed::Running {
                turn,
                // Nothing here tells the person's own input from the rest.
                cause: TurnCause::Unattributed,
            };
            let moved = match reading {
                Reading::Working(turn) => observe(&at, &agent, &running(turn)),
                Reading::Exited => observe(&at, &agent, &Observed::Exited),
                Reading::Removed => observe(&at, &agent, &Observed::Removed),
                Reading::Waiting { ran: Some(turn) }
                    if matches!(at.turn(&agent), Turn::Claimed { .. }) =>
                {
                    let mut moved = observe(&at, &agent, &running(turn));
                    at.moved = moved.changes.iter().rev().find_map(|change| match change {
                        HomeChange::SetTurn { agent: set, turn } if set == &agent => {
                            Some((set.clone(), turn.clone()))
                        }
                        _ => None,
                    });
                    let ended = observe(&at, &agent, &Observed::Waiting);
                    moved.changes.extend(ended.changes);
                    moved.inbox.extend(ended.inbox);
                    moved.settled.extend(ended.settled);
                    moved
                }
                Reading::Waiting { .. } => observe(&at, &agent, &Observed::Waiting),
            };
            let busy = !matches!(turn_after(&at, &agent, &moved.changes), Turn::Idle { .. });
            let Moved {
                changes,
                inbox,
                settled,
                ..
            } = moved;
            let inbox = inbox
                .into_iter()
                .filter_map(|released| match released {
                    Released::Team(item) => {
                        // Its record outlives it: a delivery is never removed.
                        let seq = host
                            .facts
                            .delivery(&item.delivery)
                            .map_or(item.thread, |found| found.seq);
                        Some(mention(host.facts, &person, *item, seq))
                    }
                    // Nothing here holds another agent's output.
                    Released::Produced(_) => None,
                })
                .collect();
            let settled = settled
                .into_iter()
                .filter(|settled| settled.organization == organization)
                .map(|settled| (settled.delivery, settled.settlement))
                .collect();
            let planned = Planned {
                inbox,
                at_home: changes,
                settled,
                busy,
            };
            (
                Served {
                    answer: Ok(planned),
                    changes: Vec::new(),
                    effects: Vec::new(),
                },
                Vec::new(),
            )
        });
        refused_as_unavailable(planned.await.map_err(PersonalError::Store)?)
    }

    /// Where the host has one delivery now.
    #[cfg(test)]
    pub(crate) async fn delivery_state(&self, delivery: &DeliveryId) -> Option<DeliveryState> {
        let delivery = delivery.clone();
        self.look(move |facts| facts.delivery(&delivery).map(|found| found.state))
            .await
            .expect("read")
    }

    /// Keeps what was planned, once what it gives to inboxes was handed on:
    /// the home's records and what the host hears, in one transaction. A
    /// settlement the host refuses is not kept, and the rest is: what the
    /// agent was given, or what was let go, is so whatever the host says.
    pub(crate) async fn keep(&self, home: &HomeId, planned: Planned) -> Result<(), PersonalError> {
        let Planned {
            at_home, settled, ..
        } = planned;
        if at_home.is_empty() && settled.is_empty() {
            return Ok(());
        }
        let caller = local_caller(&self.person, home, None, (self.clock)());
        let kept = self.store.serve_home(move |host, _, ids| {
            let (mut changes, mut effects) = (Vec::new(), Vec::new());
            for (delivery, settlement) in settled {
                let settle = Command::Settle {
                    delivery,
                    settlement,
                };
                let served = serve_command(host, ids, &caller, &settle);
                if served.answer.is_ok() {
                    changes.extend(served.changes);
                    effects.extend(served.effects);
                }
            }
            let kept = Served {
                answer: Ok(()),
                changes,
                effects,
            };
            (kept, at_home)
        });
        refused_as_unavailable(kept.await.map_err(PersonalError::Store)?)
    }
}

/// Where `agent` is between turns once `changes` are kept.
fn turn_after(at: &Home<'_>, agent: &AgentRef, changes: &[HomeChange]) -> Turn {
    let set = changes.iter().rev().find_map(|change| match change {
        HomeChange::SetTurn { agent: set, turn } if set == agent => Some(turn.clone()),
        _ => None,
    });
    set.unwrap_or_else(|| at.turn(agent))
}

/// What the host's records say of a mention besides what its agent gets:
/// where in the channel it is, the channel's name, and which agent of this
/// backend wrote it, if one did.
fn mention(facts: &dyn HostFacts, person: &PrincipalId, item: InboxItem, seq: u64) -> Mention {
    let channel = facts
        .conversation(&item.conversation)
        .and_then(|conversation| conversation.name);
    let author = &item.sender.author;
    let by_agent = (author != person)
        .then(|| facts.agent_home(author).map(|(_, agent)| agent))
        .flatten();
    Mention {
        item,
        seq,
        channel,
        by_agent,
    }
}
