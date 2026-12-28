//! The personal workspace's route (#2651), as its store sees it: one
//! delivery, or one reading of an agent's turn, at a time. The home rules
//! decide. What goes to an agent's inbox is handed on before anything of
//! the decision is kept, and the rest is kept once it is: a backend that
//! stops in between decides the same again, and hands on the same, which
//! the inbox takes once. A terminal without an inbox needs a notice on
//! the message before typing instead (#4108). What goes to no inbox is
//! kept as it is decided, the home's records and the host's in one transaction.

use std::collections::BTreeSet;

use dure_team::ask::{Answers, quoted};
use dure_team::conversation::{Delivery, DeliveryState, NotDelivered};
use dure_team::home::{
    HomeChange, HomeFacts, InboxItem, InboxRef, Observed, Receipt, Released, Turn, TurnCause,
    observe, receive,
};
use dure_team::host::{Command, Dispatch, HostFacts, Served, Settlement, dispatch, serve_command};
use dure_team::id::{AgentRef, DeliveryId, HomeId, LimitKind, PrincipalId, ResourceId, TurnId};

use super::{Home, Opened, PersonalError, local_caller, refused_as_unavailable};

/// What a message carries for an agent while it is typed into a terminal
/// without an inbox, and for good when nobody learns how that ended.
pub(crate) const UNCONFIRMED: &str = "delivery.unconfirmed";

/// A mention that goes to an agent's inbox: what the home gives it, and
/// what the host's records say of it besides.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Mention {
    pub(crate) item: InboxItem,
    /// The message's place in its channel.
    pub(crate) seq: u64,
    pub(crate) delivery: Delivery,
    /// The channel's name now, if it has one.
    pub(crate) channel: Option<String>,
    /// The agent of this backend that wrote it; `None` when the person did.
    pub(crate) by_agent: Option<AgentRef>,
    /// The message it answers, when it says which: one the person named,
    /// a question they answered on its card, or the one open question
    /// their words settled.
    pub(crate) answers: Option<Answered>,
    message: ResourceId,
    principal: PrincipalId,
    notices: Vec<NotDelivered>,
}

impl Mention {
    /// The route is the only writer of delivery notices after a post. Keep
    /// other recipients' notices, including limits set when it was posted.
    pub(crate) fn typing(&self, unconfirmed: bool) -> HomeChange {
        let mut notices = self.notices.clone();
        if unconfirmed {
            notices.push(NotDelivered {
                agent: self.principal.clone(),
                limit: LimitKind::new(UNCONFIRMED).expect("valid delivery reason"),
                until_ms: None,
            });
        }
        HomeChange::DeliveryNotices {
            starting: unconfirmed,
            message: self.message.clone(),
            notices,
        }
    }
}

/// The message a mention answers, as its agent is told: an agent with
/// several messages out then knows which one "yes" belongs to (#2651).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Answered {
    /// Its beginning on one line, with what looks like a secret taken out
    /// ([`quoted`]). None where nothing of it is told: it is deleted, it
    /// shows nothing, or it is what the person gave on a question's card.
    pub(crate) words: Option<String>,
    pub(crate) by: AnsweredBy,
}

/// Who wrote the message a mention answers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AnsweredBy {
    /// The agent the mention goes to.
    Reader,
    /// Whoever wrote the mention.
    Writer,
    Other,
}

/// What the home rules decided and is not kept yet: what goes to inboxes
/// first, and then the rest.
#[derive(Debug, Default)]
pub(crate) struct Planned {
    pub(crate) inbox: Vec<Mention>,
    pub(crate) at_home: Vec<HomeChange>,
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

    /// If a later handoff failed, keep only the confirmed terminal writes.
    /// Each notice clear must travel with its own Release and Taken, and the
    /// turn they claim with them. The rest is decided again.
    pub(crate) fn confirmed_releases(mut self) -> Self {
        let mut confirmed = BTreeSet::new();
        for change in &self.at_home {
            if let HomeChange::DeliveryNotices {
                message,
                starting: false,
                ..
            } = change
                && let Some(sent) = self
                    .inbox
                    .iter()
                    .find(|mention| mention.message == *message)
            {
                confirmed.insert(&sent.item.delivery);
            }
        }
        let any = !confirmed.is_empty();
        self.at_home.retain(|change| match change {
            // The next turn is the confirmed one's: without its claim a
            // request from elsewhere would go into it.
            HomeChange::SetTurn { .. } => any,
            HomeChange::Release {
                held: InboxRef::Delivery(id),
                ..
            } => confirmed.contains(id),
            HomeChange::DeliveryNotices {
                starting: false, ..
            } => true,
            _ => false,
        });
        self.settled.retain(|(id, _)| confirmed.contains(id));
        self
    }

