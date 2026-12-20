//! Agents in an organization: making one known, and seating it.

use super::decide::Draft;
use super::{Change, Refusal, Reply};
use crate::conversation::ConversationKind;
use crate::id::{AgentRef, HomeId, PrincipalId, PrincipalKind, ResourceId};
use crate::names::{action, role};
use crate::policy::{Actor, DenyReason, MAX_MANAGERS};
use crate::principal::{PrincipalFacts, Standing};
use crate::resource::ResourceRef;

impl Draft<'_> {
    /// Makes an agent of the caller's own backend known here, with the
    /// agents that manage it, so it is never without its ceiling. The
    /// backend is the one the transport proved: nobody registers an agent
    /// onto someone else's.
    pub(super) fn register_agent(
        &mut self,
        agent: &AgentRef,
        managers: &[PrincipalId],
    ) -> Result<Reply, Refusal> {
        let person = self.caller.person();
        let home = self.caller.home.as_ref().ok_or(Refusal::NoHome)?;
        self.allow(
            &person,
            action::AGENT_REGISTER,
            &self.host.organization_ref(),
        )?;
        // One agent stands once, standing or not: a removed one is found
        // again, not made anew. One that is someone else's here, such as
        // their principal's before they were let in again, is not the
        // caller's to register.
        let principal = match self.host.facts.agent_principal(home, agent) {
            Some(principal)
                if self.host.owner_of(&principal).as_ref() == Some(&person.principal) =>
            {
                principal
            }
            Some(_) => return Err(Refusal::Denied(DenyReason::Reserved)),
            None => self.add_agent(&person.principal, home, agent)?,
        };
        self.put_managers(&principal, Some(&person.principal), managers)?;
        Ok(Reply::Agent { principal })
    }

    fn add_agent(
        &mut self,
        owner: &PrincipalId,
        home: &HomeId,
        agent: &AgentRef,
    ) -> Result<PrincipalId, Refusal> {
        let principal = self.ids.principal();
        self.changes.push(Change::AddAgent {
            id: principal.clone(),
            facts: PrincipalFacts {
                scope: self.host.scope(),
                kind: PrincipalKind::known(PrincipalKind::AGENT),
                standing: Standing::Active,
                owner: Some(owner.clone()),
                expires_at_ms: None,
            },
            home: home.clone(),
            agent: agent.clone(),
        });
        self.grant_to(owner, role::AGENT_OWNER, &self.host.agent_ref(&principal))?;
        Ok(principal)
    }

    /// Records the agents that manage an agent, as its own backend reads
    /// them now.
    pub(super) fn set_managers(
        &mut self,
        agent: &PrincipalId,
        managers: &[PrincipalId],
    ) -> Result<Reply, Refusal> {
        self.host.represents(self.caller, agent)?;
        let owner = self.host.owner_of(agent);
        self.put_managers(agent, owner.as_ref(), managers)?;
        Ok(Reply::Done)
    }

    /// Checks a chain and drafts it, when it differs from the one held.
    /// Each manager is another agent of the same owner, named once.
    fn put_managers(
        &mut self,
        agent: &PrincipalId,
        owner: Option<&PrincipalId>,
        managers: &[PrincipalId],
    ) -> Result<(), Refusal> {
        if managers.len() > MAX_MANAGERS {
            return Err(Refusal::TooManyManagers);
        }
        for (index, manager) in managers.iter().enumerate() {
            let facts = self
                .host
                .facts
                .principal(manager)
                .ok_or(Refusal::UnknownPrincipal)?;
            let own_agent = facts.kind.is(PrincipalKind::AGENT) && facts.owner.as_ref() == owner;
            if !own_agent || manager == agent || managers[..index].contains(manager) {
                return Err(Refusal::NotAManager);
            }
        }
        if self.host.facts.managers(agent) != managers {
            let change = Change::SetManagers {
                agent: agent.clone(),
                managers: managers.to_vec(),
            };
            self.changes.push(change);
        }
        Ok(())
    }

    pub(super) fn seat_agent(
        &mut self,
        actor: &Actor,
        conversation: &ResourceId,
        agent: &PrincipalId,
        with_managers: bool,
    ) -> Result<Reply, Refusal> {
        let found = self.conversation_for(actor, action::AGENT_SEAT_ADD, conversation)?;
        // A direct conversation has its two parties and nobody else.
        if found.kind != ConversationKind::Channel {
            return Err(Refusal::NotAChannel);
        }
        let seat = self.host.conversation_ref(conversation);
        self.seat_under_managers(actor, agent, &seat, with_managers)?;
        Ok(Reply::Done)
    }

    /// Seats an agent beside every agent that manages it: those already
    /// seated stay, and the others are seated too when `with_managers`.
    pub(super) fn seat_under_managers(
        &mut self,
        actor: &Actor,
        agent: &PrincipalId,
        seat: &ResourceRef,
        with_managers: bool,
    ) -> Result<(), Refusal> {
        // Asked of the agent before its chain is looked at: whoever may
        // not seat it learns nothing of who manages it.
        self.allow(actor, action::AGENT_MANAGE, &self.host.agent_ref(agent))?;
        // Managers first, so the one they manage is seated beside them.
        for manager in self.host.facts.managers(agent) {
            if self.holds(&manager, role::AGENT_SEAT, seat) {
                continue;
            }
            if !with_managers {
                return Err(Refusal::ManagerNotSeated);
            }
            self.allow(actor, action::AGENT_MANAGE, &self.host.agent_ref(&manager))?;
            self.grant_to(&manager, role::AGENT_SEAT, seat)?;
        }
        if !self.holds(agent, role::AGENT_SEAT, seat) {
            self.grant_to(agent, role::AGENT_SEAT, seat)?;
        }
        Ok(())
    }

    pub(super) fn unseat_agent(
        &mut self,
        actor: &Actor,
        conversation: &ResourceId,
        agent: &PrincipalId,
    ) -> Result<Reply, Refusal> {
        self.allow(actor, action::AGENT_MANAGE, &self.host.agent_ref(agent))?;
        let seat = self.host.conversation_ref(conversation);
        // Where the agent has no seat there is nothing to take, and nothing
        // is said of the place: not that it exists, nor what it is. A seat
        // that ran out is taken too, with what stands beside it.
        let gives = [role::AGENT_SEAT, role::AGENT_UPLOADER].map(role::of);
        let rows = self.host.facts.own_rows(agent, &seat);
        if !rows.iter().any(|row| gives.contains(&row.role)) {
            return Ok(Reply::Done);
        }
        // A direct conversation keeps its two parties.
        if self.conversation(conversation)?.kind != ConversationKind::Channel {
            return Err(Refusal::NotAChannel);
        }
        self.revoke(agent, &[role::AGENT_SEAT, role::AGENT_UPLOADER], &seat);
        Ok(Reply::Done)
    }
}
