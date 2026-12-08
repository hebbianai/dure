//! Who a command or query is asked as.
//!
//! One place resolves it for both, so a read is never answered as someone
//! other than a write would be carried out as.

use super::{Caller, Host, Refusal};
use crate::conversation::{Delivery, DeliveryState, Sender};
use crate::id::{DeliveryId, PrincipalId, PrincipalKind};
use crate::names::action;
use crate::policy::Actor;

/// The actor a caller's request runs as, and the request it belongs to.
pub(super) struct Asked {
    pub(super) actor: Actor,
    /// For an agent: who sent the delivery that started its turn. `None`
    /// when it works under its owner alone, and for a person.
    pub(super) started_by: Option<Sender>,
}

impl Host<'_> {
    /// Resolves the caller: the person, or the agent their backend speaks
    /// for. An agent's requesters and managers come from this host's own
    /// records, never from the caller.
    pub(super) fn asked(&self, caller: &Caller) -> Result<Asked, Refusal> {
        let Some(acting) = &caller.acting else {
            return Ok(Asked {
                actor: caller.person(),
                started_by: None,
            });
        };
        self.represents(caller, &acting.agent)?;
        let started_by = match &acting.for_delivery {
            None => None,
            Some(delivery) => Some(self.started_by(&acting.agent, delivery)?),
        };
        let owner = self.owner_of(&acting.agent);
        let on_behalf_of = started_by.as_ref().map_or_else(Vec::new, |sender| {
            // The agent's owner already bounds it: the others are named.
            let mut bounds = sender.bounds();
            bounds.retain(|person| Some(person) != owner.as_ref());
            bounds
        });
        let actor = Actor {
            on_behalf_of,
            ..self.standing(&acting.agent)
        };
        Ok(Asked { actor, started_by })
    }

    /// Checks that the caller is an agent's own backend: its owner, on the
    /// backend the agent runs on.
    pub(super) fn represents(&self, caller: &Caller, agent: &PrincipalId) -> Result<(), Refusal> {
        let represent = action::of(action::AGENT_REPRESENT);
        self.allow(
            &caller.person(),
            represent,
            &self.agent_ref(agent),
            &caller.context,
        )?;
        let home = self.facts.agent_home(agent).map(|(home, _)| home);
        if home.is_none() || home != caller.home {
            return Err(Refusal::WrongHome);
        }
        Ok(())
    }

    /// The delivery `id`, for the person whose agent it went to. Anyone
    /// else's is as unknown as one that does not exist: which deliveries
    /// there are says how much reached agents, in conversations the asker
    /// may read nothing of.
    pub(super) fn delivery_of(
        &self,
        owner: Option<&PrincipalId>,
        id: &DeliveryId,
    ) -> Result<Delivery, Refusal> {
        self.facts
            .delivery(id)
            .filter(|found| owner.is_some() && self.owner_of(&found.principal).as_ref() == owner)
            .ok_or(Refusal::UnknownDelivery)
    }

    /// Who sent the delivery an agent's turn started with. The delivery
    /// must have gone to an agent of the same owner: the agent itself, or
    /// the one whose turn it was started in. And its backend must have
    /// taken it: one that was refused, withdrawn or never answered for
    /// reached no agent, so no turn started with it and nothing is done in
    /// its sender's name.
    fn started_by(&self, agent: &PrincipalId, delivery: &DeliveryId) -> Result<Sender, Refusal> {
        let found = self.delivery_of(self.owner_of(agent).as_ref(), delivery)?;
        if found.state != DeliveryState::Taken {
            return Err(Refusal::DeliveryNotTaken);
        }
        Ok(found.sender)
    }

    /// A principal asked about as itself: working for nobody, and for an
    /// agent, under the agents that manage it.
    pub(super) fn standing(&self, principal: &PrincipalId) -> Actor {
        Actor {
            managers: self.facts.managers(principal),
            ..Actor::of(principal.clone())
        }
    }

    /// The actor a stored sender was when it sent: an agent bounded by
    /// everyone its request had passed through, under its managers.
    pub(super) fn sent_as(&self, sender: &Sender) -> Actor {
        if !sender.kind.is(PrincipalKind::AGENT) {
            return Actor::of(sender.author.clone());
        }
        let owner = self.owner_of(&sender.author);
        let mut bounds = sender.bounds();
        bounds.retain(|person| Some(person) != owner.as_ref());
        Actor {
            on_behalf_of: bounds,
            ..self.standing(&sender.author)
        }
    }

    /// The person whose backend sent a message: its author, or the owner
    /// of the agent that wrote it. Read from the host's own facts, not
    /// from what the message says of whose request it is.
    pub(super) fn sent_by(&self, sender: &Sender) -> PrincipalId {
        self.owner_of(&sender.author)
            .unwrap_or_else(|| sender.author.clone())
    }

    /// The person an agent belongs to.
    pub(super) fn owner_of(&self, agent: &PrincipalId) -> Option<PrincipalId> {
        self.facts.principal(agent).and_then(|facts| facts.owner)
    }
}
