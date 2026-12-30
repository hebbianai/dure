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
    AgentSpawnJournalStateV1, AgentSpawnJournalStore, AgentSpawnParentClientV1,
    AgentSpawnPreviewRequestV1, OperationIdV1,
};

use crate::agent_final_response::AgentInterface;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from, read_unwaited};
use crate::agent_spawn_parents::session_lead;
use crate::child_result_delivery::ChildParent;
use crate::hmux_session_inspection::{AgentRuntimeLifecycle, HmuxSessionInspection};
use crate::host_pass::HostAbsences;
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
    /// Whether the child's first prompt had failed when its Run was learned.
    pub(crate) prompt_failed: bool,
    pub(crate) held_epoch: Option<String>,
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

/// A delivery pass takes one snapshot, including overrides made before
/// this backend started. Never consult listing choices to route a notice.
#[derive(PartialEq, Eq)]
pub(crate) struct NoticeParents(BTreeMap<AgentIdV1, AgentIdV1>);

impl NoticeParents {
    /// A periodic warning never queues behind a move. If its snapshot
    /// changed while inspecting hosts, the next pass rebuilds the recipients.
    pub(crate) async fn try_delivery<'a>(
        &self,
        state: &'a ServiceState,
    ) -> Option<tokio::sync::RwLockReadGuard<'a, ()>> {
        let guard = state.agent_manager_lock.try_read().ok()?;
        (Self::read(&state.store).await.ok()?.eq(self)).then_some(guard)
    }

    pub(crate) async fn read(
        store: &dure_app_sqlite::SqliteDomainStore,
    ) -> Result<Self, BackendDispatchError> {
        store
            .notice_parents()
            .await
            .map(Self)
            .map_err(|_| BackendDispatchError::from("agent_manager_unavailable"))
    }

    pub(crate) fn moved(&self, child: &AgentIdV1) -> Option<&AgentIdV1> {
        self.0.get(child)
    }

    pub(crate) fn current(&self, child: &AgentIdV1, recorded: &LinkedParent) -> LinkedParent {
        match self.moved(child) {
            Some(id) => LinkedParent::Here(ChildParent::Agent {
                agent_id: id.clone(),
                session: None,
            }),
            None => recorded.clone(),
        }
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
    /// The Runs whose parent has nothing more to hear for now, as the last
    /// pass of the child-result delivery found them.
    settled: Option<BTreeSet<OperationIdV1>>,
    first_retry: Option<tokio::time::Instant>,
    /// Last scanned `(count, max_updated_at_ms)` of launched spawn receipts.
    watermark: Option<(i64, i64)>,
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
        let watermark = state
            .store
            .launched_agent_spawn_watermark()
            .await
            .map_err(unavailable)?;
        if self.known().watermark == Some(watermark) {
            return Ok(());
        }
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
                            prompt_failed: receipt.state != AgentSpawnJournalStateV1::Succeeded,
                            held_epoch: crate::agent_spawn_apply::session_holding_prompt(&receipt)
                                .map(|session| session.terminal_epoch),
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
        self.known().watermark = Some(watermark);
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

    /// Keeps which Runs' parents have nothing more to hear for now.
    pub(crate) fn record_settled(&self, settled: BTreeSet<OperationIdV1>) {
        self.known().settled = Some(settled);
    }

    pub(crate) fn awaiting_first_delivery_pass(&self) -> bool {
        let mut known = self.known();
        let first = *known
            .first_retry
            .get_or_insert_with(tokio::time::Instant::now);
        known.settled.is_none() && first.elapsed().as_secs() < 60
    }

    /// Whether the Run's parent has nothing more to hear for now: its child
    /// works on nothing, and the parent was told of the last thing it did or
    /// asked not to be. No for a Run the delivery hasn't looked at yet.
    pub(crate) fn is_settled(&self, operation_id: &OperationIdV1) -> bool {
        self.known()
            .settled
            .as_ref()
            .is_some_and(|runs| runs.contains(operation_id))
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
    /// Never run by this backend.
    Gone,
    /// Launching, closing or between runtimes, or a terminal that may be
    /// restarting.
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
    let (observed, busy) = read_unwaited(state, agent_id).await?;
    Ok(observed_child(observed, busy))
}

pub(crate) fn observed_child(observed: AgentRuntimeObservedV1, busy: bool) -> ChildRuntime {
    match observed {
        AgentRuntimeObservedV1::Closed { close, .. }
            if close.state == AgentRuntimeCloseStateV1::Stopped =>
        {
            ChildRuntime::Stopped {
                operation_id: close.intent.operation_id.clone(),
                interface: AgentInterface::of(&close.intent.source_authority),
            }
        }
        AgentRuntimeObservedV1::Unmanaged if !busy => ChildRuntime::Gone,
        AgentRuntimeObservedV1::Stable {
            selection,
            authority,
        } => match *authority {
            AgentRuntimeBindingAuthorityV1::NativeCli { .. } if busy => ChildRuntime::Changing,
            AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
                ChildRuntime::Terminal(selection, authority)
            }
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
                ChildRuntime::Chat(binding)
            }
        },
        AgentRuntimeObservedV1::Unmanaged
        | AgentRuntimeObservedV1::Closed { .. }
        | AgentRuntimeObservedV1::Transitioning { .. } => ChildRuntime::Changing,
    }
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
/// removed, its exact Host generation archived as gone (`not_found` or
/// `exited`, #2180), or its terminal exited by its Host's word. `terminal` is
/// the Host's inspection of a terminal child; without it (and without a
/// current absence for that generation) a terminal child still runs.
pub(crate) fn child_ended(
    runtime: &ChildRuntime,
    terminal: Option<&HmuxSessionInspection>,
    absences: &HostAbsences,
) -> bool {
    match runtime {
        ChildRuntime::Stopped { .. } | ChildRuntime::Gone => true,
        ChildRuntime::Terminal(_, authority) => {
            absences.archives(authority) || terminal.is_some_and(terminal_exited)
        }
        ChildRuntime::Chat(_) | ChildRuntime::Changing => false,
    }
}

