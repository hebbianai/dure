//! The link between a home and a host, in one process.
//!
//! A home acts on an organization only by sending its host commands, and
//! hears from it only through what the host delivers. Over a network the
//! same two directions travel a transport; here they are function calls,
//! and nothing else passes between the two stores.

use super::{MemoryHome, MemoryHost};
use crate::home::{HomeRefusal, InboxItem, Receipt, act, receive};
use crate::host::{Caller, Command, Refusal, Reply, Settlement};
use crate::id::{AgentRef, PrincipalId};
use crate::policy::{Context, Policy};

/// One person's backend linked to one organization's host.
pub struct Link<'a> {
    pub policy: &'a Policy,
    pub host: &'a mut MemoryHost,
    pub home: &'a mut MemoryHome,
    /// The backend's person, as the organization knows them. A link proves
    /// its person and nothing more: it is never attested.
    pub person: PrincipalId,
}

/// Why a command did not go through: stopped at home, or refused by the
/// host.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LinkRefusal {
    Home(HomeRefusal),
    Host(Refusal),
}

impl Link<'_> {
    fn caller(&self, now_ms: i64) -> Caller {
        Caller {
            principal: self.person.clone(),
            device: None,
            acting: None,
            context: Context {
                now_ms,
                attested: false,
            },
        }
    }

    /// Sends a command of one of the backend's agents. The home says who the
    /// agent is working for and which agents manage it; the agent does not.
    pub fn as_agent(
        &mut self,
        agent: &AgentRef,
        command: &Command,
        now_ms: i64,
    ) -> Result<Reply, LinkRefusal> {
        let acting =
            act(&*self.home, agent, self.host.organization()).map_err(LinkRefusal::Home)?;
        let caller = Caller {
            acting: Some(acting),
            ..self.caller(now_ms)
        };
        self.host
            .run(self.policy, &caller, command)
            .map_err(LinkRefusal::Host)
    }

    /// Carries every delivery waiting for this backend to its home, and the
    /// home's answer back. Returns what reached an agent's inbox now.
    pub fn deliver(&mut self, now_ms: i64) -> Vec<InboxItem> {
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
                    Settlement::Taken
                }
                Receipt::Duplicate => Settlement::Taken,
                Receipt::Refused(_) => Settlement::Refused,
            };
            let settle = Command::Settle {
                delivery: deliver.delivery.id.clone(),
                settlement,
            };
            // A settlement the host refuses leaves the delivery pending, and
            // it is carried again next time.
            let _ = self.host.run(self.policy, &self.caller(now_ms), &settle);
        }
        inbox
    }
}
