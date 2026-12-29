//! Keeps the checkouts of schedule-started agents from piling up, once the
//! idle rule (`deferred/idle.rs`) let the agent rest. Every removal goes
//! through the Git checkout authority.
use std::path::PathBuf;

use dure_app::{
    AgentExecutionProfileV1, AgentIdV1, AgentSpawnBranchModeV1, AgentSpawnJournalReceiptV1,
    AgentSpawnJournalStore, AgentSpawnWorktreePolicyV1, DomainStore, GitCheckoutRegistrationV1,
    GitCheckoutRemovalOutcomeV1, GitCheckoutRemovalPolicyV1, GitCheckoutRemovalRequestV1,
    ProviderIdV1,
};
use dure_git_checkout::{
    GitCheckoutInstanceError, GitCheckoutRemovalOperation, capture_git_checkout_registration,
    git_checkout_is_disposable, read_git_checkout_claims,
};

use super::*;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_locked};
use crate::workspace_git::{
    WorkspaceAcquireRequest, remove_untouched_branch, restore_owned_checkout,
};

const SCAN_INTERVAL: Duration = Duration::from_secs(60);
// A kept checkout is checked again on every cycle, and each check runs Git.
const CHECKOUT_PAGE: usize = 8;
const AUTOMATION_BRANCH_PREFIX: &str = "automation-";

pub(super) fn automation_branch(key: &str) -> String {
    format!(
        "{AUTOMATION_BRANCH_PREFIX}{:x}",
        Sha256::digest(key.as_bytes())
    )
}

pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    let mut timer = tokio::time::interval(SCAN_INTERVAL);
    timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut checkout_cursor = None;
    loop {
        timer.tick().await;
        if !state.is_mutation_authority() {
            checkout_cursor = None;
            continue;
        }
        checkout_cursor = remove_finished_checkouts_page(&state, checkout_cursor).await;
    }
}

pub(crate) async fn remove_finished_checkouts_page(
    state: &ServiceState,
    after: Option<OperationIdV1>,
) -> Option<OperationIdV1> {
    let page = state
        .store
        .scheduled_agent_spawns(after.as_ref(), CHECKOUT_PAGE)
        .await
        .ok()?;
    for (operation, agent_id) in &page {
        remove_finished_checkout(state, operation, agent_id).await;
    }
    next_cursor(page, CHECKOUT_PAGE)
}

fn next_cursor(page: Vec<(OperationIdV1, AgentIdV1)>, limit: usize) -> Option<OperationIdV1> {
    if page.len() < limit {
        return None;
    }
    page.into_iter().last().map(|(operation, _)| operation)
}

async fn remove_finished_checkout(
    state: &ServiceState,
    operation: &OperationIdV1,
    agent_id: &AgentIdV1,
) {
    let Some((spawn, checkout)) = owned_checkout(state, operation).await else {
        return;
    };
    if !checkout.is_dir() {
        return;
    }
    // Held through removal, so a wake cannot start in a checkout being removed.
    let Ok(_guard) = tokio::time::timeout(
        Duration::from_secs(1),
        state.agent_operations.acquire(agent_id),
    )
    .await
    else {
        return;
    };
    if runtime_is_stopped(state, agent_id).await {
        remove_checkout_if_disposable(state, &spawn, checkout).await;
    }
}

/// Only a recorded stop counts. An unreachable runtime proves nothing.
async fn runtime_is_stopped(state: &ServiceState, agent_id: &AgentIdV1) -> bool {
    state.is_mutation_authority()
        && match read_locked(state, agent_id).await {
            Ok(AgentRuntimeObservedV1::Transitioning { transition, .. }) => transition.is_dormant(),
            Ok(observed) => observed.is_stopped(),
            Err(_) => false,
        }
}

async fn owned_checkout(
    state: &ServiceState,
    operation: &OperationIdV1,
) -> Option<(AgentSpawnJournalReceiptV1, PathBuf)> {
    let spawn = state.store.agent_spawn_receipt(operation).await.ok()??;
    let AgentSpawnWorktreePolicyV1::Dedicated { branch, .. } = &spawn.plan.request.worktree else {
        return None;
    };
    if !branch.starts_with(AUTOMATION_BRANCH_PREFIX) {
        return None;
    }
    let workspace = state
        .store
        .workspace(&spawn.plan.workspace_id)
        .await
        .ok()??;
    Some((spawn, PathBuf::from(workspace.root_path)))
}

pub(crate) async fn remove_checkout_if_disposable(
    state: &ServiceState,
    spawn: &AgentSpawnJournalReceiptV1,
    checkout: PathBuf,
) -> bool {
    let AgentSpawnWorktreePolicyV1::Dedicated {
        branch,
        base_commit_sha,
        branch_mode,
        ..
    } = &spawn.plan.request.worktree
    else {
        return false;
    };
    let expected = branch.clone();
    let registration = tokio::task::spawn_blocking(
        move || -> Result<Option<GitCheckoutRegistrationV1>, GitCheckoutInstanceError> {
            if !git_checkout_is_disposable(&checkout, &expected)? {
                return Ok(None);
            }
            capture_git_checkout_registration(&checkout)
        },
    )
    .await;
    let Ok(Ok(Some(registration))) = registration else {
        return false;
    };
    // The stopped session's own claim is released here; any other live user
    // keeps its claim and refuses the removal permit below.
    if dure_session_runtime::reconcile_checkout_users(
        state.store.as_ref().clone(),
        state.hmux_identity.runtime_executable_path.clone(),
        state.hmux_identity.discovery_root.clone(),
        registration.clone(),
    )
    .await
    .is_err()
    {
        return false;
    }
    let operation = spawn.operation_id.clone();
    let repository = PathBuf::from(&registration.repository_path);
    let removed =
        tokio::task::spawn_blocking(move || remove_registered(&registration, &operation)).await;
    if matches!(removed, Ok(Ok(GitCheckoutRemovalOutcomeV1::Removed)))
        && *branch_mode == AgentSpawnBranchModeV1::Create
        && *branch == automation_branch(&spawn.plan.request.idempotency_key)
    {
        remove_untouched_branch(
            &repository,
            &spawn.plan.workspace_id,
            branch,
            base_commit_sha,
        )
        .await;
    }
    state.credential_profiles.prune_worktree_trust().await;
    matches!(removed, Ok(Ok(_)))
}