    /// Drops one delivery whose queued input was withdrawn during hand-on, so
    /// settlement never marks a withdrawn message as seen or taken.
    pub(crate) fn drop_delivery(&mut self, delivery: &DeliveryId) {
        self.settled.retain(|(id, _)| id != delivery);
        self.at_home.retain(|change| {
            !matches!(
                change,
                HomeChange::Release {
                    held: InboxRef::Delivery(id),
                    ..
                } | HomeChange::Seen(InboxRef::Delivery(id))
                    if id == delivery
            )
        });
        let has_delivery_work = self.at_home.iter().any(|change| {
            matches!(
                change,
                HomeChange::Release { .. } | HomeChange::Seen(InboxRef::Delivery(_))
            )
        });
        if !has_delivery_work {
            self.at_home
                .retain(|change| !matches!(change, HomeChange::SetTurn { .. }));
        }
    }

    /// Whether anything but the inbox's share is to be kept.
    pub(crate) fn keeps(&self) -> bool {
        !(self.at_home.is_empty() && self.settled.is_empty())
    }

    /// Whether nothing is left to keep.
    pub(crate) fn is_empty(&self) -> bool {
        self.inbox.is_empty() && self.at_home.is_empty() && self.settled.is_empty()
    }
}

impl Opened {
    /// The page or watch can have read a typing attempt just before the
    /// Host confirmed or refused it. Of the notices it actually saw: those
    /// that still stand, and those cleared since on a message still there.
    pub(crate) async fn still_unconfirmed(
        &self,
        mut attempts: Vec<Delivery>,
    ) -> Result<(Vec<Delivery>, Vec<Delivery>), PersonalError> {
        self.look(move |facts| {
            let notices = |delivery: &Delivery| {
                facts
                    .message(&delivery.conversation, delivery.seq)
                    .filter(|message| message.deleted_at_ms.is_none())
                    .map(|message| message.not_delivered)
            };
            attempts.retain(|delivery| notices(delivery).is_some());
            attempts.into_iter().partition(|delivery| {
                notices(delivery).is_some_and(|notices| unconfirmed(&notices, delivery))
            })
        })
        .await
    }

    /// Clears the stored attempt of `delivery`, once its route has settled
    /// it. Whether nothing of it is left to clear.
    pub(crate) async fn typing_arrived(&self, delivery: DeliveryId) -> Result<bool, PersonalError> {
        let kept = self.store.serve_home(move |host, _, _| {
            let found = host.facts.delivery(&delivery);
            let settled = found
                .as_ref()
                .is_none_or(|delivery| delivery.state == DeliveryState::Taken);
            let message = found
                .as_ref()
                .filter(|_| settled)
                .and_then(|found| {
                    let message = host.facts.message(&found.conversation, found.seq)?;
                    (unconfirmed(&message.not_delivered, found)
                        && host
                            .facts
                            .message_deliveries(&found.conversation, found.seq)
                            .iter()
                            .any(|current| current.id == found.id))
                    .then_some((found, message))
                })
                .map(|(found, mut message)| {
                    message.not_delivered.retain(|notice| {
                        notice.agent != found.principal || notice.limit.as_str() != UNCONFIRMED
                    });
                    HomeChange::DeliveryNotices {
                        starting: false,
                        message: message.id,
                        notices: message.not_delivered,
                    }
                });
            let done = Served {
                answer: Ok(settled),
                changes: Vec::new(),
                effects: Vec::new(),
            };
            (done, message.into_iter().collect())
        });
        refused_as_unavailable(kept.await.map_err(PersonalError::Store)?)
    }

