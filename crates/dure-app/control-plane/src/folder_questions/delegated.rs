//! A delegated worker whose folder its provider doesn't trust waits for the same
//! question as any start (#3460). It has no Run: its row among the starts that
//! wait goes by the ID of its Dispatch, whose request the store keeps whole.

use dure_app::{
    AgentExecutionProfileV1, AgentIdV1, AgentNameInputV1, DelegateOnceReceiptV1,
    DelegateOnceRequestV1, DelegateOnceStartFailureRequestV1, DispatchIdV1, DomainStoreErrorV1,
    HeldAgentStartV1, OperationIdV1, WorkflowDispatchStateV1, WorkflowPromptDeliveryStateV1,
    WorkflowSessionLaunchRequestV1, WorkflowStore,
};
use hmux_client::ManagedCreateReconcileRequest;
use serde_json::{Value, json};
use std::path::Path;

use super::{DECLINED, Outcome, forget, held, whole_path};
use crate::agent_spawn_discard::unreadable;
use crate::agent_spawn_support::store_error;
use crate::asked_folders::AskedFolder;
use crate::managed_launch_left::{LaunchLeft, left_by};
use crate::owner_write_access::SystemAccounts;
use crate::{BackendDispatchError, ServiceState, now_ms, workflow_store_error};

/// What a row among the starts that wait is of.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum Waiting {
    Start,
    Delegation(Delegation),
    /// An Agent's move to another provider (`moves`).
    Move(AgentIdV1),
    /// Of a later Dure. It is left as it is.
    Unknown,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Delegation {
    pub(super) dispatch: DispatchIdV1,
    /// The Agent the app makes of the worker. Its lock says that the start goes
    /// on right now.
    pub(super) worker: AgentIdV1,
}

impl Waiting {
    pub(super) fn of(operation_id: &OperationIdV1) -> Self {
        let id = operation_id.as_str();
        if id.starts_with("spawn-") {
            return Self::Start;
        }
        if let Some(agent) = super::moves::agent_of(operation_id) {
            return Self::Move(agent);
        }
        Delegation::of(id).map_or(Self::Unknown, Self::Delegation)
    }
}

impl Delegation {
    fn of(id: &str) -> Option<Self> {
        let digest = id.strip_prefix("dispatch.")?;
        let hex = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
        if digest.len() != 64 || !digest.bytes().all(hex) {
            return None;
        }
        Some(Self {
            dispatch: DispatchIdV1::new(id).ok()?,
            worker: AgentIdV1::new(format!("agent-workflow-{digest}")).ok()?,
        })
    }

    async fn recorded(
        &self,
        state: &ServiceState,
    ) -> Result<(DelegateOnceRequestV1, DelegateOnceReceiptV1), BackendDispatchError> {
        let recorded = state.store.delegate_once_request(&self.dispatch).await;
        recorded
            .map_err(workflow_store_error)?
            .ok_or_else(|| "agent_spawn_operation_not_found".into())
    }

    /// The same while its worker has yet to start or to get its task. None once
    /// it is over, or where its rows no longer make the request that was
    /// recorded: that one can't go on.
    async fn unfinished(
        &self,
        state: &ServiceState,
    ) -> Result<Option<(DelegateOnceRequestV1, DelegateOnceReceiptV1)>, String> {
        let recorded = match state.store.delegate_once_request(&self.dispatch).await {
            Err(DomainStoreErrorV1::Storage { code, .. }) if code.starts_with("corrupt_") => None,
            recorded => recorded.map_err(store_error)?,
        };
        let pending = |receipt: &DelegateOnceReceiptV1| {
            let prompt = receipt.prompt_delivery.as_ref();
            prompt.is_some_and(|prompt| prompt.state == WorkflowPromptDeliveryStateV1::Pending)
        };
        Ok(recorded.filter(|(_, receipt)| match receipt.status {
            WorkflowDispatchStateV1::Starting => true,
            WorkflowDispatchStateV1::Active => pending(receipt),
            _ => false,
        }))
    }
}

fn operation(dispatch: &DispatchIdV1) -> Result<OperationIdV1, String> {
    OperationIdV1::new(dispatch.as_str()).map_err(|_| "agent_spawn_request_invalid".into())
}

/// The folder this worker waits for, if it does. The caller holds the lock of
/// the workflows, and launches the worker at once where it doesn't wait.
pub(crate) async fn waits_for(
    state: &ServiceState,
    receipt: &DelegateOnceReceiptV1,
    launch: &WorkflowSessionLaunchRequestV1,
) -> Result<Option<String>, BackendDispatchError> {
    let operation_id = operation(&receipt.dispatch_id)?;
    let waited = held(state, &operation_id).await?;
    let login = AgentExecutionProfileV1::ProviderDefault;
    let profiles = &state.credential_profiles;
    let asks = (waited.is_some() || state.folder_questions.answered_here())
        && profiles
            .takes_folder_trust(&launch.provider_id, &login)
            .await;
    // One that may run already goes on: its provider can stand at its own
    // question, which nothing here could end.
    if !asks || left(state, launch).await != LaunchLeft::Nothing {
        return Ok(None);
    }
    let Some(folder) = whole_path(&launch.working_directory) else {
        return Ok(None);
    };
    let trusted = profiles
        .workspace_trusted(&launch.provider_id, &login, Path::new(&folder))
        .await
        != Ok(false);
    let folders = &state.folder_questions.folders;
    if trusted {
        let Some(waited) = &waited else {
            return Ok(None);
        };
        let provider = launch.provider_id.as_str();
        let same = waited.folder == folder
            && folders
                .of(&state.home, &operation_id)
                .is_some_and(|asked| asked.still_stands(provider, &state.home, &SystemAccounts));
        if same {
            return Ok(None);
        }
        // Another folder stands there now than the person was asked about.
        folders.forget(&state.home, &operation_id)?;
    }
    if let Some(asked) = AskedFolder::read(Path::new(&folder), None, &SystemAccounts) {
        folders.keep(&state.home, &operation_id, asked)?;
    }
    let row = HeldAgentStartV1 {
        operation_id: operation_id.clone(),
        folder: folder.clone(),
        prompt: None,
        held_at_ms: now_ms().map_err(|_| "backend_clock_invalid".to_string())?,
    };
    state
        .store
        .hold_agent_start(&row)
        .await
        .map_err(store_error)?;
    announce(state, &receipt.dispatch_id);
    Ok(Some(folder))
}

