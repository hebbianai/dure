//! Each Run another Agent or Session started, here or on a computer that uses
//! this backend: its child Agent, its project and who started it, read once
//! from its receipt. Child-result delivery and the
//! low disk warning read this one map, and one definition of what its child
//! runs on now and whether it has ended ([`child_runtime`], [`child_ended`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use dure_app::{
    AgentCheckpointBindingAuthorityV1, AgentIdV1, AgentInteractionBindingV1,
    AgentRuntimeBindingAuthorityV1, AgentRuntimeCloseStateV1, AgentRuntimeSelectionV1,
    AgentSpawnJournalStore, AgentSpawnParentClientV1, AgentSpawnPreviewRequestV1, OperationIdV1,
};

use crate::agent_final_response::AgentInterface;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_locked};
use crate::child_result_delivery::ChildParent;
use crate::hmux_session_inspection::{AgentRuntimeLifecycle, HmuxSessionInspection};
use crate::{BackendDispatchError, ServiceState};

const LISTING_PAGE: u32 = 256;
const MAX_LISTING_PAGES: usize = 16;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RunLink {
    pub(crate) operation_id: OperationIdV1,
    pub(crate) agent_id: AgentIdV1,
    pub(crate) name: String,
    pub(crate) project_id: String,
    pub(crate) parent: LinkedParent,
    pub(crate) created_at_ms: i64,
    /// The runtime the child was last found to have ended on. A resume or
    /// rehost gives it a new runtime, so the answer no longer applies.
    pub(crate) ended_on: Option<String>,
}

/// Who started a Run: an Agent or Session here, which hears of its child in
/// its inbox, or an agent of a computer that uses this backend (#1799), which
/// hears through the client outbox, by that computer's leave.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum LinkedParent {
    Here(ChildParent),
    Client(AgentSpawnParentClientV1),
}

impl LinkedParent {
    /// A parent here first: a Run that records one reports to it.
    pub(crate) fn of(request: &AgentSpawnPreviewRequestV1) -> Option<Self> {
        ChildParent::of(request)
            .map(Self::Here)
            .or_else(|| request.parent_client.clone().map(Self::Client))
    }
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
                match LinkedParent::of(request) {
                    Some(parent) if !known.index.contains_key(operation_id) => {
                        let at = known.links.len();
                        known.index.insert(operation_id.clone(), at);
                        known.links.push(RunLink {
                            operation_id: operation_id.clone(),
                            agent_id: receipt.plan.agent_id.clone(),
                            name: request.agent_name.clone(),
                            project_id: request.project_id.as_str().to_owned(),
                            parent,
                            created_at_ms: receipt.created_at_ms,
                            ended_on: None,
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

    /// Keeps whether the Run's child ended, and on which runtime.
    pub(crate) fn record_end(&self, operation_id: &OperationIdV1, ended_on: Option<String>) {
        let mut known = self.known();
        if let Some(&at) = known.index.get(operation_id) {
            known.links[at].ended_on = ended_on;
        }
    }

    /// The Runs started in these projects.
    pub(crate) fn in_projects(&self, project_ids: &BTreeSet<&str>) -> Vec<RunLink> {
        self.known()
            .links
            .iter()
            .filter(|link| project_ids.contains(link.project_id.as_str()))
            .cloned()
            .collect()
    }
}

/// The runtime a Run's child runs on now, from its own records.
pub(crate) enum ChildRuntime {
    Terminal(
        Box<AgentRuntimeSelectionV1>,
        AgentCheckpointBindingAuthorityV1,
    ),
    Chat(AgentInteractionBindingV1),
    /// Stopped through Dure by this close; a resume opens a new runtime.
    Stopped {
        operation_id: OperationIdV1,
        interface: AgentInterface,
    },
    /// Removed, or never run by this backend.
    Gone,
    /// Closing, or between runtimes.
    Changing,
}

impl ChildRuntime {
    /// Names this runtime: a resume or rehost gives the child a new one.
    pub(crate) fn identity(&self) -> String {
        match self {
            Self::Terminal(_, authority) => format!(
                "terminal:{}:{}:{}",
                authority.runtime_workspace_id,
                authority.binding.session_id,
                authority.terminal_epoch
            ),
            Self::Chat(binding) => format!("chat:{:?}", binding.interaction_session_id),
            Self::Stopped { operation_id, .. } => format!("stopped:{}", operation_id.as_str()),
            Self::Gone => "gone".to_owned(),
            Self::Changing => "changing".to_owned(),
        }
    }
}

pub(crate) async fn child_runtime(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<ChildRuntime, BackendDispatchError> {
    let observed = {
        let _guard = state.agent_operations.acquire(agent_id).await;
        read_locked(state, agent_id).await?
    };
    Ok(match observed {
        AgentRuntimeObservedV1::Closed { close, .. }
            if close.state == AgentRuntimeCloseStateV1::Stopped =>
        {
            ChildRuntime::Stopped {
                operation_id: close.intent.operation_id.clone(),
                interface: AgentInterface::of(&close.intent.source_authority),
            }
        }
        AgentRuntimeObservedV1::Closed { owner, .. } if !owner.admits_successor() => {
            ChildRuntime::Gone
        }
        AgentRuntimeObservedV1::Unmanaged => ChildRuntime::Gone,
        AgentRuntimeObservedV1::Stable {
            selection,
            authority,
        } => match *authority {
            AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
                ChildRuntime::Terminal(selection, authority)
            }
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
                ChildRuntime::Chat(binding)
            }
        },
        AgentRuntimeObservedV1::Closed { .. } | AgentRuntimeObservedV1::Transitioning { .. } => {
            ChildRuntime::Changing
        }
    })
}

/// Whether a terminal child's Host says it exited.
pub(crate) fn terminal_exited(inspection: &HmuxSessionInspection) -> bool {
    inspection.is_exited_exact()
        || inspection
            .agent_runtime_state
            .as_ref()
            .is_some_and(|runtime| runtime.lifecycle == AgentRuntimeLifecycle::Exited)
}

/// Whether a Run's child has ended, from its own state: stopped through Dure,
/// removed, or its terminal exited by its Host's word. `terminal` is the
/// Host's inspection of a terminal child; without it a terminal child still
/// runs.
pub(crate) fn child_ended(
    runtime: &ChildRuntime,
    terminal: Option<&HmuxSessionInspection>,
) -> bool {
    match runtime {
        ChildRuntime::Stopped { .. } | ChildRuntime::Gone => true,
        ChildRuntime::Terminal(..) => terminal.is_some_and(terminal_exited),
        ChildRuntime::Chat(_) | ChildRuntime::Changing => false,
    }
}
