//! A stop ends the session its Agent runs in, also when that is one a restart
//! created and nobody published, or a restart that was never finished
//! (#3249). Stopping only the session the Agent is still bound to would leave
//! the other one running without an Agent's name, holding the conversation
//! the Agent's next start needs.

use std::sync::Arc;
use std::time::Duration;

use dure_app::{AgentIdV1, AgentInteractionProfileV1, AgentRuntimeTransitionStore};
use hmux_client::recovery_journal::{
    ManagedRehostExpiry, ManagedRehostExpiryCause, ManagedRehostResolutionLookup,
    pending_managed_rehost_operations, resolve_managed_rehost_current,
};

use super::{
    Disposition, MINIMUM_PENDING_AGE, PendingRehostResumer, RuntimeResumer, disposition, expire,
};
use crate::agent_runtime_native_rehost::request::{
    native_source, publish_running_successor_locked,
};
use crate::agent_runtime_transition_apply::native::source_retired;
use crate::{BackendDispatchError, ServiceState, now_ms};

/// Moves the Agent to the running session its unpublished restart created, so
/// the stop that follows ends that one. An unfinished restart ends here,
/// unless its replacement already holds the conversation: that one is finished
/// first. The stop is refused only while such a session is seen running and
/// can't be handed to it, or while the restart is still under way: it would
/// say the Agent ended while that session runs on. What can't be read or
/// finished refuses no stop for longer than [`MINIMUM_PENDING_AGE`], or an
/// Agent whose folder is gone could never be stopped or removed. The caller
/// holds the Agent's operation lock.
pub(crate) async fn settle_restart_before_stop(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<(), BackendDispatchError> {
    let selection = state.store.agent_runtime_selection(agent_id).await;
    let Ok(Some(selection)) = selection else {
        return Ok(());
    };
    if selection.interaction_profile != AgentInteractionProfileV1::NativeCli {
        return Ok(());
    }
    // An Agent another change is moving has its stop refused for that.
    let Ok(source) = native_source(state, agent_id, &selection.provider_id).await else {
        return Ok(());
    };
    let authority = &source.authority;
    let discovery_root = &state.hmux_identity.discovery_root;
    let held = {
        let root = discovery_root.clone();
        let workspace = authority.runtime_workspace_id.clone();
        let session = authority.binding.session_id.clone();
        tokio::task::spawn_blocking(move || {
            let lookup = resolve_managed_rehost_current(&root, &workspace, &session)?;
            let operation_id = match lookup {
                ManagedRehostResolutionLookup::NotFound => return Ok(None),
                ManagedRehostResolutionLookup::Resolved(_) => return Ok(Some(None)),
                ManagedRehostResolutionLookup::RetryRequired { operation_id } => operation_id,
            };
            let pending = pending_managed_rehost_operations(&root)?;
            Ok::<_, String>(Some(
                pending
                    .into_iter()
                    .find(|operation| operation.operation_id == operation_id),
            ))
        })
        .await
    };
    let Ok(Ok(Some(held))) = held else {
        return Ok(());
    };
    if let Some(operation) = held {
        // One that has not stopped the Agent's own session yet is the sweep's
        // to end: this stop may still be refused, and then it may go on.
        if operation.source_session_id == authority.binding.session_id
            && !matches!(source_retired(state, authority).await, Ok(true))
        {
            return Ok(());
        }
        let cause = ManagedRehostExpiryCause::AgentStopped;
        match expire(discovery_root, &operation, Duration::ZERO, cause).await {
            Ok(ManagedRehostExpiry::Expired | ManagedRehostExpiry::NotPending) => {}
            Ok(ManagedRehostExpiry::ProgressCheckpointed) => {
                let recent = now_ms()
                    .ok()
                    .and_then(|now| u64::try_from(now).ok())
                    .is_some_and(|now| operation.age(now) < MINIMUM_PENDING_AGE);
                let resumer = Arc::new(RuntimeResumer::new(&state.hmux_identity));
                let resumed = tokio::task::spawn_blocking(move || resumer.resume(&operation)).await;
                // A recent one with no known outcome may have a session that
                // is only starting.
                if resumed.is_ok_and(|resumed| {
                    matches!(disposition(&resumed), Disposition::Retry)
                        && (recent
                            || resumed.is_err_and(|failure| failure.code == "hmux_recovery_busy"))
                }) {
                    return Err(under_way());
                }
            }
            Ok(ManagedRehostExpiry::Busy) => return Err(under_way()),
            Ok(ManagedRehostExpiry::TooRecent) | Err(_) => {}
        }
    }
    publish_running_successor_locked(state, source)
        .await
        .map_err(|(session_id, workspace_id)| {
            not_stopped(&format!(
                "A restart of this Agent runs in a session that couldn't be recorded as the \
                 Agent's, so nothing was stopped. Open it with dure attach {session_id} \
                 --workspace {workspace_id}, and --backend if the Agent runs on another \
                 computer, exit the agent there, then stop the Agent again."
            ))
        })
}

fn under_way() -> BackendDispatchError {
    not_stopped("A restart of this Agent is under way. Stop it again in a few minutes.")
}

fn not_stopped(message: &str) -> BackendDispatchError {
    BackendDispatchError::retry_same("agent_runtime_stop_conflict", message)
}
