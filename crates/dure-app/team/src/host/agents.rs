//! Agents in an organization: making one known, and seating it.

use super::decide::Draft;
use super::{Change, Refusal, Reply};
use crate::conversation::ConversationKind;
use crate::id::{AgentRef, PrincipalId, PrincipalKind, ResourceId};
use crate::names::{action, role};
use crate::policy::{Actor, MAX_MANAGERS};
use crate::principal::{PrincipalFacts, Standing};
use crate::resource::ResourceRef;

impl Draft<'_> {
    /// Makes an agent of the caller's own backend known here. The backend
    /// is the one the transport proved: nobody registers an agent onto
    /// someone else's.
    pub(super) fn register_agent(&mut self, agent: &AgentRef) -> Result<Reply, Refusal> {
        let person = self.caller.person();
        let home = self.caller.home.as_ref().ok_or(Refusal::NoHome)?;
        self.allow(
            &person,
            action::AGENT_REGISTER,
            &self.host.organization_ref(),
        )?;
        let known = self
            .host
            .facts
            .agent_principal(&person.principal, home, agent);
        if let Some(principal) = known {
            return Ok(Reply::Agent { principal });
        }
        let principal = self.ids.principal();
        self.changes.push(Change::AddAgent {
            id: principal.clone(),
            facts: PrincipalFacts {
                scope: self.host.scope(),
                kind: PrincipalKind::known(PrincipalKind::AGENT),
                standing: Standing::Active,
                owner: Some(person.principal.clone()),
                expires_at_ms: None,
            },
            home: home.clone(),
            agent: agent.clone(),
        });
        self.grant_to(
            &person.principal,
            role::AGENT_OWNER,
            &self.host.agent_ref(&principal),
        )?;
        Ok(Reply::Agent { principal })
    }

    /// Records the agents that manage an agent, as its own backend reads
    /// them. Each is another agent of the same owner.
    pub(super) fn set_managers(
        &mut self,
        agent: &PrincipalId,
        managers: &[PrincipalId],
    ) -> Result<Reply, Refusal> {
        self.host.represents(self.caller, agent)?;
        if managers.len() > MAX_MANAGERS {
            return Err(Refusal::TooManyManagers);
        }
        let owner = self.host.owner_of(agent);
        for (index, manager) in managers.iter().enumerate() {
            let facts = self
                .host
                .facts
                .principal(manager)
                .ok_or(Refusal::UnknownPrincipal)?;
            let own_agent = facts.kind.is(PrincipalKind::AGENT) && facts.owner == owner;
            if !own_agent || manager == agent || managers[..index].contains(manager) {
                return Err(Refusal::NotAManager);
            }
        }
        self.changes.push(Change::SetManagers {
            agent: agent.clone(),
            managers: managers.to_vec(),
        });
        Ok(Reply::Done)
    }

    pub(super) fn seat_agent(
        &mut self,
        actor: &Actor,
        conversation: &ResourceId,
        agent: &PrincipalId,
        with_managers: bool,
    ) -> Result<Reply, Refusal> {
        // A direct conversation has its two parties and nobody else.
        if self.conversation(conversation)?.kind != ConversationKind::Channel {
            return Err(Refusal::NotAChannel);
        }
        let seat = self.host.conversation_ref(conversation);
        self.allow(actor, action::AGENT_SEAT_ADD, &seat)?;
        // Managers first, so the one they manage is seated beside them.
        for manager in self.host.facts.managers(agent) {
            if self.holds(&manager, role::AGENT_SEAT, &seat) {
                continue;
            }
            if !with_managers {
                return Err(Refusal::ManagerNotSeated);
            }
            self.seat(actor, &manager, &seat)?;
        }
        if !self.holds(agent, role::AGENT_SEAT, &seat) {
            self.seat(actor, agent, &seat)?;
        }
        Ok(Reply::Done)
    }

    /// Seats one agent of the actor's.
    pub(super) fn seat(
        &mut self,
        actor: &Actor,
        agent: &PrincipalId,
        seat: &ResourceRef,
    ) -> Result<(), Refusal> {
        self.allow(actor, action::AGENT_MANAGE, &self.host.agent_ref(agent))?;
        self.grant_to(agent, role::AGENT_SEAT, seat)
    }

    pub(super) fn unseat_agent(
        &mut self,
        actor: &Actor,
        conversation: &ResourceId,
        agent: &PrincipalId,
    ) -> Result<Reply, Refusal> {
        // A direct conversation keeps its two parties.
        if self.conversation(conversation)?.kind != ConversationKind::Channel {
            return Err(Refusal::NotAChannel);
        }
        self.allow(actor, action::AGENT_MANAGE, &self.host.agent_ref(agent))?;
        let seat = self.host.conversation_ref(conversation);
        self.revoke(agent, &[role::AGENT_SEAT, role::AGENT_UPLOADER], &seat);
        Ok(Reply::Done)
    }
}
