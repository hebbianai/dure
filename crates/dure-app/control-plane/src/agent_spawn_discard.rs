//! Ends a Run whose agent never got a runtime, so its person can remove it
//! (#3532). The stop journal plans against a runtime, which such a Run does
//! not have. Nothing new is recorded: the Run's own journal says it failed.
//! Its worktree and branch stay, as with every removal.

use dure_app::{
    AgentSpawnJournalEventBodyV1, AgentSpawnJournalReceiptV1, AgentSpawnJournalStateV1,
    AgentSpawnJournalStore, AgentSpawnLaunchPlanV1, AgentSpawnRecoveryDirectiveV1,
    AgentSpawnStageV1, AgentSpawnTerminalOutcomeV1, AgentTimelineStore, OperationIdV1,
};
use dure_app_sqlite::SqliteDomainStore;
use dure_git_checkout::release_git_checkout_registration;
use hmux_client::ManagedCreateReconcileRequest;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_locked};
use crate::agent_spawn_apply::{append, launch_key, prepare_stage};
use crate::agent_spawn_support::store_error;
use crate::managed_launch_left::{LaunchLeft, left_by};
use crate::{
    BackendDispatchError, BackendFailureDispositionV1, BackendRequestAuthority, ServiceState,
    agent_start, structured_provider_runtime_error,
};

pub(crate) const OPERATION: &str = "agent_spawn.discard";
/// The agent has a runtime, or may have one: its removal is a stop.
pub(crate) const HAS_RUNTIME: &str = "agent_spawn_discard_runtime_present";
pub(crate) const DISCARDED: &str = "agent_spawn_discarded";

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
        .ok_or_else(|| BackendDispatchError::terminal("agent_spawn_request_invalid"))?;
    discard_as(state, authority, &body.operation_id, DISCARDED).await
}

/// Ends the Run and says why it ended, unless its agent ran.
pub(crate) async fn discard_as(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    operation_id: &OperationIdV1,
    reason: &'static str,
) -> Result<Value, BackendDispatchError> {
    let agent_id = run(state, authority, operation_id).await?.plan.agent_id;
    // A start holds this lock until its Run settles, so what is read below
    // is what the discard ends.
    let _guard = state.agent_operations.acquire(&agent_id).await;
    let receipt = run(state, authority, operation_id).await?;
    discard_locked(state, receipt, reason).await
}

/// The caller read this backend's receipt under its agent operation lock.
pub(crate) async fn discard_locked(
    state: &ServiceState,
    mut receipt: AgentSpawnJournalReceiptV1,
    reason: &'static str,
) -> Result<Value, BackendDispatchError> {
    let agent_id = receipt.plan.agent_id.clone();
    if !matches!(
        read_locked(state, &agent_id).await?,
        AgentRuntimeObservedV1::Unmanaged
    ) {
        return Err(has_runtime());
    }
    if receipt.state != AgentSpawnJournalStateV1::Failed {
        nothing_runs(state, &receipt).await?;
        receipt = end(&state.store, receipt, reason).await?;
    }
    finish(state, &receipt).await?;
    state.agent_manager_changes.announce(&agent_id);
    state.phone_hub.personal_progress.invalidate();
    Ok(json!({ "schemaVersion": 1, "receipt": receipt }))
}

