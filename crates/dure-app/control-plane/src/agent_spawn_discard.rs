//! Ends a Run whose agent never got a runtime, so its person can remove it
//! (#3532). The stop journal plans against a runtime, which such a Run does
//! not have. Nothing new is recorded: the Run's own journal says it failed.
//! Its worktree and branch stay, as with every removal.

use dure_app::{
    AgentSpawnJournalEventBodyV1, AgentSpawnJournalReceiptV1, AgentSpawnJournalStateV1,
    AgentSpawnJournalStore, AgentSpawnLaunchPlanV1, AgentSpawnRecoveryDirectiveV1,
    AgentSpawnStageV1, AgentSpawnTerminalOutcomeV1, OperationIdV1,
};
use dure_app_sqlite::SqliteDomainStore;
use dure_git_checkout::release_git_checkout_registration;
use hmux_client::ManagedCreateReconcileRequest;
use hmux_client::recovery_journal::managed_create_ledger::{
    ManagedCreateReconcileLedgerState, reconcile_identity,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_locked};
use crate::agent_spawn_apply::{RUNTIME_SELECTION_FAILED, append, launch_key, prepare_stage};
use crate::agent_spawn_support::store_error;
use crate::{
    BackendDispatchError, BackendFailureDispositionV1, BackendRequestAuthority, ServiceState,
    agent_start,
};

pub(crate) const OPERATION: &str = "agent_spawn.discard";
pub(crate) const CAPABILITY: &str = "agent_spawn.discard.v1";
/// The agent has a runtime, or may have one: its removal is a stop.
pub(crate) const HAS_RUNTIME: &str = "agent_spawn_discard_runtime_present";
const DISCARDED: &str = "agent_spawn_discarded";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Discard {
    schema_version: u16,
    operation_id: OperationIdV1,
}

/// Asking again returns the same Run and finishes what an interrupted
/// discard left.
pub(crate) async fn discard(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let body: Discard = serde_json::from_value(body.clone())
        .ok()
        .filter(|body: &Discard| body.schema_version == 1)
        .ok_or_else(|| BackendDispatchError::terminal("agent_spawn_discard_request_invalid"))?;
    let agent_id = run(state, authority, &body.operation_id)
        .await?
        .plan
        .agent_id;
    // A start holds this lock until its Run settles, so what is read below
    // is what the discard ends.
    let _guard = state.agent_operations.acquire(&agent_id).await;
    let mut receipt = run(state, authority, &body.operation_id).await?;
    if !matches!(
        read_locked(state, &agent_id).await?,
        AgentRuntimeObservedV1::Unmanaged
    ) {
        return Err(has_runtime());
    }
    if receipt.state != AgentSpawnJournalStateV1::Failed {
        nothing_runs(state, &receipt).await?;
        receipt = end(&state.store, receipt).await?;
    }
    release_checkout(&receipt).await?;
    agent_start::drop_note(state, &receipt).await?;
    Ok(json!({ "schemaVersion": 1, "receipt": receipt }))
}

async fn run(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    operation_id: &OperationIdV1,
) -> Result<AgentSpawnJournalReceiptV1, BackendDispatchError> {
    state
        .store
        .agent_spawn_receipt(operation_id)
        .await
        .map_err(store_error)?
        .filter(|receipt| receipt.plan.authority.backend_id == authority.backend_id)
        .ok_or_else(|| BackendDispatchError::terminal("agent_spawn_operation_not_found"))
}

fn has_runtime() -> BackendDispatchError {
    BackendDispatchError::terminal(HAS_RUNTIME)
        .with_message("This agent has a session, or may have one, so it can't be discarded.")
}