fn remove_registered(
    registration: &GitCheckoutRegistrationV1,
    spawn: &OperationIdV1,
) -> Result<GitCheckoutRemovalOutcomeV1, GitCheckoutInstanceError> {
    let request = GitCheckoutRemovalRequestV1 {
        repository_path: registration.repository_path.clone(),
        instance: registration.instance.clone(),
        policy: GitCheckoutRemovalPolicyV1::RequireClean,
    };
    let removal_id = cleanup_operation_id(spawn, &registration.instance.instance_token);
    let restore_prefix = restore_claim_prefix(spawn);
    // The spawn's claim, or the claim a wake took when it restored this checkout.
    let own_claim = read_git_checkout_claims(registration)?
        .into_iter()
        .map(|claim| claim.claim_id)
        .find(|id| id == spawn || id.as_str().starts_with(&restore_prefix));
    let removal = || {
        GitCheckoutRemovalOperation::new(&request, &removal_id).map(|operation| match &own_claim {
            Some(claim) => operation.retiring_registration(claim),
            None => operation,
        })
    };
    let admitted = removal()?.admit()?;
    admitted
        .remove()
        .map(|receipt| receipt.outcome)
        .inspect_err(|_| {
            // Keep the checkout usable: release the permit so a wake is not refused.
            let _ = removal().and_then(GitCheckoutRemovalOperation::abort);
        })
}

/// Whether this module removed the agent's checkout, which a wake or restart
/// brings back through [`restore_checkout_for_wake`].
pub(crate) async fn checkout_restorable(state: &ServiceState, agent_id: &AgentIdV1) -> bool {
    let Ok(Some(operation)) = state.store.scheduled_spawn_for_agent(agent_id).await else {
        return false;
    };
    matches!(owned_checkout(state, &operation).await, Some((_, checkout)) if !checkout.exists())
}

/// A woken or restarted agent resumes in its original folder, so bring back a
/// checkout this module removed, at the retained tip or its original start.
pub(crate) async fn restore_checkout_for_wake(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    transition: &OperationIdV1,
    (provider, execution_profile): (&ProviderIdV1, &AgentExecutionProfileV1),
) -> Result<(), String> {
    const UNAVAILABLE: &str = "agent_runtime_workspace_unavailable";
    let Some(operation) = state
        .store
        .scheduled_spawn_for_agent(agent_id)
        .await
        .map_err(|_| UNAVAILABLE.to_owned())?
    else {
        return Ok(());
    };
    let Some((spawn, checkout)) = owned_checkout(state, &operation).await else {
        return Ok(());
    };
    if checkout.exists() {
        return Ok(());
    }
    let catalog = crate::projects_catalog(state)
        .await
        .map_err(|_| UNAVAILABLE.to_owned())?;
    let project = catalog
        .project(spawn.plan.authority.project_id.as_str())
        .ok_or_else(|| UNAVAILABLE.to_owned())?;
    let registration_id = OperationIdV1::new(format!(
        "{}-{}",
        restore_claim_prefix(&operation),
        short_digest(transition.as_str()),
    ))
    .map_err(|_| UNAVAILABLE.to_owned())?;
    let restored = restore_owned_checkout(WorkspaceAcquireRequest {
        project_root: project.root().to_path_buf(),
        workspace_id: spawn.plan.workspace_id.clone(),
        registration_id,
        registration: None,
        policy: spawn.plan.request.worktree.clone(),
    })
    .await
    .map_err(|failure| failure.code)?;
    if restored != checkout {
        return Err(UNAVAILABLE.to_owned());
    }
    // The trust went with the old folder. When this one can't take it on, the
    // provider asks, as at a first start.
    let _ = state
        .credential_profiles
        .carry_repository_trust(provider, execution_profile, &checkout)
        .await;
    Ok(())
}

fn short_digest(value: &str) -> String {
    let digest = format!("{:x}", Sha256::digest(value.as_bytes()));
    digest[..32].to_owned()
}

fn restore_claim_prefix(spawn: &OperationIdV1) -> String {
    format!("schedule-restore-{}", short_digest(spawn.as_str()))
}

fn cleanup_operation_id(spawn: &OperationIdV1, instance_token: &str) -> OperationIdV1 {
    OperationIdV1::new(format!(
        "schedule-checkout-cleanup-{}",
        short_digest(&format!("{}\0{instance_token}", spawn.as_str())),
    ))
    .expect("a fixed prefix and hex digest form a valid operation id")
}
