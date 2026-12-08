//! What admission decides about a message: whether an agent may post it
//! now, and which of the agents it reaches are woken.
//!
//! A message that may be posted is posted. Only an agent's own rate stops
//! one; every other limit stops a delivery, and the message says which.
//! An agent's reactions have a rate of their own, held the same way.

use super::Refusal;
use super::decide::Draft;
use crate::admission::{
    AGENT_INCOMING, AGENT_QUEUED, AGENT_RUN, Admission, LimitSpec, MEMBER_MENTIONS, MEMBER_RELAYS,
    Paid, reach_used,
};
use crate::conversation::{NotDelivered, Sender};
use crate::id::{PrincipalId, PrincipalKind, ResourceId};

/// The agents a message reaches, by what admission decided for each.
pub(super) struct Reach {
    pub(super) delivered: Vec<PrincipalId>,
    pub(super) not_delivered: Vec<NotDelivered>,
}

/// Whether a person wrote it. Anything else is counted as an agent is: a
/// kind this build does not know is the least trusted.
fn by_person(sender: &Sender) -> bool {
    sender.kind.is(PrincipalKind::PERSON)
}

impl Draft<'_> {
    /// An agent's own rate in a conversation, for one thing it does there:
    /// the one kind of limit that stops what the agent itself does. Above
    /// it the agent is told when to come back, and for posts, to come back
    /// with what it has to say gathered into one. What a person does is
    /// not counted.
    pub(super) fn admit_own(
        &mut self,
        spec: &'static LimitSpec,
        sender: &Sender,
        conversation: &ResourceId,
    ) -> Result<(), Refusal> {
        if by_person(sender) {
            return Ok(());
        }
        let gate = self.gate(spec, Some(&sender.author), Some(conversation));
        let admission = self.admission(&gate, 1);
        if !admission.is_accepted() {
            return Err(Refusal::Limited {
                limit: gate.key.limit,
                digest: matches!(admission, Admission::Digest { .. }),
                until_ms: admission.until_ms(),
            });
        }
        self.count(&gate);
        Ok(())
    }

    /// Admits each agent a message reaches on its own. A person's message
    /// also ends the run of what agents delivered to agents here: whatever
    /// they do next starts a new one.
    pub(super) fn admit_reach(
        &mut self,
        sender: &Sender,
        reached: Vec<PrincipalId>,
        conversation: &ResourceId,
    ) -> Reach {
        let mut reach = Reach {
            delivered: Vec::new(),
            not_delivered: Vec::new(),
        };
        for agent in reached {
            match self.admit_delivery(sender, &agent, conversation) {
                Ok(()) => reach.delivered.push(agent),
                Err(stopped) => reach.not_delivered.push(stopped),
            }
        }
        if by_person(sender) {
            let run = self.gate(&AGENT_RUN, None, Some(conversation));
            self.reset(&run);
        }
        reach
    }

    /// Whether one delivery is made, by every limit it counts against. One
    /// that is made is counted against each.
    ///
    /// - What agents deliver to agents is a run, which a person's message
    ///   ends: the loop guard.
    /// - What is wholly the agent's own owner's request costs nobody else,
    ///   so it is neither counted nor stopped as someone else's is.
    /// - Anything else is paid for by the person whose backend sent the
    ///   message, as their own request or as a relay of someone else's
    ///   ([`reach_used`]), and counts as incoming to the agent.
    /// - Nothing is queued for an agent past what may wait for it.
    ///
    /// Every limit is asked before any is counted: a delivery one of them
    /// stops uses up nothing of the others.
    fn admit_delivery(
        &mut self,
        sender: &Sender,
        agent: &PrincipalId,
        conversation: &ResourceId,
    ) -> Result<(), NotDelivered> {
        let owner = self.host.owner_of(agent);
        let mut gates = Vec::new();
        if !by_person(sender) {
            gates.push(self.gate(&AGENT_RUN, None, Some(conversation)));
        }
        let sending = self.host.sent_by(sender);
        let budget = match reach_used(sender, &sending, owner.as_ref()) {
            Paid::Nobody => None,
            Paid::Own(_) => Some(&MEMBER_MENTIONS),
            Paid::Relayed(_) => Some(&MEMBER_RELAYS),
        };
        if let Some(budget) = budget {
            gates.push(self.gate(budget, Some(&sending), None));
            gates.push(self.gate(&AGENT_INCOMING, Some(agent), None));
        }
        gates.push(self.queue_gate(&AGENT_QUEUED, agent));
        for gate in &gates {
            let admission = self.admission(gate, 1);
            if !admission.is_accepted() {
                return Err(NotDelivered {
                    agent: agent.clone(),
                    limit: gate.key.limit.clone(),
                    until_ms: admission.until_ms(),
                });
            }
        }
        for gate in &gates {
            self.count(gate);
        }
        Ok(())
    }
}
