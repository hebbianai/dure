//! Which native Agents' Hosts the Host pass found dead, for the idle scan.
//!
//! While an idle policy is set, the idle scan's reader of the Host pass
//! ([`crate::host_pass`]) asks for every open native terminal Agent. A
//! complete pass then tells which exact Host generations Hmux reported dead.
//! A Host Hmux could not probe in time, or a batch that failed, proves
//! nothing. The scan inspects a dead generation exactly once. After that it
//! answers the Agent from that inspection for as long as each pass, every
//! 15 s, still finds it dead. A Host that answers again, or that Hmux can't
//! tell about, is inspected at the next page turn.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use dure_app::{AgentCheckpointBindingAuthorityV1, AgentIdV1};
use dure_app_sqlite::NativeTerminalAgentV1;
use tokio::time::{Duration, Instant};

use crate::ServiceState;
use crate::host_pass::{HostReader, HostReading, PASS_INTERVAL};

/// How long a complete pass vouches for what it could not read.
const VOUCHES_FOR: Duration = Duration::from_secs(PASS_INTERVAL.as_secs() * 3);

/// What the idle scan and its reader of the Host pass share.
#[derive(Default)]
pub(crate) struct UnreadHosts {
    /// Whether an idle policy is set, as the scan last read it.
    reads: AtomicBool,
    last: Mutex<Option<Unread>>,
}

/// The exact Host generations Hmux reported dead in one complete pass, and
/// when the pass ended.
struct Unread {
    hosts: BTreeMap<AgentIdV1, AgentCheckpointBindingAuthorityV1>,
    at: Instant,
}

impl UnreadHosts {
    fn last(&self) -> MutexGuard<'_, Option<Unread>> {
        self.last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The scan reads the Hosts while an idle policy is set.
    pub(crate) fn read_while(&self, policy_set: bool) {
        self.reads.store(policy_set, Ordering::Release);
        if !policy_set {
            *self.last() = None;
        }
    }

    /// Whether a recent complete pass found this exact Host generation dead.
    pub(crate) fn unread(
        &self,
        agent_id: &AgentIdV1,
        authority: &AgentCheckpointBindingAuthorityV1,
    ) -> bool {
        self.last().as_ref().is_some_and(|last| {
            last.at.elapsed() < VOUCHES_FOR && last.hosts.get(agent_id) == Some(authority)
        })
    }

    pub(crate) fn reader(self: &Arc<Self>) -> UnreadHostReader {
        UnreadHostReader {
            hosts: Arc::clone(self),
            listed: BTreeMap::new(),
            gone: BTreeSet::new(),
        }
    }

    fn reads(&self) -> bool {
        self.reads.load(Ordering::Acquire)
    }
}

/// The idle scan's reader of the Host pass.
pub(crate) struct UnreadHostReader {
    hosts: Arc<UnreadHosts>,
    /// The Agents this pass probes for the scan, by the generation probed.
    listed: BTreeMap<AgentIdV1, AgentCheckpointBindingAuthorityV1>,
    /// The Agents whose Host this pass found dead.
    gone: BTreeSet<AgentIdV1>,
}

impl HostReader for UnreadHostReader {
    /// Every open native terminal Agent can hibernate.
    fn widens(&mut self, _: &ServiceState) -> bool {
        self.hosts.reads()
    }

    fn wants(
        &mut self,
        _: &ServiceState,
        agent: &NativeTerminalAgentV1,
        authority: Option<&AgentCheckpointBindingAuthorityV1>,
    ) -> bool {
        let Some(authority) = authority.filter(|_| self.hosts.reads()) else {
            return false;
        };
        self.listed
            .insert(agent.agent_id.clone(), authority.clone());
        true
    }

    /// A Host that answers is no news: only a dead one is kept.
    fn read(&mut self, _: &ServiceState, _: &HostReading) {}

    fn gone(&mut self, _: &ServiceState, agent_id: &AgentIdV1) {
        self.gone.insert(agent_id.clone());
    }

    fn finish(&mut self, complete: bool) {
        let mut listed = std::mem::take(&mut self.listed);
        let gone = std::mem::take(&mut self.gone);
        if complete && self.hosts.reads() {
            listed.retain(|agent_id, _| gone.contains(agent_id));
            *self.hosts.last() = Some(Unread {
                hosts: listed,
                at: Instant::now(),
            });
        }
    }
}

#[cfg(test)]
mod tests;