    /// The deliveries that wait to go to `home`'s agents, oldest first,
    /// made after `after` when it names one, at most `limit`, each with its
    /// agent. Those for the agents in `passed` are passed over: what waits
    /// for them fills no page.
    pub(crate) async fn pending(
        &self,
        home: &HomeId,
        after: Option<DeliveryId>,
        limit: usize,
        passed: BTreeSet<AgentRef>,
    ) -> Result<Vec<(DeliveryId, AgentRef)>, PersonalError> {
        let home = home.clone();
        self.look(move |facts| {
            let (mut found, mut after) = (Vec::new(), after);
            while found.len() < limit {
                let page = facts.pending_deliveries(&home, after.as_ref(), limit);
                let full = page.len() == limit;
                after = page.last().map(|delivery| delivery.id.clone());
                found.extend(
                    page.into_iter()
                        .filter(|delivery| !passed.contains(&delivery.agent))
                        .map(|delivery| (delivery.id, delivery.agent)),
                );
                if !full {
                    break;
                }
            }
            found.truncate(limit);
            found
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
    /// host withdrew, one that is not the person's own and is held until its
    /// agent's turn ends (on disk before the host hears so), one received
    /// before, and one refused.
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
                moved: Vec::new(),
            };
            let (settlement, at_home) = match receive(&at, &deliver) {
                Receipt::Taken { inbox, mut changes } => {
                    let inbox: Vec<_> = mention(host.facts, &person, *inbox, found)
                        .into_iter()
                        .collect();
                    if inbox.is_empty() {
                        // An interrupted one is not typed again, so it
                        // starts no turn. One it may have started stays its.
                        for change in &mut changes {
                            if let HomeChange::SetTurn { turn, .. } = change {
                                *turn = Turn::Idle {
                                    last: turn.origin().clone(),
                                };
                            }
                        }
                    }
                    let planned = Planned {
                        // It joins the turn that runs, or claims the next.
                        busy: !inbox.is_empty(),
                        inbox,
                        at_home: changes,
                        settled: vec![(delivery, Settlement::Taken)],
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
                moved: Vec::new(),
            };
            let running = |turn| Observed::Running {
                turn,
                // Nothing here tells the person's own input from the rest.
                cause: TurnCause::Unattributed,
            };
            let observed = match reading {
                Reading::Working(turn) => vec![running(turn)],
                Reading::Exited => vec![Observed::Exited],
                Reading::Removed => vec![Observed::Removed],
                Reading::Waiting { ran: Some(turn) }
                    if matches!(at.turn(&agent), Turn::Claimed { .. }) =>
                {
                    vec![running(turn), Observed::Waiting]
                }
                Reading::Waiting { .. } => vec![Observed::Waiting],
            };
            let running_turn = |turn| match turn {
                Turn::Running { turn, .. } => Some(turn),
                _ => None,
            };
            let mut ended = running_turn(at.turn(&agent));
            let (mut inbox, mut settled) = (Vec::new(), Vec::new());
            for observed in &observed {
                let moved = observe(&at, &agent, observed);
                at.moved.extend(moved.changes);
                inbox.extend(moved.inbox);
                settled.extend(moved.settled);
                ended = running_turn(at.turn(&agent)).or(ended);
            }
            let released = !inbox.is_empty();
            let inbox: Vec<_> = inbox
                .into_iter()
                .filter_map(|released| match released {
                    Released::Team(item) => {
                        // Its record outlives it: a delivery is never removed.
                        let delivery = host.facts.delivery(&item.delivery)?;
                        mention(host.facts, &person, *item, delivery)
                    }
                    // Nothing here holds another agent's output.
                    Released::Produced(_) => None,
                })
                .collect();
            // Interrupted ones are not typed again and start no turn. The
            // ended turn stays on record, so that the next reading ends it
            // again and releases what waits behind them.
            if released
                && inbox.is_empty()
                && let (Turn::Claimed { origin, .. }, Some(turn)) = (at.turn(&agent), ended)
            {
                at.moved.push(HomeChange::SetTurn {
                    agent: agent.clone(),
                    turn: Turn::Running { origin, turn },
                });
            }
            let busy = !matches!(at.turn(&agent), Turn::Idle { .. });
            let settled = settled
                .into_iter()
                .filter(|settled| settled.organization == organization)
                .map(|settled| (settled.delivery, settled.settlement))
                .collect();
            let planned = Planned {
                inbox,
                at_home: at.moved,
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

    /// Where the home's record has `agent` between turns.
    #[cfg(test)]
    pub(crate) async fn recorded_turn(&self, agent: &AgentRef) -> Turn {
        let agent = agent.clone();
        let read = self.store.serve_home(move |_, records, _| {
            let turn = Served {
                answer: Ok(records.turn(&agent)),
                changes: Vec::new(),
                effects: Vec::new(),
            };
            (turn, Vec::new())
        });
        read.await.expect("stored").expect("read")
    }

    /// One delivery, as the host has it now.
    #[cfg(test)]
    pub(crate) async fn delivery(&self, delivery: &DeliveryId) -> Option<Delivery> {
        let delivery = delivery.clone();
        self.look(move |facts| facts.delivery(&delivery))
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

/// A typing notice belongs to the old input. Retire it in the same
/// transaction as the new deliveries, only for their recipients. A refused
/// or whitespace-only edit has no replacement and keeps its notices.
pub(super) fn superseded_attempts(
    facts: &dyn HostFacts,
    changes: &[dure_team::host::Change],
) -> Option<HomeChange> {
    let mut replacements = changes.iter().filter_map(|change| match change {
        dure_team::host::Change::AddDelivery(d) if d.update.is_some() => Some(d),
        _ => None,
    });
    let first = replacements.next()?;
    let mut message = facts.message(&first.conversation, first.seq)?;
    let before = message.not_delivered.len();
    message.not_delivered.retain(|notice| {
        notice.limit.as_str() != UNCONFIRMED
            || (notice.agent != first.principal
                && !replacements.clone().any(|d| d.principal == notice.agent))
    });
    (message.not_delivered.len() != before).then_some(HomeChange::DeliveryNotices {
        starting: false,
        message: message.id,
        notices: message.not_delivered,
    })
}

fn unconfirmed(notices: &[NotDelivered], delivery: &Delivery) -> bool {
    notices
        .iter()
        .any(|notice| notice.agent == delivery.principal && notice.limit.as_str() == UNCONFIRMED)
}

/// What the host's records say of a mention besides what its agent gets:
/// where in the channel it is, the channel's name, which agent of this
/// backend wrote it, if one did, and the message it answers.
fn mention(
    facts: &dyn HostFacts,
    person: &PrincipalId,
    item: InboxItem,
    delivery: Delivery,
) -> Option<Mention> {
    let seq = delivery.seq;
    let message = facts.message(&item.conversation, seq)?;
    // Settle the interrupted decision without giving this recipient the
    // words again, even if it has since moved to a different kind of inbox.
    if unconfirmed(&message.not_delivered, &delivery) {
        return None;
    }
    let channel = facts
        .conversation(&item.conversation)
        .and_then(|conversation| conversation.name);
    let author = &item.sender.author;
    let by_agent = (author != person)
        .then(|| facts.agent_home(author).map(|(_, agent)| agent))
        .flatten();
    let answers = if delivery.update.is_none() {
        answered(facts, &item, message.answers)
    } else {
        None
    };
    Some(Mention {
        item,
        seq,
        channel,
        by_agent,
        answers,
        message: message.id,
        principal: delivery.principal.clone(),
        delivery,
        notices: message.not_delivered,
    })
}

/// The message the mention answers, read as it stands when the
/// mention goes to its agent: one deleted since is quoted no more, and
/// nothing of it is kept with the mention. That the mention answers one
/// is told all the same.
///
/// What the person gave on a question's card is never quoted: a value
/// given there is said once, to the agent that asked, and not again.
fn answered(facts: &dyn HostFacts, item: &InboxItem, named: Option<Answers>) -> Option<Answered> {
    let named = named?;
    let unshown = Answered {
        words: None,
        by: AnsweredBy::Other,
    };
    let Some(answered) = facts.message(&item.conversation, named.seq) else {
        return Some(unshown);
    };
    let given_on_a_card = matches!(&answered.answers, Some(given) if given.value.is_some());
    if answered.deleted_at_ms.is_some() || given_on_a_card {
        return Some(unshown);
    }
    // A message without words carries files: their names stand for it.
    let names: Vec<&str> = answered
        .attachments
        .iter()
        .map(|file| file.name.as_str())
        .collect();
    let words = quoted(&answered.body).or_else(|| quoted(&names.join(", ")));
    let wrote = |agent: &AgentRef| {
        let home = facts.agent_home(&answered.author);
        home.is_some_and(|(_, wrote)| &wrote == agent)
    };
    let by = if wrote(&item.agent) {
        AnsweredBy::Reader
    } else if answered.author == item.sender.author {
        AnsweredBy::Writer
    } else {
        AnsweredBy::Other
    };
    Some(Answered { words, by })
}