async fn left(state: &ServiceState, launch: &WorkflowSessionLaunchRequestV1) -> LaunchLeft {
    let request = ManagedCreateReconcileRequest::new(
        &launch.launch_idempotency_key,
        &launch.session_id,
        &launch.workspace_id,
    );
    let Ok(request) = request else {
        return LaunchLeft::Unknown;
    };
    let hmux = &state.hmux_identity;
    left_by(&hmux.runtime_executable_path, &hmux.discovery_root, request).await
}

fn announce(state: &ServiceState, dispatch: &DispatchIdV1) {
    if let Some(delegation) = Delegation::of(dispatch.as_str()) {
        state
            .folder_questions
            .changes()
            .announce(&delegation.worker);
    }
}

/// Forgets the question of a worker that got its task, or won't.
pub(crate) async fn settled(state: &ServiceState, dispatch: &DispatchIdV1) -> Result<(), String> {
    if forget(state, &operation(dispatch)?).await? {
        announce(state, dispatch);
    }
    Ok(())
}

/// The same for one that got there while no backend ran to forget it. One that
/// started and has no task yet gets it.
pub(super) async fn forget_ended(
    state: &ServiceState,
    delegation: &Delegation,
) -> Result<(), String> {
    match delegation.unfinished(state).await? {
        None => settled(state, &delegation.dispatch).await,
        Some((_, receipt)) if receipt.status == WorkflowDispatchStateV1::Starting => Ok(()),
        // One that can't get it now is tried again at the next start.
        Some((request, _)) => {
            let _ = crate::delegate_once(state, request).await;
            Ok(())
        }
    }
}

/// The question as the person needs it. None while the start goes on.
pub(super) async fn question(
    state: &ServiceState,
    delegation: &Delegation,
    start: &HeldAgentStartV1,
) -> Result<Option<Value>, String> {
    let agents = &state.agent_operations;
    if agents.try_acquire(&delegation.worker).is_none() {
        return Ok(None);
    }
    let Some((request, receipt)) = delegation.unfinished(state).await? else {
        settled(state, &delegation.dispatch).await?;
        return Ok(None);
    };
    if receipt.status != WorkflowDispatchStateV1::Starting {
        return Ok(None);
    }
    // A summary can be longer than a phone takes for an Agent's name.
    let summary = &request.task.summary;
    let name = AgentNameInputV1::new(summary);
    let name = name.as_ref().map_or(summary.as_str(), |name| name.as_str());
    Ok(Some(json!({
        "operationId": start.operation_id,
        "folder": start.folder,
        "providerId": request.provider_id,
        // A worker runs on the person's own login.
        "account": null,
        "accountGone": false,
        "agentId": delegation.worker,
        "agentName": name,
        "parent": { "agentId": request.coordinator.agent_id },
        "schedule": null,
        "askedAtMs": start.held_at_ms,
    })))
}

pub(super) async fn settle(
    state: &ServiceState,
    delegation: &Delegation,
    outcome: Outcome,
) -> Result<Value, BackendDispatchError> {
    let going_on = state.agent_operations.acquire(&delegation.worker).await;
    let (request, _) = delegation.recorded(state).await?;
    let settled = match outcome {
        Outcome::GoOn => crate::delegate_once(state, request).await,
        Outcome::End => end(state, delegation, &request).await,
    };
    drop(going_on);
    // An app that read the questions meanwhile didn't see this one.
    announce(state, &delegation.dispatch);
    settled
}

/// Ends the task before its worker ran.
async fn end(
    state: &ServiceState,
    delegation: &Delegation,
    request: &DelegateOnceRequestV1,
) -> Result<Value, BackendDispatchError> {
    let _one = state.workflow_lock.lock().await;
    let (_, receipt) = delegation.recorded(state).await?;
    let launch = state
        .store
        .delegate_once_launch(&request.idempotency_key)
        .await
        .map_err(workflow_store_error)?;
    if let Some(launch) = &launch
        && left(state, launch).await != LaunchLeft::Nothing
    {
        return Err(unreadable());
    }
    let ended = state
        .store
        .fail_delegate_once_start(&DelegateOnceStartFailureRequestV1 {
            schema_version: request.schema_version,
            task_id: receipt.task_id,
            dispatch_id: receipt.dispatch_id,
            generation: receipt.generation,
            launch_idempotency_key: receipt.launch_idempotency_key,
            error_code: DECLINED.into(),
            failed_at_ms: now_ms()
                .map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?
                .max(receipt.updated_at_ms),
        })
        .await
        .map_err(workflow_store_error)?;
    settled(state, &delegation.dispatch).await?;
    Ok(json!({ "schemaVersion": 1, "receipt": ended }))
}
