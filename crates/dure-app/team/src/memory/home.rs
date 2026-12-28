//! One backend's home role, held in memory.

use std::collections::{BTreeMap, BTreeSet};

use crate::home::{AgentSettings, Held, HomeAgent, HomeChange, HomeFacts, InboxRef, Origin, Turn};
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
    held: BTreeMap<AgentRef, Vec<Held>>,
    seen: BTreeSet<InboxRef>,
    dropped: BTreeSet<InboxRef>,
    /// Deliveries whose messages the host took back while they waited.
    withdrawn: BTreeSet<DeliveryId>,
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
            dropped: BTreeSet::new(),
            withdrawn: BTreeSet::new(),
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

    /// Records that the host took a delivery back: its message went. A home
    /// on the host's own backend reads this from the host's record.
    pub fn withdraw(&mut self, delivery: DeliveryId) -> &mut Self {
        self.withdrawn.insert(delivery);
        self
    }

    /// Refresh a held copy on the next contact with its host. A held copy
    /// keeps its place in line and its original sender and turn authority.
    pub(super) fn refresh(
        &mut self,
        organization: &OrgId,
        mut fetch: impl FnMut(&Deliver) -> Option<Deliver>,
    ) {
        for held in self.held.values_mut().flatten() {
            let Held::Team(item) = held else { continue };
            if &item.organization != organization {
                continue;
            }
            if let Some(current) = fetch(item) {
                if current.delivery.update.is_some() {
                    item.delivery.body = current.delivery.body;
                    item.delivery.update = current.delivery.update;
                }
            } else {
                item.delivery.body.clear();
                self.withdrawn.insert(item.delivery.id.clone());
            }
        }
    }

    fn let_go(&mut self, agent: &AgentRef, held: &InboxRef) {
        if let Some(waiting) = self.held.get_mut(agent) {
            waiting.retain(|item| &item.id() != held);
        }
    }

    pub fn apply(&mut self, changes: Vec<HomeChange>) {
        for change in changes {
            match change {
                HomeChange::SetTurn { agent, turn } => {
                    self.turns.insert(agent, turn);
                }
                HomeChange::Hold { agent, held } => {
                    self.held.entry(agent).or_default().push(held);
                }
                HomeChange::Release { agent, held } => self.let_go(&agent, &held),
                HomeChange::Drop { agent, held } => {
                    self.let_go(&agent, &held);
                    self.dropped.insert(held);
                }
                HomeChange::Seen(item) => {
                    self.seen.insert(item);
                }
                // A name is the backend's to show: no home rule reads it.
                HomeChange::Named { .. }
                | HomeChange::DeliveryNotices { .. }
                | HomeChange::SecretOffer { .. }
                | HomeChange::SecretDeadline { .. } => {}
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

    fn agent_of(&self, organization: &OrgId, principal: &PrincipalId) -> Option<AgentRef> {
        self.principals
            .iter()
            .find(|(agent, known)| {
                *known == principal
                    && self
                        .agents
                        .get(*agent)
                        .is_some_and(|facts| &facts.organization == organization)
            })
            .map(|(agent, _)| agent.clone())
    }

    fn turn(&self, agent: &AgentRef) -> Turn {
        self.turns.get(agent).cloned().unwrap_or(Turn::Idle {
            last: Origin::Direct,
        })
    }

    fn held(&self, agent: &AgentRef) -> Vec<Held> {
        self.held.get(agent).cloned().unwrap_or_default()
    }

    fn seen(&self, item: &InboxRef) -> bool {
        self.seen.contains(item)
    }

    fn dropped(&self, item: &InboxRef) -> bool {
        self.dropped.contains(item)
    }

    fn withdrawn(&self, deliver: &Deliver) -> bool {
        self.withdrawn.contains(&deliver.delivery.id)
    }
}
