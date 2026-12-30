//! An unfinished restart belongs only to the binding the journal names.
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use dure_app::{AgentCheckpointBindingAuthorityV1, AgentIdV1};
use hmux_client::recovery_journal::{
    ManagedRehostResolutionLookup, PendingManagedRehostOperation,
    pending_managed_rehost_operations, resolve_managed_rehost_current,
};
use serde::Serialize;

use crate::ServiceState;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub(crate) enum PendingNativeRehost {
    Applying {
        operation_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        started_at_ms: Option<u64>,
    },
    Unavailable,
}

fn lookup(
    root: &Path,
    workspace: &str,
    session: &str,
) -> Result<Option<PendingManagedRehostOperation>, String> {
    // Hmux opens the admission lock with create. Never repair a journal
    // missing that lock just because someone opened a pane.
    let directory = root.join(".recovery");
    match directory.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(metadata) if metadata.is_dir() && directory.join("journal_admission.lock").is_file() => {
        }
        _ => return Err("hmux_recovery_journal_invalid".into()),
    }
    // Use Hmux's shared, admission-fenced snapshot. A pending edge might
    // belong to a successor: only then read the pending records for the
    // exact source and its admission time.
    let ManagedRehostResolutionLookup::RetryRequired { operation_id } =
        resolve_managed_rehost_current(root, workspace, session)?
    else {
        return Ok(None);
    };
    exact_source(root, workspace, session, operation_id)
}

fn exact_source(
    root: &Path,
    workspace: &str,
    session: &str,
    operation_id: String,
) -> Result<Option<PendingManagedRehostOperation>, String> {
    // An operation can end between these two shared reads.
    Ok(pending_managed_rehost_operations(root)?
        .into_iter()
        .find(|op| {
            op.operation_id == operation_id
                && op.source_workspace_id == workspace
                && op.source_session_id == session
        }))
}

pub(crate) async fn pending_native_rehost(
    state: &ServiceState,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> Option<PendingNativeRehost> {
    let root = state.hmux_identity.discovery_root.clone();
    let workspace = authority.runtime_workspace_id.clone();
    let session = authority.binding.session_id.clone();
    // Both admission locks share a short budget while we hold the Agent
    // lock. Allow a cold local scan, but leave Stop responsive under contention.
    // A timed-out blocking read can outlive its caller. Bound those too.
    const BUDGET: Duration = Duration::from_secs(1);
    static READERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
    let read = async move {
        let permit = READERS.acquire().await.unwrap();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            lookup(&root, &workspace, &session)
        })
        .await
    };
    let result = tokio::time::timeout(BUDGET, read).await;
    let agent = &authority.binding.agent_id;
    let mut observed = state.rehost_watches.observed.lock().unwrap();
    if let Ok(Ok(Ok(Some(operation)))) = result {
        let operation_id = operation.operation_id;
        observed.insert(agent.clone(), operation_id.clone());
        return Some(PendingNativeRehost::Applying {
            operation_id,
            started_at_ms: (operation.created_unix_ms != 0).then_some(operation.created_unix_ms),
        });
    }
    if observed.remove(agent).is_some() {
        state.agent_runtime_changes.announce(agent);
    }
    match result {
        Ok(Ok(Ok(None))) => None,
        _ => Some(PendingNativeRehost::Unavailable),
    }
}

/// A Host failure is normally delivered once. Only recovery can park it.
/// The existing sweep rearms it and invalidates readers even if the
/// operation ended without publishing a different session.
#[derive(Default)]
pub(crate) struct RehostWatches {
    observed: Mutex<HashMap<AgentIdV1, String>>,
    waiting: Mutex<HashMap<AgentIdV1, WaitingSource>>,
}

struct WaitingSource {
    workspace: String,
    session: String,
    recheck_at: tokio::time::Instant,
}

impl RehostWatches {
    pub(crate) fn forget(&self, agent: &AgentIdV1) {
        self.waiting.lock().unwrap().remove(agent);
        self.observed.lock().unwrap().remove(agent);
    }

    pub(crate) fn wait(&self, authority: &AgentCheckpointBindingAuthorityV1) {
        self.waiting.lock().unwrap().insert(
            authority.binding.agent_id.clone(),
            WaitingSource {
                workspace: authority.runtime_workspace_id.clone(),
                session: authority.binding.session_id.clone(),
                // Leave one Host pass to wake the owner within a minute
                // even if no sweep completes.
                recheck_at: tokio::time::Instant::now() + Duration::from_secs(60)
                    - crate::host_pass::PASS_INTERVAL,
            },
        );
    }

    pub(crate) fn waiting(
        &self,
        agent: &AgentIdV1,
        authority: Option<&AgentCheckpointBindingAuthorityV1>,
    ) -> Option<bool> {
        let mut waiting = self.waiting.lock().unwrap();
        let source = waiting.get(agent)?;
        if tokio::time::Instant::now() < source.recheck_at
            && authority.is_some_and(|current| {
                current.runtime_workspace_id == source.workspace
                    && current.binding.session_id == source.session
            })
            && self.observed.lock().unwrap().contains_key(agent)
        {
            return Some(true);
        }
        waiting.remove(agent);
        Some(false)
    }

    pub(super) fn after_sweep(&self, state: &ServiceState, pending: &HashSet<&str>) {
        self.observed.lock().unwrap().retain(|agent, operation_id| {
            if pending.contains(operation_id.as_str()) {
                return true;
            }
            state.agent_runtime_changes.announce(agent);
            false
        });
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
#[test]
fn an_operation_gone_before_the_identity_read_is_no_longer_pending() {
    let root = tempfile::tempdir().unwrap();
    assert_eq!(
        exact_source(root.path(), "workspace", "session", "gone".into()),
        Ok(None)
    );
}
