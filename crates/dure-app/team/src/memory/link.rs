//! The link between a home and a host, in one process.
//!
//! A home acts on an organization only by sending its host commands and
//! queries, and hears from it only through what the host delivers. Over a
//! network the same two directions travel a transport; here they are
//! function calls, and nothing else passes between the two stores.

use super::{MemoryHome, MemoryHost};
use crate::home::{
    HomeRefusal, InboxItem, Moved, Receipt, act, chain, for_person, outgoing, receive,
};
use crate::host::{Answer, Caller, Command, Query, Refusal, Reply, Settlement};
use crate::id::{AgentRef, PrincipalId};
use crate::policy::{Attested, Context, Policy};

/// One person's backend linked to one organization's host.
pub struct Link<'a> {
    pub policy: &'a Policy,
    pub host: &'a mut MemoryHost,
    pub home: &'a mut MemoryHome,
    /// The backend's person, as the organization knows them. A link proves
    /// its person and its backend. Only what the person asks themselves can
    /// be confirmed ([`Link::as_person`]).
    pub person: PrincipalId,
}

/// Why something did not go through: stopped at home, or refused by the
/// host.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LinkRefusal {
    Home(HomeRefusal),
    Host(Refusal),
}

impl Link<'_> {
    /// The caller this link proves: its person, on its backend.
    fn caller(&self, now_ms: i64) -> Caller {
        Caller {
            principal: self.person.clone(),
            device: None,
            home: Some(self.home.id().clone()),
            acting: None,
            context: Context {
                now_ms,
                attested: Attested::No,
            },
        }
    }

    /// The caller for one of the backend's agents. The home says which
    /// agent it is and which delivery its turn started with; the agent
    /// says neither.
    fn agent_caller(&self, agent: &AgentRef, now_ms: i64) -> Result<Caller, LinkRefusal> {
        let acting =
            act(&*self.home, agent, self.host.organization()).map_err(LinkRefusal::Home)?;
        Ok(Caller {
            acting: Some(acting),
            ..self.caller(now_ms)
        })
    }

    /// Sends a person's command through their backend. A backend proves its
    /// person and itself, and never that they confirmed something: that is
    /// their device's to prove, on its own connection. What the backend
    /// knows of its own agents is filled in from its own records
    /// ([`for_person`]).
    pub fn as_person(&mut self, command: &Command, now_ms: i64) -> Result<Reply, LinkRefusal> {
        let organization = self.host.organization().clone();
        let commands =
            for_person(&*self.home, &organization, command).map_err(LinkRefusal::Home)?;
        let caller = self.caller(now_ms);
        let mut reply = Reply::Done;
        for command in &commands {
            reply = self
                .host
                .run(self.policy, &caller, command)
                .map_err(LinkRefusal::Host)?;
        }
        Ok(reply)
    }

    /// Sends a command of one of the backend's agents.
    pub fn as_agent(
        &mut self,
        agent: &AgentRef,
        command: &Command,
        now_ms: i64,
    ) -> Result<Reply, LinkRefusal> {
        let caller = self.agent_caller(agent, now_ms)?;
        let command = outgoing(command).map_err(LinkRefusal::Home)?;
        self.host
            .run(self.policy, &caller, &command)
            .map_err(LinkRefusal::Host)
    }

    /// Asks a query for one of the backend's agents.
    pub fn ask_as_agent(
        &self,
        agent: &AgentRef,
        query: &Query,
        now_ms: i64,
    ) -> Result<Answer, LinkRefusal> {
        let caller = self.agent_caller(agent, now_ms)?;
        self.host
            .ask(self.policy, &caller, query)
            .map_err(LinkRefusal::Host)
    }

    /// Tells the host which agents manage `agent`, as the backend reads
    /// them now. A backend does this when an agent is registered and
    /// whenever a manager link changes.
    pub fn publish_chain(&mut self, agent: &AgentRef, now_ms: i64) -> Result<Reply, LinkRefusal> {
        let organization = self.host.organization().clone();
        let managers = chain(&*self.home, agent, &organization).map_err(LinkRefusal::Home)?;
        let principal = crate::home::HomeFacts::principal_of(&*self.home, agent)
            .ok_or(LinkRefusal::Home(HomeRefusal::NotRegistered))?;
        let command = Command::SetManagers {
            agent: principal,
            managers,
        };
        self.host
            .run(self.policy, &self.caller(now_ms), &command)
            .map_err(LinkRefusal::Host)
    }

    /// Carries every delivery waiting for this backend to its home, and the
    /// home's answer back. Returns what reached an agent's inbox now.
    pub fn deliver(&mut self, now_ms: i64) -> Vec<InboxItem> {
        let host = self.host.hosting(self.policy);
        self.home.refresh(
            self.host.organization(),
            |held| match crate::host::dispatch(&host, &held.delivery, now_ms) {
                crate::host::Dispatch::Send(current) => Some(current),
                crate::host::Dispatch::Cancel(_) => None,
            },
        );
        let mut inbox = Vec::new();
        let home = self.home.id().clone();
        for deliver in self.host.outgoing(self.policy, &home, now_ms) {
            let settlement = match receive(&*self.home, &deliver) {
                Receipt::Taken {
                    inbox: item,
                    changes,
                } => {
                    self.home.apply(changes);
                    inbox.push(*item);
                    Settlement::Taken
                }
                Receipt::Held { changes } => {
                    self.home.apply(changes);
                    Settlement::Held
                }
                // The host sends again what it has no word of. It is told
                // what is so now.
                Receipt::Duplicate { settlement } => settlement,
                Receipt::Refused(_) => Settlement::Refused,
            };
            let settle = Command::Settle {
                delivery: deliver.delivery.id.clone(),
                settlement,
            };
            // A settlement the host never hears leaves the delivery pending,
            // and it is carried again next time. One that the host withdrew
            // meanwhile is not: whatever carries settlements says this one
            // again until it is heard.
            let _ = self.host.run(self.policy, &self.caller(now_ms), &settle);
        }
        inbox
    }

    /// Tells the host what became of its deliveries that waited at this
    /// backend, once a turn's end or an agent's exit moved them: taken, or
    /// dropped. A backend does this each time it brings an agent's turn
    /// record in step.
    pub fn report(&mut self, moved: &Moved, now_ms: i64) {
        for settled in &moved.settled {
            if &settled.organization != self.host.organization() {
                continue;
            }
            let settle = Command::Settle {
                delivery: settled.delivery.clone(),
                settlement: settled.settlement,
            };
            // As with a first settlement: one the host refuses is not lost
            // to it, since the host still holds the delivery as it was.
            let _ = self.host.run(self.policy, &self.caller(now_ms), &settle);
        }
    }
}
