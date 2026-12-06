//! Agents in an organization: making one known, and seating it.

use super::decide::Draft;
use super::{Change, Refusal, Reply};
use crate::id::{AgentRef, HomeId, PrincipalId, PrincipalKind, ResourceId};
use crate::names::{action, role};
use crate::policy::{Actor, MAX_MANAGERS};
use crate::principal::{PrincipalFacts, Standing};
use crate::resource::ResourceRef;

impl Draft<'_> {
    pub(super) fn register_agent(
        &mut self,
        actor: &Actor,
        home: &HomeId,
        agent: &AgentRef,
    ) -> Result<Reply, Refusal> {
        self.allow(actor, action::AGENT_REGISTER, &self.host.organization_ref())?;
        if let Some(principal) = self
            .host
            .facts
            .agent_principal(&actor.principal, home, agent)
        {
            return Ok(Reply::Agent { principal });
        }
        let principal = self.ids.principal();
        self.changes.push(Change::AddAgent {
            id: principal.clone(),
            facts: PrincipalFacts {
                scope: self.host.scope(),
                kind: PrincipalKind::known(PrincipalKind::AGENT),
                standing: Standing::Active,
                owner: Some(actor.principal.clone()),
                expires_at_ms: None,
            },
            home: home.clone(),
            agent: agent.clone(),
        });
        self.grant_to(
            &actor.principal,
            role::AGENT_OWNER,
            &self.host.agent_ref(&principal),
        )?;
        Ok(Reply::Agent { principal })
    }

    pub(super) fn seat_agent(
        &mut self,
        actor: &Actor,
        conversation: &ResourceId,
        agent: &PrincipalId,
        managers: &[PrincipalId],
        with_managers: bool,
    ) -> Result<Reply, Refusal> {
        self.conversation(conversation)?;
        if managers.len() > MAX_MANAGERS {
            return Err(Refusal::TooManyManagers);
        }
        let seat = self.host.conversation_ref(conversation);
        self.allow(actor, action::AGENT_SEAT_ADD, &seat)?;
        // Managers first, so the one they manage is seated beside them.
        for manager in managers {
            if self.holds(manager, role::AGENT_SEAT, &seat) {
                continue;
            }
            if !with_managers {
                return Err(Refusal::ManagerNotSeated);
            }
            self.seat(actor, manager, &seat)?;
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
        self.conversation(conversation)?;
        self.allow(actor, action::AGENT_MANAGE, &self.host.agent_ref(agent))?;
        let seat = self.host.conversation_ref(conversation);
        self.revoke(agent, &[role::AGENT_SEAT, role::AGENT_UPLOADER], &seat);
        Ok(Reply::Done)
    }
}
