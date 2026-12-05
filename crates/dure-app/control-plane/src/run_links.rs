//! Each Run another Agent or Session started: its child Agent, its project,
//! who started it, and whether it has ended. Child-result delivery and the
//! low disk warning read this one map, and each Run's receipt is read once.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use dure_app::{AgentIdV1, AgentSpawnJournalStore, OperationIdV1};

use crate::child_result_delivery::ChildParent;
use crate::{BackendDispatchError, ServiceState};

const LISTING_PAGE: u32 = 256;
const MAX_LISTING_PAGES: usize = 16;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RunLink {
    pub(crate) operation_id: OperationIdV1,
    pub(crate) agent_id: AgentIdV1,
    pub(crate) name: String,
    pub(crate) project_id: String,
    pub(crate) parent: ChildParent,
    /// The child Agent exited or was stopped.
    pub(crate) ended: bool,
}

#[derive(Default)]
pub(crate) struct RunLinks {
    known: Mutex<Known>,
}

#[derive(Default)]
struct Known {
    /// In the order they were learned, so a reader can ask for what is new.
    links: Vec<RunLink>,
    index: BTreeMap<OperationIdV1, usize>,
    /// Listed Runs whose receipt names no parent.
    unlinked: BTreeSet<OperationIdV1>,
}

impl RunLinks {
    fn known(&self) -> std::sync::MutexGuard<'_, Known> {
        self.known
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Learns every parent-linked Run not yet known.
    pub(crate) async fn refresh(&self, state: &ServiceState) -> Result<(), BackendDispatchError> {
        let unavailable = |_| BackendDispatchError::from("run_links_unavailable");
        let mut after = None;
        for _ in 0..MAX_LISTING_PAGES {
            let page = state
                .store
                .parent_linked_agent_spawn_operations(after.as_ref(), LISTING_PAGE)
                .await
                .map_err(unavailable)?;
            for operation_id in &page {
                let seen = {
                    let known = self.known();
                    known.index.contains_key(operation_id) || known.unlinked.contains(operation_id)
                };
                if seen {
                    continue;
                }
                let Some(receipt) = state
                    .store
                    .agent_spawn_receipt(operation_id)
                    .await
                    .map_err(unavailable)?
                else {
                    continue;
                };
                let request = &receipt.plan.request;
                let mut known = self.known();
                match ChildParent::of(request) {
                    Some(parent) if !known.index.contains_key(operation_id) => {
                        let at = known.links.len();
                        known.index.insert(operation_id.clone(), at);
                        known.links.push(RunLink {
                            operation_id: operation_id.clone(),
                            agent_id: receipt.plan.agent_id.clone(),
                            name: request.agent_name.clone(),
                            project_id: request.project_id.as_str().to_owned(),
                            parent,
                            ended: false,
                        });
                    }
                    Some(_) => {}
                    None => {
                        known.unlinked.insert(operation_id.clone());
                    }
                }
            }
            if page.len() < LISTING_PAGE as usize {
                break;
            }
            after = page.last().cloned();
        }
        Ok(())
    }

    /// The Runs learned after the first `seen`, and how many are known now.
    pub(crate) fn since(&self, seen: usize) -> (Vec<RunLink>, usize) {
        let known = self.known();
        (
            known.links.get(seen..).unwrap_or_default().to_vec(),
            known.links.len(),
        )
    }

    pub(crate) fn mark_ended(&self, operation_id: &OperationIdV1) {
        let mut known = self.known();
        if let Some(&at) = known.index.get(operation_id) {
            known.links[at].ended = true;
        }
    }

    /// The Runs in these projects whose child has not been seen to end.
    pub(crate) fn unended_in(&self, project_ids: &BTreeSet<&str>) -> Vec<RunLink> {
        self.known()
            .links
            .iter()
            .filter(|link| !link.ended && project_ids.contains(link.project_id.as_str()))
            .cloned()
            .collect()
    }
}
