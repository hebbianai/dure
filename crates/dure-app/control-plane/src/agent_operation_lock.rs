use std::collections::HashMap;
use std::panic::Location;
use std::sync::{Arc, Mutex as RegistryMutex, Weak};

use dure_app::AgentIdV1;
use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio::time::Instant;

use crate::request_execution::{Pending, during};

/// Serializes mutations of one logical Agent without blocking unrelated
/// Agents. Weak entries disappear on the next acquisition after their last
/// operation completes, so the registry does not retain historical Agent IDs.
#[derive(Clone, Default)]
pub(crate) struct AgentOperationLocks {
    entries: Arc<RegistryMutex<HashMap<String, Weak<Operation>>>>,
}

#[derive(Debug, Default)]
struct Operation {
    lock: Arc<Mutex<()>>,
    holder: RegistryMutex<Option<Holder>>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Holder {
    pub(super) site: &'static Location<'static>,
    pub(super) since: Instant,
}

#[derive(Debug)]
pub(crate) struct AgentGuard {
    _lock: OwnedMutexGuard<()>,
    operation: Arc<Operation>,
}

impl Drop for AgentGuard {
    fn drop(&mut self) {
        // Clear before unlocking, so we cannot erase the next holder.
        *self.operation.holder() = None;
    }
}

impl Operation {
    fn holder(&self) -> std::sync::MutexGuard<'_, Option<Holder>> {
        self.holder
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn taken(
        self: Arc<Self>,
        lock: OwnedMutexGuard<()>,
        site: &'static Location<'static>,
    ) -> AgentGuard {
        *self.holder() = Some(Holder {
            site,
            since: Instant::now(),
        });
        AgentGuard {
            _lock: lock,
            operation: self,
        }
    }

    async fn acquire(self: Arc<Self>, site: &'static Location<'static>) -> AgentGuard {
        let lock = Arc::clone(&self.lock).lock_owned().await;
        self.taken(lock, site)
    }
}

/// A queued inspection can see several holders. Look only at the one still
/// blocking it at the deadline. A cancelled request keeps no Agent busy.
#[derive(Debug)]
pub(super) struct AgentWait {
    pub(super) agent: AgentIdV1,
    operation: Weak<Operation>,
}

impl AgentWait {
    pub(super) fn holder(&self) -> Option<Holder> {
        *self.operation.upgrade()?.holder()
    }
}

impl AgentOperationLocks {
    #[track_caller]
    pub(crate) fn acquire(&self, agent_id: &AgentIdV1) -> impl Future<Output = AgentGuard> {
        let site = Location::caller();
        async move { self.operation(agent_id).acquire(site).await }
    }

    #[track_caller]
    pub(crate) fn for_inspection(&self, agent_id: &AgentIdV1) -> impl Future<Output = AgentGuard> {
        let site = Location::caller();
        async move {
            let operation = self.operation(agent_id);
            let wait = AgentWait {
                agent: agent_id.clone(),
                operation: Arc::downgrade(&operation),
            };
            during(Pending::AgentLock(wait), operation.acquire(site)).await
        }
    }

    /// The Agent's lock, or none while another operation holds it.
    #[track_caller]
    pub(crate) fn try_acquire(&self, agent_id: &AgentIdV1) -> Option<AgentGuard> {
        let operation = self.operation(agent_id);
        let lock = Arc::clone(&operation.lock).try_lock_owned().ok()?;
        Some(operation.taken(lock, Location::caller()))
    }

    /// Whether an operation holds the Agent's lock or waits for it. It takes no
    /// lock itself, so it never makes the Agent look busy to another reader.
    pub(crate) fn in_use(&self, agent_id: &AgentIdV1) -> bool {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(agent_id.as_str())
            .is_some_and(|operation| operation.strong_count() > 0)
    }

    fn operation(&self, agent_id: &AgentIdV1) -> Arc<Operation> {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        entries.retain(|_, operation| operation.strong_count() > 0);
        if let Some(operation) = entries.get(agent_id.as_str()).and_then(Weak::upgrade) {
            operation
        } else {
            let operation = Arc::new(Operation::default());
            entries.insert(agent_id.as_str().into(), Arc::downgrade(&operation));
            operation
        }
    }

    #[track_caller]
    pub(crate) fn acquire_all(
        &self,
        mut agent_ids: Vec<AgentIdV1>,
    ) -> impl Future<Output = Vec<AgentGuard>> {
        let site = Location::caller();
        async move {
            agent_ids.sort();
            agent_ids.dedup();
            let mut guards = Vec::with_capacity(agent_ids.len());
            for agent_id in &agent_ids {
                guards.push(self.operation(agent_id).acquire(site).await);
            }
            guards
        }
    }
}
