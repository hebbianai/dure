//! One backend's home role, held in memory.

use std::collections::{BTreeMap, BTreeSet};

use crate::home::{AgentSettings, HomeAgent, HomeChange, HomeFacts, Origin, Turn};
use crate::host::Deliver;
use crate::id::{AgentRef, DeliveryId, HomeId, OrgId, PrincipalId};

#[derive(Clone, Debug)]
pub struct MemoryHome {
    id: HomeId,
    agents: BTreeMap<AgentRef, HomeAgent>,
    settings: BTreeMap<AgentRef, AgentSettings>,
    /// The owner's own principal in each organization this backend joined,
    /// and whether this backend is that organization's host.
    me: BTreeMap<OrgId, (PrincipalId, bool)>,
    principals: BTreeMap<AgentRef, PrincipalId>,
    turns: BTreeMap<AgentRef, Turn>,
    held: BTreeMap<AgentRef, Vec<Deliver>>,
    seen: BTreeSet<DeliveryId>,
}

impl MemoryHome {
    pub fn new(id: HomeId) -> Self {
        Self {
            id,
            agents: BTreeMap::new(),
            settings: BTreeMap::new(),
            me: BTreeMap::new(),
            principals: BTreeMap::new(),
            turns: BTreeMap::new(),
            held: BTreeMap::new(),
            seen: BTreeSet::new(),
        }
    }

    pub fn id(&self) -> &HomeId {
        &self.id
    }

    /// What the backend's own records say about an agent.
    pub fn set_agent(&mut self, agent: AgentRef, facts: HomeAgent) -> &mut Self {
        self.agents.insert(agent, facts);
        self
    }

    pub fn set_settings(&mut self, agent: AgentRef, settings: AgentSettings) -> &mut Self {
        self.settings.insert(agent, settings);
        self
    }

    /// Records that this backend joined `organization` as `me`, and hosts
    /// it itself.
    pub fn join(&mut self, organization: OrgId, me: PrincipalId) -> &mut Self {
        self.me.insert(organization, (me, true));
        self
    }

    /// Records that this backend joined an organization another backend
    /// hosts.
    pub fn join_remote(&mut self, organization: OrgId, me: PrincipalId) -> &mut Self {
        self.me.insert(organization, (me, false));
        self
    }

    /// Records the principal an agent was given in its organization.
    pub fn set_principal(&mut self, agent: AgentRef, principal: PrincipalId) -> &mut Self {
        self.principals.insert(agent, principal);
        self
    }

    pub fn apply(&mut self, changes: Vec<HomeChange>) {
        for change in changes {
            match change {
                HomeChange::SetTurn { agent, turn } => {
                    self.turns.insert(agent, turn);
                }
                HomeChange::Hold { agent, deliver } => {
                    self.held.entry(agent).or_default().push(deliver);
                }
                HomeChange::Release { agent, delivery } => {
                    if let Some(held) = self.held.get_mut(&agent) {
                        held.retain(|deliver| deliver.delivery.id != delivery);
                    }
                }
                HomeChange::Seen { delivery } => {
                    self.seen.insert(delivery);
                }
            }
        }
    }
}

impl HomeFacts for MemoryHome {
    fn agent(&self, agent: &AgentRef) -> Option<HomeAgent> {
        self.agents.get(agent).cloned()
    }

    fn settings(&self, agent: &AgentRef) -> AgentSettings {
        self.settings.get(agent).copied().unwrap_or_default()
    }

    fn me(&self, organization: &OrgId) -> Option<PrincipalId> {
        self.me.get(organization).map(|(me, _)| me.clone())
    }

    fn hosted_here(&self, organization: &OrgId) -> bool {
        self.me
            .get(organization)
            .is_some_and(|(_, hosted_here)| *hosted_here)
    }

    fn principal_of(&self, agent: &AgentRef) -> Option<PrincipalId> {
        self.principals.get(agent).cloned()
    }

    fn turn(&self, agent: &AgentRef) -> Turn {
        self.turns.get(agent).cloned().unwrap_or(Turn::Idle {
            last: Origin::Direct,
        })
    }

    fn held(&self, agent: &AgentRef) -> Vec<Deliver> {
        self.held.get(agent).cloned().unwrap_or_default()
    }

    fn seen(&self, delivery: &DeliveryId) -> bool {
        self.seen.contains(delivery)
    }
}