/// Whether an Agent that `agent_id` started may yet report to it. One that
/// rests reported before. An error when the records can't say.
pub(crate) async fn waits_for_a_child(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<bool, BackendDispatchError> {
    state.run_links.refresh(state).await?;
    let parents = NoticeParents::read(&state.store).await?;
    for run in state.run_links.since(0).0 {
        if state.run_links.is_settled(&run.operation_id) {
            continue;
        }
        let started_here = match &parents.current(&run.agent_id, &run.parent) {
            LinkedParent::Here(ChildParent::Agent { agent_id: lead, .. }) => lead == agent_id,
            LinkedParent::Here(ChildParent::Session(session)) => {
                session_lead(&state.store, session, &run.agent_id)
                    .await?
                    .as_ref()
                    == Some(agent_id)
            }
            LinkedParent::Client(_) => false,
        };
        if !started_here {
            continue;
        }
        let rests = matches!(
            read_from(&state.store, &run.agent_id).await,
            Ok(AgentRuntimeObservedV1::Transitioning { transition, source_close: None })
                if transition.is_dormant()
        );
        if !rests {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use dure_app::{
        AGENT_CHECKPOINT_SCHEMA_VERSION_V1, AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
        AgentExecutionProfileV1, AgentInteractionProfileV1, AgentRuntimeSelectionV1, ProviderIdV1,
        ProviderPermissionModeV1, RuntimeKindIdV1, SessionBindingRecordV1,
    };

    use super::*;

    fn terminal_runtime(
        binding_generation: i64,
        terminal_epoch: &str,
    ) -> (ChildRuntime, AgentCheckpointBindingAuthorityV1) {
        let agent_id = AgentIdV1::new("agent-child-1").unwrap();
        let selection = AgentRuntimeSelectionV1 {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            agent_id: agent_id.clone(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 1,
        };
        let authority = AgentCheckpointBindingAuthorityV1 {
            schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
            binding: SessionBindingRecordV1 {
                agent_id,
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                session_id: "session-1".into(),
                provider_conversation_id: None,
                credential_reference_id: None,
                binding_generation,
                bound_at_ms: 1,
            },
            runtime_workspace_id: "workspace-1".into(),
            runner_principal: "runner-1".into(),
            runner_instance: "instance-1".into(),
            channel_epoch: "1".into(),
            host_instance_id: "host-1".into(),
            terminal_epoch: terminal_epoch.into(),
            updated_at_ms: 1,
        };
        (
            ChildRuntime::Terminal(Box::new(selection), authority.clone()),
            authority,
        )
    }

    #[test]
    fn an_archived_host_absence_counts_as_child_ended_until_resumed_on_a_new_generation() {
        let absences = HostAbsences::default();
        let (first_runtime, first_authority) = terminal_runtime(1, "terminal-1");
        assert!(!child_ended(&first_runtime, None, &absences));

        absences.record(&first_authority);
        assert!(child_ended(&first_runtime, None, &absences));

        let (resumed_runtime, _) = terminal_runtime(2, "terminal-2");
        assert!(!child_ended(&resumed_runtime, None, &absences));
    }
}