/// A launch records its agent's runtime last, so a failed one can have left a
/// provider running that no record names. Only proof that none runs lets the
/// Run end; a retry of the start binds one that does.
async fn nothing_runs(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<(), BackendDispatchError> {
    let AgentSpawnRecoveryDirectiveV1::RetryRequired {
        stage, error_code, ..
    } = &receipt.recovery
    else {
        return Ok(());
    };
    match stage {
        AgentSpawnStageV1::RuntimeLaunch => {}
        AgentSpawnStageV1::StructuredLaunch if error_code == RUNTIME_SELECTION_FAILED => {
            return Err(has_runtime());
        }
        _ => return Ok(()),
    }
    let AgentSpawnLaunchPlanV1::NativeCli { session_id, .. } = &receipt.plan.launch else {
        return Err(has_runtime());
    };
    let launch = ManagedCreateReconcileRequest::new(
        launch_key(&receipt.operation_id),
        session_id.as_str(),
        receipt.plan.workspace_id.as_str(),
    )
    .map_err(|_| has_runtime())?;
    let root = state.hmux_identity.discovery_root.clone();
    let recorded = tokio::task::spawn_blocking(move || reconcile_identity(&root, &launch))
        .await
        .map_err(|_| unreadable())?
        .map_err(|_| unreadable())?;
    match recorded {
        ManagedCreateReconcileLedgerState::NotFound
        | ManagedCreateReconcileLedgerState::AbandonedBeforeCompletion
        | ManagedCreateReconcileLedgerState::Retired => Ok(()),
        _ => Err(has_runtime()),
    }
}

fn unreadable() -> BackendDispatchError {
    BackendDispatchError::from("agent_spawn_discard_runtime_unreadable")
        .with_disposition(BackendFailureDispositionV1::RetrySame)
}

/// Ends the Run at exactly the revision `receipt` read. A start that went on
/// since then owns the next event, and this one is refused.
pub(crate) async fn end(
    store: &SqliteDomainStore,
    mut receipt: AgentSpawnJournalReceiptV1,
) -> Result<AgentSpawnJournalReceiptV1, BackendDispatchError> {
    // The journal ends a Run only after a stage failed, so one that stopped
    // between stages first records that its next stage did not run.
    if let AgentSpawnRecoveryDirectiveV1::Continue {
        stage,
        next_attempt,
    } = receipt.recovery
    {
        receipt = prepare_stage(store, &receipt, stage, next_attempt)
            .await
            .map_err(moved_on)?;
        let not_run = AgentSpawnJournalEventBodyV1::StageFailed {
            stage,
            attempt: next_attempt,
            error_code: DISCARDED.into(),
            error_detail: None,
            may_have_written: None,
        };
        receipt = append(store, &receipt, not_run).await.map_err(moved_on)?;
    }
    if receipt.state != AgentSpawnJournalStateV1::RetryRequired {
        return Err(
            BackendDispatchError::terminal("agent_spawn_discard_unsettled")
                .with_message("This start hasn't settled, so it can't be discarded yet."),
        );
    }
    let ended = AgentSpawnJournalEventBodyV1::Terminated {
        outcome: AgentSpawnTerminalOutcomeV1::Failed,
        error_code: DISCARDED.into(),
    };
    append(store, &receipt, ended).await.map_err(moved_on)
}

fn moved_on(code: String) -> BackendDispatchError {
    if code == "agent_spawn_idempotency_conflict" {
        BackendDispatchError::from("agent_spawn_revision_conflict")
            .with_disposition(BackendFailureDispositionV1::StaleGeneration)
    } else {
        code.into()
    }
}

/// The worktree stays; only the Run's claim on it goes.
async fn release_checkout(
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<(), BackendDispatchError> {
    let Some(registration) = receipt.checkout_registration.clone() else {
        return Ok(());
    };
    let claim = receipt.operation_id.clone();
    let release = OperationIdV1::new(format!("discard-{}", claim.as_str()))
        .map_err(|_| BackendDispatchError::terminal("agent_spawn_discard_request_invalid"))?;
    tokio::task::spawn_blocking(move || {
        release_git_checkout_registration(&registration, &claim, &release)
    })
    .await
    .ok()
    .and_then(Result::ok)
    .ok_or_else(|| {
        BackendDispatchError::from("agent_spawn_discard_checkout_unavailable")
            .with_disposition(BackendFailureDispositionV1::RetrySame)
    })
}