/// What a Run that ended before its agent ran leaves behind: a question of its
/// folder with the prompt kept for it, its claim on a worktree and its note.
async fn finish(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<(), BackendDispatchError> {
    crate::folder_questions::settle_held(state, receipt).await?;
    release_checkout(receipt).await?;
    state
        .credential_profiles
        .take_back_made_trust(&receipt.plan.agent_id)
        .await?;
    agent_start::drop_note(state, receipt).await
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
        .with_message("This agent has a session that its start didn't record. Start it again to go on with it, then remove it.")
}

/// A launch records its agent's runtime last, so one that failed or was cut
/// off can have left a provider that no record names. Its owner says whether
/// one runs, whatever the Run's journal reached: Hmux's launch ledger for a
/// terminal, which a retry of the start binds, and the provider's Chat runtime,
/// which stops the one it finds.
async fn nothing_runs(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<(), BackendDispatchError> {
    match terminal_left(state, receipt).await {
        None => stop_unrecorded_chat(state, receipt).await,
        Some(LaunchLeft::Nothing) => Ok(()),
        Some(LaunchLeft::Session) => Err(has_runtime()),
        Some(LaunchLeft::Unknown) => Err(unreadable()),
    }
}

/// Whether this start's launch surely started no provider. A Chat's
/// conversation is recorded before its provider starts.
pub(crate) async fn left_nothing(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> bool {
    match terminal_left(state, receipt).await {
        Some(left) => left == LaunchLeft::Nothing,
        None => {
            let agent_id = &receipt.plan.agent_id;
            let chat = state.store.agent_interaction_for_agent(agent_id).await;
            matches!(chat, Ok(None))
        }
    }
}

/// What this start's launch left in Hmux's ledger; `None` for a Chat.
async fn terminal_left(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Option<LaunchLeft> {
    let AgentSpawnLaunchPlanV1::NativeCli { session_id, .. } = &receipt.plan.launch else {
        return None;
    };
    let Ok(launch) = ManagedCreateReconcileRequest::new(
        launch_key(&receipt.operation_id),
        session_id.as_str(),
        receipt.plan.workspace_id.as_str(),
    ) else {
        return Some(LaunchLeft::Session);
    };
    let hmux = &state.hmux_identity;
    Some(left_by(&hmux.runtime_executable_path, &hmux.discovery_root, launch).await)
}

/// A Chat's conversation is recorded before its provider starts, so an agent
/// without one never had a provider.
async fn stop_unrecorded_chat(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<(), BackendDispatchError> {
    let Some(binding) = state
        .store
        .agent_interaction_for_agent(&receipt.plan.agent_id)
        .await
        .map_err(|_| unreadable())?
    else {
        return Ok(());
    };
    state
        .structured_runtimes
        .resolve(&binding.provider_id)
        .ok_or_else(unreadable)?
        .stop_unrecorded(&binding)
        .await
        .map_err(structured_provider_runtime_error)
}

pub(crate) fn unreadable() -> BackendDispatchError {
    BackendDispatchError::from("agent_spawn_discard_runtime_unreadable")
        .with_message("Dure can't tell yet whether this agent's session is running. Try again. If that doesn't help, start the agent again, then remove it.")
        .with_disposition(BackendFailureDispositionV1::RetrySame)
}

/// Ends the Run at exactly the revision `receipt` read. A start that went on
/// since then owns the next event, and this one is refused.
pub(crate) async fn end(
    store: &SqliteDomainStore,
    mut receipt: AgentSpawnJournalReceiptV1,
    reason: &'static str,
) -> Result<AgentSpawnJournalReceiptV1, BackendDispatchError> {
    // The journal ends a Run only after a stage failed, so one that stopped
    // between stages, or inside one, first records that the stage did not
    // finish. A prompt's delivery is never called failed here: it may have
    // arrived.
    let unfinished = match &receipt.recovery {
        AgentSpawnRecoveryDirectiveV1::Continue {
            stage,
            next_attempt,
        } => Some((*stage, *next_attempt, false)),
        AgentSpawnRecoveryDirectiveV1::InspectBeforeRetry { attempt, inputs } => {
            Some((inputs.stage(), *attempt, true))
        }
        _ => None,
    };
    if let Some((
        stage @ (AgentSpawnStageV1::Worktree
        | AgentSpawnStageV1::RuntimeLaunch
        | AgentSpawnStageV1::StructuredLaunch),
        attempt,
        prepared,
    )) = unfinished
    {
        if !prepared {
            receipt = prepare_stage(store, &receipt, stage, attempt)
                .await
                .map_err(moved_on)?;
        }
        let not_run = AgentSpawnJournalEventBodyV1::StageFailed {
            stage,
            attempt,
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
        error_code: reason.into(),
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
        .map_err(|_| BackendDispatchError::terminal("agent_spawn_request_invalid"))?;
    tokio::task::spawn_blocking(move || {
        release_git_checkout_registration(&registration, &claim, &release)
    })
    .await
    .ok()
    .and_then(Result::ok)
    .ok_or_else(|| {
        BackendDispatchError::from("agent_dispatch_stop_checkout_unavailable")
            .with_disposition(BackendFailureDispositionV1::RetrySame)
    })
}
